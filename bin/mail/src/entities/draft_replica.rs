//! Serializable boundary between the local draft store and the IMAP worker.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Head {
    pub folder: String,
    pub epoch: u32,
    pub uid: u32,
    pub version: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Base {
    pub head: Head,
    pub hash: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Bundle {
    pub fields: serde_json::Value,
    pub blobs: BTreeMap<Uuid, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub checksums: BTreeMap<Uuid, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub related: BTreeMap<String, Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Variant {
    pub head: Head,
    pub bundle: Bundle,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Conflict {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub local_files: BTreeMap<Uuid, String>,
    pub id: Uuid,
    pub variants: Vec<Variant>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Choice {
    pub heads: Vec<Head>,
    #[serde(default)]
    pub preferred: Option<(Head, String)>,
}
#[derive(Debug, Serialize)]
pub(crate) struct Local {
    pub hash: Option<String>,
    pub base: Option<Base>,
    pub bundle: Option<Bundle>,
    pub choice: Option<Choice>,
    pub conflict: bool,
    pub intent: Option<String>,
}
#[derive(Debug, Serialize)]
pub(crate) struct Request {
    pub private: Vec<Uuid>,
    pub local: BTreeMap<Uuid, Local>,
    pub protected: Option<Uuid>,
}
#[derive(Debug, Deserialize)]
pub(crate) struct Update {
    pub id: Uuid,
    pub observed: Option<String>,
    pub kind: Kind,
    pub head: Option<Head>,
    pub bundle: Option<Bundle>,
    #[serde(default)]
    pub variants: Vec<Variant>,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Base,
    Adopt,
    Gone,
    Conflict,
}
#[derive(Debug, Deserialize)]
pub(crate) struct Reply {
    pub folder: Option<String>,
    pub updates: Vec<Update>,
    pub errors: Vec<String>,
}
