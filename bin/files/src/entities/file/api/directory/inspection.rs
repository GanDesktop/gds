//! Project filesystem entries onto the shared content inspection service.
use super::{ContentCategory, DesktopEntryIconInfo, Entry, EntryKind};
use gds::service::file_inspection::{Kind, Source};

impl Entry {
    fn inspection_kind(&self) -> Kind {
        match self.kind {
            EntryKind::Directory => Kind::Directory,
            EntryKind::SymbolicLink => Kind::Symlink,
            _ => match self.details.content.as_ref() {
                Some(content) if content.category == ContentCategory::Image => Kind::Image,
                Some(content) if content.category == ContentCategory::Audio => Kind::Audio,
                Some(content) if content.category == ContentCategory::Video => Kind::Video,
                Some(content) if content.text_previewable => Kind::Text,
                _ => Kind::Other,
            },
        }
    }

    pub fn inspection_source(&self) -> Source {
        let kind = self.inspection_kind();
        let mime = self
            .details
            .content
            .as_ref()
            .and_then(|content| content.mime.clone());
        let mime_ancestors = mime
            .as_deref()
            .map(|mime| self.mime_generation.mime_ancestors(mime))
            .unwrap_or_default();
        Source {
            path: self.path.clone(),
            kind,
            mime,
            mime_ancestors,
            size: self.size,
            modified: self.modified,
        }
    }

    pub fn thumbnail_source(&self, cache: &gds::ui::file_inspection::Cache) -> Option<Source> {
        if self.kind != EntryKind::File {
            return None;
        }
        let kind = self.inspection_kind();
        if !kind.supports_thumbnail() && !cache.has_external_thumbnailers() {
            return None;
        }
        let source = self.inspection_source();
        cache.supports_thumbnail(&source).then_some(source)
    }

    /// Image source for a trusted `.desktop` launcher specifying an absolute
    /// `Icon=/path/to/icon` file per Desktop Entry Spec 1.5.
    pub fn desktop_icon_source(&self, cache: &gds::ui::file_inspection::Cache) -> Option<Source> {
        let info = self.details.desktop_entry.as_ref()?;
        if !info.trust.is_trusted() {
            return None;
        }
        let Some(DesktopEntryIconInfo::Path {
            path: icon_path,
            size,
            modified,
        }) = info.icon.as_ref()
        else {
            return None;
        };
        let mime = icon_path
            .file_name()
            .and_then(|name| self.mime_generation.detect_from_name(name))
            .and_then(|detected| detected.mime);
        let source = Source {
            path: icon_path.clone(),
            kind: Kind::Image,
            mime,
            mime_ancestors: Vec::new(),
            size: *size,
            modified: *modified,
        };
        cache.supports_thumbnail(&source).then_some(source)
    }
}
