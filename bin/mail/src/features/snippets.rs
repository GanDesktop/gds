//! Literal named substitutions and undoable replacements in a plain-text draft.
use std::{collections::BTreeMap, ops::Range};

use crate::{entities::snippet::Library, features::transport::Account, shared::data::data_dir};
use anyhow::Result;
use sha2::{Digest, Sha256};

pub(crate) fn library(account: &Account) -> Result<Library> {
    let owner = if account.has_incoming() {
        account.profile_key()?
    } else if account.has_outgoing() {
        account.sender_key()?
    } else {
        "local".to_owned()
    };
    Library::open(&data_dir()?, owner)
}

fn slots(body: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    body.match_indices("{{").filter_map(move |(start, _)| {
        let rest = &body[start + 2..];
        let end = rest.find(['{', '}', '\n', '\r'])?;
        let name = rest[..end].trim();
        (!name.is_empty() && rest[end..].starts_with("}}"))
            .then_some((start..start + 4 + end, name))
    })
}

pub(crate) fn names(body: &str) -> Vec<String> {
    let mut names = Vec::new();
    for (_, name) in slots(body) {
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    names
}

pub(crate) fn fill(body: &str, values: &BTreeMap<String, String>) -> String {
    let mut output = String::new();
    let mut copied = 0;
    for (range, name) in slots(body) {
        if let Some(value) = values.get(name).filter(|v| !v.is_empty()) {
            output.push_str(&body[copied..range.start]);
            output.push_str(value);
            copied = range.end;
        }
    }
    output.push_str(&body[copied..]);
    output
}

#[derive(Default)]
pub(crate) struct History {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
}

struct Edit {
    start: usize,
    old: String,
    new: String,
    before: [u8; 32],
    after: [u8; 32],
}

fn stamp(s: &str) -> [u8; 32] {
    Sha256::digest(s.as_bytes()).into()
}

pub(crate) fn selection(body: &str, range: Option<Range<usize>>) -> Range<usize> {
    range
        .filter(|r| body.get(r.clone()).is_some())
        .unwrap_or(body.len()..body.len())
}

impl History {
    pub fn insert(
        &mut self,
        mut body: String,
        range: Range<usize>,
        new: String,
    ) -> (String, Range<usize>) {
        let range = selection(&body, Some(range));
        let before = stamp(&body);
        if self.undo.last().is_some_and(|e| e.after != before) {
            self.undo.clear();
        }
        self.redo.clear();
        let start = range.start;
        let old = body[range.clone()].to_owned();
        body.replace_range(range, &new);
        let caret = start + new.len();
        self.undo.push(Edit {
            start,
            old,
            new,
            before,
            after: stamp(&body),
        });
        (body, caret..caret)
    }
    pub fn step(&mut self, mut body: String, redo: bool) -> Option<(String, Range<usize>)> {
        let (source, target) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let last = source.last()?;
        let expected = if redo { last.before } else { last.after };
        if stamp(&body) != expected {
            return None;
        }
        let edit = source.pop()?;
        let (old, new) = if redo {
            (&edit.old, &edit.new)
        } else {
            (&edit.new, &edit.old)
        };
        body.replace_range(edit.start..edit.start + old.len(), new);
        let end = edit.start + new.len();
        let selection = if redo { end..end } else { edit.start..end };
        target.push(edit);
        Some((body, selection))
    }
}
#[cfg(test)]
mod tests;
