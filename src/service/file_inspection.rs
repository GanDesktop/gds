//! On-demand content metadata and thumbnails, independent of filesystem listings and UI.
mod audio;
mod error;
mod metadata;
mod thumbnail;

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};

pub use audio::{Error as AudioError, Tags as AudioTags};
pub use error::Error;
pub use metadata::{
    AudioFacts, DirectoryFacts, FileFacts, ImageFacts, LineEndings, Metadata, PixelSize,
    SymlinkFacts, TextEncoding, TextFacts, VideoFacts,
};
pub use thumbnail::{
    DEFAULT_MAX_THUMBNAIL_INVALIDATION_PATHS, EDGE, ExternalProbeReport, ExternalSemaphore,
    ExternalThumbnailers, SandboxError, SandboxMode, Thumbnail, ThumbnailInvalidation,
    ThumbnailerInfo, invalidate_thumbnail_cache,
};

pub const DEFAULT_MAX_THUMBNAIL_SOURCE_MIB: u64 = 32;
pub const DEFAULT_EXTERNAL_THUMBNAIL_TIMEOUT_SECS: u64 = 10;

/// Tunable bounds for on-demand thumbnail decoding and metadata inspection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Options {
    pub max_thumbnail_source_bytes: u64,
    pub external_thumbnail_timeout: Duration,
    pub external_thumbnailers: Option<Arc<ExternalThumbnailers>>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_thumbnail_source_bytes: DEFAULT_MAX_THUMBNAIL_SOURCE_MIB * 1024 * 1024,
            external_thumbnail_timeout: Duration::from_secs(
                DEFAULT_EXTERNAL_THUMBNAIL_TIMEOUT_SECS,
            ),
            external_thumbnailers: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Kind {
    Image,
    Video,
    Audio,
    Text,
    Other,
    Directory,
    Symlink,
}

impl Kind {
    pub fn supports_thumbnail(self) -> bool {
        matches!(self, Self::Image | Self::Audio)
    }
}

/// Listing metadata identifies a version of the source for both cached fields.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Source {
    pub path: PathBuf,
    pub kind: Kind,
    pub mime: Option<Arc<str>>,
    pub mime_ancestors: Vec<Arc<str>>,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

impl Source {
    pub fn supports_thumbnail(&self, options: &Options) -> bool {
        if self.kind.supports_thumbnail() {
            return true;
        }
        matches!(self.kind, Kind::Video | Kind::Text | Kind::Other)
            && options
                .external_thumbnailers
                .as_deref()
                .is_some_and(|ext| ext.has_match(self.mime.as_deref(), &self.mime_ancestors))
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Request {
    Metadata,
    Thumbnail,
    Both,
}

impl Request {
    pub fn metadata(self) -> bool {
        matches!(self, Self::Metadata | Self::Both)
    }

    pub fn thumbnail(self) -> bool {
        matches!(self, Self::Thumbnail | Self::Both)
    }
}

/// Unavailable content (such as an absent cover) is distinct from a read failure.
#[derive(Default)]
pub enum Field<T> {
    #[default]
    NotRequested,
    Available(T),
    Unavailable,
    Failed(Error),
}

#[derive(Default)]
pub struct Inspection {
    pub metadata: Field<Metadata>,
    pub thumbnail: Field<Thumbnail>,
}

impl Source {
    /// Inspect only the requested content. Each field reports its own failure.
    /// Run on a background worker; no audio playback or UI allocation is involved.
    #[cfg(test)]
    pub(crate) fn load(&self, request: Request) -> Inspection {
        self.load_cancellable(request, &tokio_util::sync::CancellationToken::new())
    }

    #[cfg(test)]
    pub(crate) fn load_cancellable(
        &self,
        request: Request,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Inspection {
        self.load_cancellable_with_options(request, Options::default(), cancel)
    }

    pub fn load_cancellable_with_options(
        &self,
        request: Request,
        options: Options,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Inspection {
        if cancel.is_cancelled() {
            return Inspection::default();
        }
        let mut result = Inspection::default();
        if request.thumbnail() {
            result.thumbnail = if !self.supports_thumbnail(&options) {
                if !matches!(self.kind, Kind::Directory | Kind::Symlink)
                    && let Some(thumbnail) = thumbnail::lookup_shared(self.thumbnail_target())
                {
                    Field::Available(thumbnail)
                } else {
                    Field::Unavailable
                }
            } else {
                let (thumbnail, parsed_metadata) = if self.kind == Kind::Audio
                    && request.metadata()
                    && !options.external_thumbnailers.as_deref().is_some_and(|ext| {
                        ext.has_user_override(self.mime.as_deref(), &self.mime_ancestors)
                    }) {
                    self.load_audio_thumbnail_and_metadata(&options, cancel)
                } else {
                    let thumbnail = thumbnail::load_with_lazy_fingerprint(
                        self.thumbnail_target(),
                        || self.generator_fingerprint(&options),
                        || self.generate_cancellable_with_options(&options, cancel),
                    );
                    (thumbnail, None)
                };
                if cancel.is_cancelled() {
                    return Inspection::default();
                }
                if let Some(metadata) = parsed_metadata {
                    result.metadata = Field::Available(metadata);
                }
                match thumbnail {
                    Ok(thumbnail) => Field::Available(thumbnail),
                    Err(Error::NoCover) => Field::Unavailable,
                    Err(error) => Field::Failed(error),
                }
            };
        }
        if cancel.is_cancelled() {
            return Inspection::default();
        }
        if request.metadata() && matches!(result.metadata, Field::NotRequested) {
            result.metadata = match self.metadata() {
                Ok(Metadata::File(FileFacts::Unknown)) => Field::Unavailable,
                Ok(metadata) => Field::Available(metadata),
                Err(error) => Field::Failed(error),
            };
        }
        result
    }

    /// Reuse a single `lofty` parse on thumbnail cache misses without leaving partial
    /// metadata behind if cancellation arrives mid-inspection.
    fn load_audio_thumbnail_and_metadata(
        &self,
        options: &Options,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> (Result<Thumbnail, Error>, Option<Metadata>) {
        let mut parsed_metadata = None;
        let thumbnail = thumbnail::load_with_lazy_fingerprint(
            self.thumbnail_target(),
            || self.generator_fingerprint(options),
            || {
                if cancel.is_cancelled() {
                    return Err(Error::Io(std::io::ErrorKind::Interrupted.into()));
                }
                let file = audio::read(&self.path, lofty::config::ParseOptions::new())?;
                if cancel.is_cancelled() {
                    return Err(Error::Io(std::io::ErrorKind::Interrupted.into()));
                }
                parsed_metadata = Some(Metadata::File(FileFacts::Audio(
                    audio::Metadata::from_file(&file).into(),
                )));
                thumbnail::cover(&file, options.max_thumbnail_source_bytes)
            },
        );
        if cancel.is_cancelled() {
            return (Err(Error::Io(std::io::ErrorKind::Interrupted.into())), None);
        }
        (thumbnail, parsed_metadata)
    }

    /// # Errors
    /// Reports inaccessible sources or unreadable file headers.
    fn metadata(&self) -> Result<Metadata, Error> {
        match self.kind {
            Kind::Directory => return Ok(metadata::probe_directory(&self.path)?),
            Kind::Symlink => {
                return Ok(Metadata::Symlink(SymlinkFacts {
                    target: std::fs::read_link(&self.path)?,
                }));
            }
            Kind::Audio => match audio::Metadata::read(&self.path) {
                Ok(audio) => return Ok(Metadata::File(FileFacts::Audio(audio.into()))),
                Err(error) => {
                    tracing::debug!(path = %self.path.display(), %error, "audio metadata unavailable; using header probe")
                }
            },
            _ => {}
        }
        metadata::probe_path(
            &self.path,
            self.size,
            metadata::ProbeHint {
                text: self.kind == Kind::Text,
                audio: self.kind == Kind::Audio,
            },
        )
        .map_err(Error::from)
    }
}
