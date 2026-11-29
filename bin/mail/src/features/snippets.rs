//! Literal named substitutions and undoable replacements in a plain-text draft.
use std::{collections::BTreeMap, ops::Range};

use crate::{entities::snippet::Library, features::transport::Account, shared::data::data_dir};
use anyhow::Result;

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

#[cfg(test)]
mod tests;
