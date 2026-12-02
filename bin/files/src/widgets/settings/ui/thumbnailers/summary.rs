//! MIME classification, format summary labels, tooltips, and sandbox diagnostics for external
//! thumbnailers shown in Settings.

use gds::i18n;
use gds::service::file_inspection::{SandboxError, ThumbnailerInfo};

const MAX_ENTRY_CATEGORIES: usize = 3;
const MAX_TOOLTIP_MIMES: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MediaCategory {
    Video,
    Audio,
    Pdf,
    Office,
    Ebook,
    Comics,
    Document,
    Font,
    Image,
    Model3d,
    Other,
}

impl MediaCategory {
    fn i18n_key(self) -> &'static str {
        match self {
            Self::Video => "thumbnailers-cat-video",
            Self::Audio => "thumbnailers-cat-audio",
            Self::Pdf => "thumbnailers-cat-pdf",
            Self::Office => "thumbnailers-cat-office",
            Self::Ebook => "thumbnailers-cat-ebook",
            Self::Comics => "thumbnailers-cat-comics",
            Self::Document => "thumbnailers-cat-document",
            Self::Font => "thumbnailers-cat-font",
            Self::Image => "thumbnailers-cat-image",
            Self::Model3d => "thumbnailers-cat-3d",
            Self::Other => "thumbnailers-cat-other",
        }
    }

    fn label(self) -> String {
        i18n::text(self.i18n_key())
    }
}

fn classify_mime(mime: &str) -> MediaCategory {
    let mime = mime.trim().to_ascii_lowercase();
    if mime.starts_with("video/")
        || matches!(
            mime.as_str(),
            "application/mxf"
                | "application/vnd.ms-asf"
                | "application/vnd.rn-realmedia"
                | "application/x-matroska"
        )
    {
        return MediaCategory::Video;
    }
    if mime.starts_with("audio/") || mime == "application/x-flac" {
        return MediaCategory::Audio;
    }
    if matches!(
        mime.as_str(),
        "application/pdf"
            | "application/x-ext-pdf"
            | "application/x-bzpdf"
            | "application/x-gzpdf"
            | "application/x-xzpdf"
    ) {
        return MediaCategory::Pdf;
    }
    if mime.starts_with("application/vnd.oasis.opendocument.")
        || mime.starts_with("application/vnd.openxmlformats-officedocument.")
        || mime.starts_with("application/vnd.sun.xml.")
        || matches!(
            mime.as_str(),
            "application/msword"
                | "application/vnd.ms-excel"
                | "application/vnd.ms-powerpoint"
                | "application/rtf"
                | "text/rtf"
        )
    {
        return MediaCategory::Office;
    }
    if matches!(
        mime.as_str(),
        "application/epub+zip"
            | "application/x-mobipocket-ebook"
            | "application/vnd.amazon.mobi8-ebook"
            | "application/x-fictionbook+xml"
    ) {
        return MediaCategory::Ebook;
    }
    if mime.starts_with("application/vnd.comicbook")
        || matches!(
            mime.as_str(),
            "application/x-cb7"
                | "application/x-cbr"
                | "application/x-cbt"
                | "application/x-cbz"
                | "application/x-ext-cb7"
                | "application/x-ext-cbr"
                | "application/x-ext-cbt"
                | "application/x-ext-cbz"
        )
    {
        return MediaCategory::Comics;
    }
    if mime.starts_with("image/vnd.djvu")
        || matches!(
            mime.as_str(),
            "application/x-ext-djv"
                | "application/x-ext-djvu"
                | "application/illustrator"
                | "application/postscript"
                | "application/oxps"
                | "application/vnd.ms-xpsdocument"
        )
    {
        return MediaCategory::Document;
    }
    if mime.starts_with("font/")
        || mime.starts_with("application/x-font-")
        || mime == "application/vnd.ms-opentype"
    {
        return MediaCategory::Font;
    }
    if mime.starts_with("image/") || matches!(mime.as_str(), "application/ico" | "text/ico") {
        return MediaCategory::Image;
    }
    if mime.starts_with("model/") || mime == "application/x-blender" {
        return MediaCategory::Model3d;
    }
    MediaCategory::Other
}

fn exact_format_label(mime: &str) -> Option<&'static str> {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/avif" => Some("AVIF"),
        "image/jxl" => Some("JPEG XL"),
        "image/heif" | "image/heic" => Some("HEIF"),
        "image/webp" => Some("WebP"),
        "image/svg+xml" | "image/svg+xml-compressed" => Some("SVG"),
        "application/epub+zip" => Some("EPUB"),
        "application/x-mobipocket-ebook" => Some("MOBI"),
        "application/vnd.amazon.mobi8-ebook" => Some("AZW3"),
        "application/pdf" => Some("PDF"),
        "application/x-blender" => Some("Blender"),
        _ => None,
    }
}

fn collect_categories<'a>(mimes: impl IntoIterator<Item = &'a str>) -> Vec<MediaCategory> {
    let mut categories: Vec<MediaCategory> = mimes.into_iter().map(classify_mime).collect();
    categories.sort();
    categories.dedup();
    if categories.len() > 1 {
        categories.retain(|category| *category != MediaCategory::Other);
    }
    categories
}

pub(super) fn summarize_entry_formats(mime_types: &[String]) -> String {
    let sep = i18n::text("thumbnailers-list-sep");
    if !mime_types.is_empty() && mime_types.len() <= 3 {
        let mut exact = Vec::with_capacity(mime_types.len());
        let mut all_exact = true;
        for mime in mime_types {
            if let Some(label) = exact_format_label(mime) {
                if !exact.contains(&label) {
                    exact.push(label);
                }
            } else {
                all_exact = false;
                break;
            }
        }
        if all_exact && !exact.is_empty() {
            return exact.join(&sep);
        }
    }

    let categories = collect_categories(mime_types.iter().map(String::as_str));
    let summary = categories
        .into_iter()
        .take(MAX_ENTRY_CATEGORIES)
        .map(MediaCategory::label)
        .collect::<Vec<_>>()
        .join(&sep);
    if mime_types.len() > 1 {
        gds::t!(
            "thumbnailers-formats-count",
            summary = summary,
            count = mime_types.len() as i64
        )
    } else {
        summary
    }
}

pub(super) fn summarize_all_categories(entries: &[ThumbnailerInfo]) -> String {
    let categories = collect_categories(
        entries
            .iter()
            .flat_map(|entry| entry.mime_types.iter().map(String::as_str)),
    );
    categories
        .into_iter()
        .map(MediaCategory::label)
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(super) fn format_entry_tooltip(entry: &ThumbnailerInfo) -> String {
    let mimes = if entry.mime_types.len() <= MAX_TOOLTIP_MIMES {
        entry.mime_types.join(", ")
    } else {
        let shown = entry.mime_types[..MAX_TOOLTIP_MIMES].join(", ");
        let rest = entry.mime_types.len() - MAX_TOOLTIP_MIMES;
        gds::t!(
            "thumbnailers-tooltip-more",
            shown = shown,
            rest = rest as i64,
            total = entry.mime_types.len() as i64
        )
    };
    format!("{}\n{mimes}", entry.path.display())
}

pub(super) fn format_sandbox_error(error: &SandboxError) -> String {
    match error {
        SandboxError::UnsupportedPlatform => i18n::text("thumbnailers-unsupported-platform"),
        SandboxError::NotFound(path) => {
            gds::t!("thumbnailers-not-found", path = path.display().to_string())
        }
        SandboxError::NotExecutable(path) => {
            gds::t!(
                "thumbnailers-not-executable",
                path = path.display().to_string()
            )
        }
        SandboxError::ProbeFailed(detail) => {
            gds::t!("thumbnailers-probe-failed", detail = detail.as_str())
        }
    }
}
