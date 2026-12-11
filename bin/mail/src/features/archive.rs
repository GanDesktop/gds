//! Mail kept independently of every server account and its downloadable cache.
use crate::entities::{archive::Stored, message::Message};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{io::Read, path::Path};
mod exchange;
use crate::entities::archive::mbox;
mod staged;
pub(crate) use exchange::{export, import};
#[derive(Debug, Default, Serialize)]
pub(crate) struct Report {
    pub completed: usize,
    pub duplicates: Vec<String>,
    pub failures: Vec<(String, String)>,
    pub cancelled: bool,
    pub resumed_after: u64,
}
impl Report {
    fn record(&mut self, result: Result<Stored>, source: String) {
        match result {
            Ok(s) if s.duplicate => self.duplicates.push(source),
            Ok(_) => self.completed += 1,
            Err(e) => self.failures.push((source, format!("{e:#}"))),
        }
    }
}

pub(crate) use crate::entities::archive::open;
pub(crate) fn read(id: &str) -> Result<Message> {
    let db = open()?;
    let mut blob = db.raw(id)?;
    ensure!(
        blob.len() <= crate::entities::message::mime::MAX_DOCUMENT,
        "This message exceeds the reader limit. Export its original EML to read it externally."
    );
    let mut raw = Vec::with_capacity(blob.len());
    blob.read_to_end(&mut raw)?;
    Message::parse(&raw)
}
pub(crate) fn restore(path: &Path) -> Result<usize> {
    open()?
        .restore(path)
        .context("Could not restore local mail")
}

#[cfg(test)]
mod tests;
