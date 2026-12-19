//! Draft state holding inspected container metadata, 7 editable EXIF/PNG fields, and desktop tags.

use gds::service::image::metadata::{EditableFields, MetadataBundle};

#[derive(Clone, Debug)]
pub struct MetadataState {
    pub bundle: MetadataBundle,
    pub draft: EditableFields,
    pub original_tags: Vec<String>,
    pub tags: Vec<String>,
    pub strip_privacy_on_save: bool,
    pub tags_dirty: bool,
}

impl MetadataState {
    pub fn from_bundle(bundle: MetadataBundle, tags: Vec<String>) -> Self {
        let draft = bundle.editable.clone();
        Self {
            bundle,
            draft,
            original_tags: tags.clone(),
            tags,
            strip_privacy_on_save: false,
            tags_dirty: false,
        }
    }

    pub fn clear_privacy(&mut self) {
        self.draft.artist = None;
        self.draft.copyright = None;
        self.draft.gps = None;
        self.strip_privacy_on_save = true;
    }

    pub fn has_editable_field_changes(&self) -> bool {
        self.draft.normalized() != self.bundle.editable.normalized()
    }

    pub fn pending_edits(&self) -> Option<EditableFields> {
        self.has_editable_field_changes()
            .then(|| self.draft.normalized())
    }

    /// Applies user edits from the metadata modal as unsaved draft changes.
    ///
    /// If privacy stripping was previously staged and the user explicitly sets a privacy-sensitive
    /// field (`artist`, `copyright`, or `gps`), privacy stripping is automatically disarmed so the
    /// newly entered fields are preserved on save.
    pub fn apply_edit(&mut self, fields: EditableFields, tags: Vec<String>) {
        let normalized = fields.normalized();
        if self.strip_privacy_on_save
            && (normalized.artist.is_some()
                || normalized.copyright.is_some()
                || normalized.gps.is_some())
        {
            self.strip_privacy_on_save = false;
        }
        self.draft = normalized;
        self.tags_dirty = tags != self.original_tags;
        self.tags = tags;
    }

    pub fn is_dirty(&self) -> bool {
        self.strip_privacy_on_save || self.tags_dirty || self.has_editable_field_changes()
    }
}
