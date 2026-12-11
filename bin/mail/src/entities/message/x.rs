//! Message types and MIME operations used by the durable inbox.
pub(crate) mod inbox {
    pub(crate) use super::super::{
        Document, decoded_body, has_file,
        labels::{Scope, Tag},
        mime, wire_bytes,
    };
}
