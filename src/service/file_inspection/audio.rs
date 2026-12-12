//! Audio tags, stream properties and embedded artwork, without decoding audio.
use std::{
    io::{self, BufReader},
    path::Path,
    time::Duration,
};

use crate::persistence::regular_file::{self, SymlinkPolicy};

use lofty::{
    config::ParseOptions,
    file::{AudioFile, FileType, TaggedFile, TaggedFileExt},
    picture::PictureType,
    probe::Probe,
    tag::Accessor,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub track: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub tags: Tags,
    pub duration: Option<Duration>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub bit_depth: Option<u16>,
    /// Audio bitrate in bits per second.
    pub bitrate: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot read audio: {0}")]
    Io(#[from] std::io::Error),
    #[error("cannot parse audio metadata: {0}")]
    Parse(#[from] lofty::error::FileParseError),
    #[error("the audio source is not a regular file")]
    NotFile,
}

impl Metadata {
    /// Read tags and stream properties, skipping artwork allocations.
    ///
    /// # Errors
    /// Reports inaccessible, malformed or unsupported audio files.
    pub(super) fn read(path: &Path) -> Result<Self, Error> {
        let file = read(path, ParseOptions::new().read_cover_art(false))?;
        Ok(Self::from_file(&file))
    }

    pub(super) fn from_file(file: &TaggedFile) -> Self {
        let properties = file.properties();
        let mut tags = Tags::default();
        // Prefer the native tag, filling missing fields from secondary tags.
        for tag in file.primary_tag().into_iter().chain(file.tags()) {
            tags.title = tags.title.or_else(|| tag.title().map(|s| s.into_owned()));
            tags.artist = tags.artist.or_else(|| tag.artist().map(|s| s.into_owned()));
            tags.album = tags.album.or_else(|| tag.album().map(|s| s.into_owned()));
            tags.genre = tags.genre.or_else(|| tag.genre().map(|s| s.into_owned()));
            tags.year = tags
                .year
                .or_else(|| tag.date().map(|date| u32::from(date.year)));
            tags.track = tags.track.or_else(|| tag.track());
        }
        Self {
            tags,
            duration: (!properties.duration().is_zero()).then_some(properties.duration()),
            sample_rate: properties.sample_rate(),
            channels: properties.channels().map(u16::from),
            bit_depth: properties.bit_depth().map(u16::from),
            bitrate: properties
                .audio_bitrate()
                .map(|rate| u64::from(rate) * 1000),
        }
    }
}

/// Extract the front cover, falling back to the first embedded picture.
///
/// # Errors
/// Reports inaccessible, malformed or unsupported audio files.
pub fn cover(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    let file = read(path, ParseOptions::new().read_properties(false))?;
    Ok(picture(&file).map(|picture| picture.data().to_vec()))
}

pub(super) fn picture(file: &TaggedFile) -> Option<&lofty::picture::Picture> {
    let mut pictures = file.tags().iter().flat_map(|tag| tag.pictures());
    pictures
        .clone()
        .find(|picture| picture.pic_type() == PictureType::CoverFront)
        .or_else(|| pictures.next())
}

/// Probes stream properties and tags from a seekable reader via `lofty`, skipping artwork.
///
/// Raw MPEG frame sync without an `ID3` header is only accepted when `allow_raw_mpeg` is true so
/// arbitrary binary prefixes do not false-positive as MP3.
pub(super) fn probe_reader<R: io::Read + io::Seek>(
    reader: &mut R,
    prefix: &[u8],
    allow_raw_mpeg: bool,
) -> Option<Metadata> {
    reader.seek(io::SeekFrom::Start(0)).ok()?;
    let probe = Probe::new(&mut *reader).guess_file_type().ok()?;
    let file_type = probe.file_type()?;
    if file_type == FileType::Mpeg && !allow_raw_mpeg && !prefix.starts_with(b"ID3") {
        let _ = reader.seek(io::SeekFrom::Start(0));
        return None;
    }
    let tagged = probe
        .options(ParseOptions::new().read_cover_art(false))
        .read()
        .ok()?;
    Some(Metadata::from_file(&tagged))
}

/// # Errors
/// Reports non-regular files, I/O failures and metadata parsing failures.
pub(super) fn read(path: &Path, options: ParseOptions) -> Result<TaggedFile, Error> {
    let opened = regular_file::open(path, SymlinkPolicy::Follow).map_err(|error| {
        if super::error::is_not_regular_file(&error) {
            Error::NotFile
        } else {
            Error::Io(error)
        }
    })?;
    let reader = BufReader::new(opened.file);
    let probe = match FileType::from_path(path) {
        Some(file_type) => Probe::with_file_type(reader, file_type),
        None => Probe::new(reader),
    };
    Ok(probe.guess_file_type()?.options(options).read()?)
}
