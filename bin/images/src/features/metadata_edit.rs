//! Non-destructive metadata draft mutations committed on save.

#[cfg(test)]
mod tests;

use crate::entities::metadata::MetadataState;

/// Stages privacy-metadata stripping into the document's metadata draft so the file on
/// disk is only modified when the user explicitly saves.
pub fn clear_privacy_in_draft(meta: &mut MetadataState) {
    meta.clear_privacy();
}
