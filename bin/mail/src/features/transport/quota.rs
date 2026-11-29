//! Report each server quota root and resource independently (RFC 9208).
use super::{Account, Protocol, worker};
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
pub(crate) struct Quota {
    pub supported: bool,
    pub resources: Vec<Resource>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Resource {
    pub root: String,
    pub resource: String,
    pub used: u64,
    pub limit: u64,
}

pub(crate) fn read(account: &Account, folder: &str) -> Result<Quota> {
    let response = worker(
        account,
        Protocol::Imap,
        "quota",
        &serde_json::to_vec(&folder)?,
    )?;
    Ok(serde_json::from_slice(&response)?)
}
