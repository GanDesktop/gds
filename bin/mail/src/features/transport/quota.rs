//! Report each server quota root and resource independently (RFC 9208).
use super::{Account, Protocol, worker};
use crate::entities::diagnostics::{Check, Outcome};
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
    let result: Result<Quota> = (|| {
        let response = worker(
            account,
            Protocol::Imap,
            "quota",
            &serde_json::to_vec(&folder)?,
        )?;
        Ok(serde_json::from_slice(&response)?)
    })();
    crate::features::diagnostics::record(
        Check::ImapQuota,
        match &result {
            Ok(q) => q.outcome(),
            Err(e) => super::diagnostics::outcome(e),
        },
    );
    result
}
impl Quota {
    pub(super) fn outcome(&self) -> Outcome {
        if !self.supported {
            Outcome::Unsupported
        } else if self.resources.iter().any(|r| r.used >= r.limit) {
            Outcome::Quota
        } else {
            Outcome::Ok
        }
    }
}
