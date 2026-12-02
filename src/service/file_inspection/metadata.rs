//! Typed content metadata and bounded header probes.
//!
//! Signature probes read at most [`PREFIX_BYTES`] from the start of a regular file;
//! ISO-BMFF containers walk box headers with `Seek` so trailing `moov` metadata is
//! found without reading `mdat` payloads or sample tables.
//! Thumbnail decoding runs independently in the shared thumbnail service.
//! Parsers never walk past their bounds: a truncated header simply yields fewer
//! fields instead of a failure.
//!
//! Formats whose metadata lives only in unindexed trailers (Ogg granule of the last
//! page, PDF trailers, ZIP central directories) stay `None`.

mod audio;
mod image;
mod iso_bmff;
#[cfg(test)]
mod tests;
mod text;

#[cfg(test)]
use std::io::Cursor;
use std::{
    fs,
    io::{self, BufReader, Read, Seek},
    path::{Path, PathBuf},
    time::Duration,
};

use crate::persistence::regular_file::{self, SymlinkPolicy};

use audio::{mp3_facts, prefix_audio_facts};
use image::image_facts;
use iso_bmff::{
    audio_from_iso, container_video_facts, is_iso_start, iso_facts, iso_is_audio, video_from_iso,
};
use text::text_facts;
#[cfg(test)]
use text::valid_utf8_sample;

/// Bytes sampled from a file for format and header metadata.
const PREFIX_BYTES: usize = 256 * 1024;

/// Direct children inspected for a folder; counting stops at this bound.
const DIRECTORY_CHILD_LIMIT: usize = 256;

/// Content information from a file, directory or symbolic link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Metadata {
    File(FileFacts),
    Directory(DirectoryFacts),
    Symlink(SymlinkFacts),
}

/// Type-specific content information from a regular file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileFacts {
    Image(ImageFacts),
    Audio(AudioFacts),
    Video(VideoFacts),
    Text(TextFacts),
    /// Bytes were read but no supported structure was recognised.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageFacts {
    pub format: ImageKind,
    pub size: Option<PixelSize>,
    pub bit_depth: Option<u8>,
    /// Only reported for formats whose header states transparency structurally.
    pub alpha: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelSize {
    pub width: u32,
    pub height: u32,
}

impl PixelSize {
    fn new(width: u32, height: u32) -> Option<Self> {
        (width > 0 && height > 0).then_some(Self { width, height })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
    WebP,
    Bmp,
    Tiff,
    Ico,
    Pnm,
    Tga,
    Dds,
    OpenExr,
    RadianceHdr,
    Farbfeld,
    Avif,
    Qoi,
}

impl ImageKind {
    fn from_format(format: ::image::ImageFormat) -> Option<Self> {
        Some(match format {
            ::image::ImageFormat::Png => Self::Png,
            ::image::ImageFormat::Jpeg => Self::Jpeg,
            ::image::ImageFormat::Gif => Self::Gif,
            ::image::ImageFormat::WebP => Self::WebP,
            ::image::ImageFormat::Bmp => Self::Bmp,
            ::image::ImageFormat::Tiff => Self::Tiff,
            ::image::ImageFormat::Ico => Self::Ico,
            ::image::ImageFormat::Pnm => Self::Pnm,
            ::image::ImageFormat::Tga => Self::Tga,
            ::image::ImageFormat::Dds => Self::Dds,
            ::image::ImageFormat::OpenExr => Self::OpenExr,
            ::image::ImageFormat::Hdr => Self::RadianceHdr,
            ::image::ImageFormat::Farbfeld => Self::Farbfeld,
            ::image::ImageFormat::Avif => Self::Avif,
            ::image::ImageFormat::Qoi => Self::Qoi,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Gif => "GIF",
            Self::WebP => "WebP",
            Self::Bmp => "BMP",
            Self::Tiff => "TIFF",
            Self::Ico => "ICO",
            Self::Pnm => "PNM",
            Self::Tga => "TGA",
            Self::Dds => "DDS",
            Self::OpenExr => "OpenEXR",
            Self::RadianceHdr => "Radiance HDR",
            Self::Farbfeld => "Farbfeld",
            Self::Avif => "AVIF",
            Self::Qoi => "QOI",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioFacts {
    pub format: AudioKind,
    pub tags: super::audio::Tags,
    pub duration: Option<Duration>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub bit_depth: Option<u16>,
    pub bitrate: Option<u64>,
}

impl From<super::audio::Metadata> for AudioFacts {
    fn from(metadata: super::audio::Metadata) -> Self {
        Self {
            format: AudioKind::Tagged(metadata.format),
            tags: metadata.tags,
            duration: metadata.duration,
            sample_rate: metadata.sample_rate,
            channels: metadata.channels,
            bit_depth: metadata.bit_depth,
            bitrate: metadata.bitrate,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioKind {
    Wav,
    Flac,
    OggVorbis,
    Opus,
    Mp3,
    M4a,
    Tagged(&'static str),
}

impl AudioKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wav => "WAV",
            Self::Flac => "FLAC",
            Self::OggVorbis => "Ogg Vorbis",
            Self::Opus => "Opus",
            Self::Mp3 => "MP3",
            Self::M4a => "M4A",
            Self::Tagged(format) => format,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoFacts {
    pub format: VideoKind,
    pub duration: Option<Duration>,
    pub dimensions: Option<PixelSize>,
    pub codec: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoKind {
    Mp4,
    QuickTime,
    ThreeGpp,
    Avi,
    WebM,
    Matroska,
}

impl VideoKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MPEG-4",
            Self::QuickTime => "QuickTime",
            Self::ThreeGpp => "3GPP",
            Self::Avi => "AVI",
            Self::WebM => "WebM",
            Self::Matroska => "Matroska",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextFacts {
    pub encoding: TextEncoding,
    pub line_endings: Option<LineEndings>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Utf32Le,
    Utf32Be,
}

impl TextEncoding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Utf32Le => "UTF-32 LE",
            Self::Utf32Be => "UTF-32 BE",
        }
    }

    fn is_utf8(self) -> bool {
        matches!(self, Self::Utf8 | Self::Utf8Bom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEndings {
    Lf,
    Crlf,
    Cr,
    Mixed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirectoryFacts {
    pub folders: u32,
    pub files: u32,
    pub links: u32,
    /// The directory holds more children than [`DIRECTORY_CHILD_LIMIT`].
    pub capped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymlinkFacts {
    pub target: PathBuf,
}

/// Inspect a regular file from disk, bounding signature reads to [`PREFIX_BYTES`]
/// and walking ISO-BMFF box headers via `Seek`.
///
/// Directories, FIFOs and device nodes are refused before opening so a preview
/// never blocks on a special file.
///
/// # Errors
/// Returns the I/O error when the path is not a regular file or cannot be read.
pub(super) fn probe_path(path: &Path, size: Option<u64>, hint: ProbeHint) -> io::Result<Metadata> {
    let opened = regular_file::open(path, SymlinkPolicy::Follow)?;
    let file_len = opened.metadata.len();
    let mut reader = BufReader::new(opened.file);
    let mut prefix = Vec::with_capacity(file_len.min(PREFIX_BYTES as u64) as usize);
    reader
        .by_ref()
        .take(PREFIX_BYTES as u64)
        .read_to_end(&mut prefix)?;
    Ok(probe_reader(
        size.or(Some(file_len)),
        hint,
        &prefix,
        &mut reader,
        file_len,
    ))
}

/// What the directory listing already believes about a file's content.
///
/// These hints gate the weak signatures: text is plain bytes and an MP3 frame
/// sync can occur inside any binary, so neither is claimed without them.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ProbeHint {
    pub text: bool,
    pub audio: bool,
}

#[cfg(test)]
fn probe_file(size: Option<u64>, hint: ProbeHint, bytes: &[u8]) -> Metadata {
    let prefix = &bytes[..bytes.len().min(PREFIX_BYTES)];
    let mut cursor = Cursor::new(bytes);
    probe_reader(size, hint, prefix, &mut cursor, bytes.len() as u64)
}

/// Inspect a regular file from its initial prefix and seekable stream.
///
/// `hint` comes from the directory listing's content category and keeps
/// arbitrary binaries from being presented as text or MP3.
fn probe_reader<R: Read + Seek>(
    size: Option<u64>,
    hint: ProbeHint,
    prefix: &[u8],
    reader: &mut R,
    stream_len: u64,
) -> Metadata {
    if prefix.is_empty() {
        return Metadata::File(FileFacts::Unknown);
    }
    if let Ok(format) = ::image::guess_format(prefix)
        && let Some(image) = image_facts(format, prefix)
    {
        return Metadata::File(FileFacts::Image(image));
    }
    if let Some(audio) = prefix_audio_facts(prefix, size) {
        return Metadata::File(FileFacts::Audio(audio));
    }
    if let Some(video) = container_video_facts(prefix) {
        return Metadata::File(FileFacts::Video(video));
    }
    if is_iso_start(prefix)
        && let Some(iso) = iso_facts(reader, stream_len)
    {
        if iso_is_audio(iso.brand, &iso.info) {
            return Metadata::File(FileFacts::Audio(audio_from_iso(&iso.info, size)));
        }
        return Metadata::File(FileFacts::Video(video_from_iso(&iso)));
    }
    if hint.audio
        && let Some(mp3) = mp3_facts(prefix, size)
    {
        return Metadata::File(FileFacts::Audio(mp3));
    }
    if hint.text
        && let Some(text) = text_facts(prefix, prefix.len() == PREFIX_BYTES)
    {
        return Metadata::File(FileFacts::Text(text));
    }
    Metadata::File(FileFacts::Unknown)
}

/// Count one level of direct children, never recursing.
/// # Errors
/// Reports inaccessible directories or entries whose type cannot be read.
pub(super) fn probe_directory(path: &Path) -> io::Result<Metadata> {
    let mut facts = DirectoryFacts::default();
    let mut entries = fs::read_dir(path)?;
    for entry in entries.by_ref().take(DIRECTORY_CHILD_LIMIT) {
        let file_type = entry?.file_type()?;
        if file_type.is_dir() {
            facts.folders += 1;
        } else if file_type.is_symlink() {
            facts.links += 1;
        } else {
            facts.files += 1;
        }
    }
    facts.capped = entries.next().transpose()?.is_some();
    Ok(Metadata::Directory(facts))
}

fn duration_of(timescale: Option<u32>, units: Option<u64>) -> Option<Duration> {
    let scale = u64::from(timescale.filter(|value| *value > 0)?);
    let units = units.filter(|value| *value > 0)?;
    let secs = units / scale;
    let nanos = ((u128::from(units % scale) * 1_000_000_000) / u128::from(scale)) as u32;
    Some(Duration::new(secs, nanos))
}

fn average_bitrate(size: Option<u64>, duration: Option<Duration>) -> Option<u64> {
    let size = size?;
    let duration = duration?.as_secs_f64();
    (duration > 0.0).then(|| (size as f64 * 8.0 / duration) as u64)
}

fn u32_be(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}
