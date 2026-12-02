//! Seek-bounded ISO-BMFF (MP4 / QuickTime / 3GPP / M4A) and AVI/EBML container header probes.

use std::io::{Read, Seek, SeekFrom};

use mp4_atom::{
    Atom as _, Audio as IsoAudioEntry, Decode as _, DecodeMaybe as _, FourCC, Ftyp, Hdlr,
    Header as IsoHeader, Mdhd, Mdia, Minf, Moov, Mvhd, ReadFrom, Stbl, Stsd, Tkhd, Trak,
    Visual as IsoVisualEntry,
};

use super::{
    AudioFacts, AudioKind, PixelSize, VideoFacts, VideoKind, average_bitrate, duration_of, u32_be,
};

/// Maximum leaf atom payload buffered when probing ISO-BMFF headers.
const MAX_ISO_LEAF_BYTES: u64 = 64 * 1024;

/// Maximum sibling boxes inspected in a single ISO-BMFF container.
const MAX_ISO_SIBLINGS: usize = 256;

/// Maximum tracks recorded from a movie header.
const MAX_ISO_TRACKS: usize = 64;

pub(super) struct IsoFile {
    pub(super) brand: [u8; 4],
    pub(super) info: IsoInfo,
}

struct IsoTrack {
    handler: Option<[u8; 4]>,
    timescale: Option<u32>,
    duration: Option<u64>,
    codec: Option<[u8; 4]>,
    dimensions: Option<PixelSize>,
    channels: Option<u16>,
    bit_depth: Option<u16>,
    sample_rate: Option<u32>,
}

#[derive(Default)]
pub(super) struct IsoInfo {
    movie_timescale: Option<u32>,
    movie_duration: Option<u64>,
    tracks: Vec<IsoTrack>,
}

struct BoxSpan {
    kind: FourCC,
    body_start: u64,
    box_end: u64,
}

impl BoxSpan {
    fn body_len(&self) -> u64 {
        self.box_end - self.body_start
    }
}

pub(super) fn is_iso_start(prefix: &[u8]) -> bool {
    let mut slice = prefix;
    let Ok(Some(header)) = IsoHeader::decode_maybe(&mut slice) else {
        return false;
    };
    matches!(
        &<[u8; 4]>::from(header.kind),
        b"ftyp" | b"styp" | b"pdin" | b"free" | b"skip" | b"wide" | b"moov" | b"mdat"
    )
}

fn seek_to<R: Read + Seek>(reader: &mut R, target: u64) -> Option<()> {
    let current = reader.stream_position().ok()?;
    if current == target {
        return Some(());
    }
    if let Ok(delta) = i64::try_from(i128::from(target) - i128::from(current)) {
        reader.seek(SeekFrom::Current(delta)).ok()?;
    } else {
        reader.seek(SeekFrom::Start(target)).ok()?;
    }
    Some(())
}

fn next_box<R: Read + Seek>(
    reader: &mut R,
    cursor: &mut u64,
    container_end: u64,
) -> Option<BoxSpan> {
    if *cursor >= container_end || container_end - *cursor < 8 {
        return None;
    }
    seek_to(reader, *cursor)?;
    let header = <Option<IsoHeader> as ReadFrom>::read_from(reader).ok()??;
    let body_start = reader.stream_position().ok()?;
    let box_end = match header.size {
        Some(payload) => body_start.checked_add(u64::try_from(payload).ok()?)?,
        None => container_end,
    };
    if box_end < body_start || box_end > container_end {
        return None;
    }
    *cursor = box_end;
    Some(BoxSpan {
        kind: header.kind,
        body_start,
        box_end,
    })
}

fn read_leaf_body<R: Read + Seek>(reader: &mut R, span: &BoxSpan) -> Option<Vec<u8>> {
    let len = span.body_len();
    if len > MAX_ISO_LEAF_BYTES {
        return None;
    }
    let len_usize = usize::try_from(len).ok()?;
    seek_to(reader, span.body_start)?;
    let mut body = vec![0u8; len_usize];
    reader.read_exact(&mut body).ok()?;
    Some(body)
}

pub(super) fn iso_facts<R: Read + Seek>(reader: &mut R, stream_len: u64) -> Option<IsoFile> {
    let mut major = None;
    let mut has_moov = false;
    let mut info = IsoInfo::default();
    let mut cursor = 0;
    for _ in 0..MAX_ISO_SIBLINGS {
        let Some(span) = next_box(reader, &mut cursor, stream_len) else {
            break;
        };
        if span.kind == Ftyp::KIND && major.is_none() {
            if let Some(body) = read_leaf_body(reader, &span) {
                major = decode_ftyp(&body);
            }
        } else if span.kind == Moov::KIND {
            read_moov(reader, span.body_start, span.box_end, &mut info);
            has_moov = true;
        }
        if major.is_some() && has_moov {
            break;
        }
    }
    Some(IsoFile {
        brand: major?,
        info,
    })
}

fn decode_ftyp(body: &[u8]) -> Option<[u8; 4]> {
    let mut slice = body;
    if let Ok(ftyp) = Ftyp::decode_body(&mut slice) {
        return Some(ftyp.major_brand.into());
    }
    body.get(..4)?.try_into().ok()
}

fn read_moov<R: Read + Seek>(reader: &mut R, start: u64, end: u64, info: &mut IsoInfo) {
    let mut cursor = start;
    for _ in 0..MAX_ISO_SIBLINGS {
        let Some(span) = next_box(reader, &mut cursor, end) else {
            break;
        };
        if span.kind == Mvhd::KIND {
            if let Some(body) = read_leaf_body(reader, &span)
                && let Some(&version) = body.first()
            {
                let mut slice = body.as_slice();
                if let Ok(mvhd) = Mvhd::decode_body(&mut slice) {
                    info.movie_timescale = Some(mvhd.timescale);
                    info.movie_duration = clean_iso_duration(version, mvhd.duration);
                }
            }
        } else if span.kind == Trak::KIND && info.tracks.len() < MAX_ISO_TRACKS {
            info.tracks
                .push(read_trak(reader, span.body_start, span.box_end));
        }
    }
}

fn read_trak<R: Read + Seek>(reader: &mut R, start: u64, end: u64) -> IsoTrack {
    let mut track = IsoTrack {
        handler: None,
        timescale: None,
        duration: None,
        codec: None,
        dimensions: None,
        channels: None,
        bit_depth: None,
        sample_rate: None,
    };
    let mut cursor = start;
    for _ in 0..MAX_ISO_SIBLINGS {
        let Some(span) = next_box(reader, &mut cursor, end) else {
            break;
        };
        if span.kind == Tkhd::KIND {
            if let Some(body) = read_leaf_body(reader, &span) {
                let mut slice = body.as_slice();
                if let Ok(tkhd) = Tkhd::decode_body(&mut slice)
                    && !tkhd.size_is_aspect_ratio
                {
                    track.dimensions = PixelSize::new(
                        u32::from(tkhd.width.integer()),
                        u32::from(tkhd.height.integer()),
                    );
                }
            }
        } else if span.kind == Mdia::KIND {
            read_mdia(reader, span.body_start, span.box_end, &mut track);
        }
    }
    track
}

fn read_mdia<R: Read + Seek>(reader: &mut R, start: u64, end: u64, track: &mut IsoTrack) {
    let mut cursor = start;
    for _ in 0..MAX_ISO_SIBLINGS {
        let Some(span) = next_box(reader, &mut cursor, end) else {
            break;
        };
        if span.kind == Mdhd::KIND {
            if let Some(body) = read_leaf_body(reader, &span)
                && let Some(&version) = body.first()
            {
                let mut slice = body.as_slice();
                if let Ok(mdhd) = Mdhd::decode_body(&mut slice) {
                    track.timescale = Some(mdhd.timescale);
                    track.duration = clean_iso_duration(version, mdhd.duration);
                }
            }
        } else if span.kind == Hdlr::KIND {
            if let Some(body) = read_leaf_body(reader, &span) {
                let mut slice = body.as_slice();
                if let Ok(hdlr) = Hdlr::decode_body(&mut slice) {
                    track.handler = Some(hdlr.handler.into());
                }
            }
        } else if span.kind == Minf::KIND {
            read_minf(reader, span.body_start, span.box_end, track);
        }
    }
}

fn read_minf<R: Read + Seek>(reader: &mut R, start: u64, end: u64, track: &mut IsoTrack) {
    let mut cursor = start;
    for _ in 0..MAX_ISO_SIBLINGS {
        let Some(span) = next_box(reader, &mut cursor, end) else {
            break;
        };
        if span.kind == Stbl::KIND {
            read_stbl(reader, span.body_start, span.box_end, track);
        }
    }
}

fn read_stbl<R: Read + Seek>(reader: &mut R, start: u64, end: u64, track: &mut IsoTrack) {
    let mut cursor = start;
    for _ in 0..MAX_ISO_SIBLINGS {
        let Some(span) = next_box(reader, &mut cursor, end) else {
            break;
        };
        if span.kind == Stsd::KIND
            && let Some(body) = read_leaf_body(reader, &span)
        {
            read_stsd(&body, track);
        }
    }
}

/// Only the first sample entry is inspected; a file with several entries still
/// reports its main track codec.
fn read_stsd(payload: &[u8], track: &mut IsoTrack) {
    if u32_be(payload, 4).unwrap_or(0) == 0 {
        return;
    }
    let Some(mut rest) = payload.get(8..) else {
        return;
    };
    let Ok(Some(header)) = IsoHeader::decode_maybe(&mut rest) else {
        return;
    };
    let entry_len = header.size.unwrap_or(rest.len()).min(rest.len());
    let mut entry = &rest[..entry_len];
    let kind: [u8; 4] = header.kind.into();
    track.codec = Some(kind);
    match &kind {
        b"avc1" | b"avc3" | b"hvc1" | b"hev1" | b"av01" | b"vp09" | b"mp4v" | b"apch" | b"apcn"
        | b"apcs" | b"apco" | b"ap4h" => {
            if let Ok(visual) = IsoVisualEntry::decode(&mut entry) {
                track.dimensions =
                    PixelSize::new(u32::from(visual.width), u32::from(visual.height))
                        .or(track.dimensions);
            }
        }
        b"mp4a" | b"alac" | b"Opus" | b"fLaC" => {
            if let Ok(audio) = IsoAudioEntry::decode(&mut entry) {
                track.channels = Some(audio.channel_count);
                track.bit_depth = Some(audio.sample_size);
                track.sample_rate = Some(u32::from(audio.sample_rate.integer()));
            }
        }
        _ => {}
    }
}

/// ISO/IEC 14496-12 reserves all-ones (`u32::MAX` in v0, `u64::MAX` in v1) for
/// indeterminate movie and media durations.
fn clean_iso_duration(version: u8, duration: u64) -> Option<u64> {
    let indeterminate = (version == 0 && duration == u64::from(u32::MAX)) || duration == u64::MAX;
    (!indeterminate && duration > 0).then_some(duration)
}

pub(super) fn iso_is_audio(brand: [u8; 4], info: &IsoInfo) -> bool {
    let has_video = info
        .tracks
        .iter()
        .any(|track| track.handler == Some(*b"vide") || track.dimensions.is_some());
    if has_video {
        return false;
    }
    let has_audio = info
        .tracks
        .iter()
        .any(|track| track.handler == Some(*b"soun") || track.channels.is_some());
    has_audio || brand == *b"M4A " || brand == *b"M4B "
}

fn iso_kind(brand: [u8; 4]) -> VideoKind {
    match &brand {
        b"qt  " => VideoKind::QuickTime,
        b"3gp4" | b"3gp5" | b"3gp6" | b"3g2a" => VideoKind::ThreeGpp,
        _ => VideoKind::Mp4,
    }
}

pub(super) fn audio_from_iso(info: &IsoInfo, size: Option<u64>) -> AudioFacts {
    let track = info
        .tracks
        .iter()
        .find(|track| track.handler == Some(*b"soun"))
        .or_else(|| info.tracks.first());
    let duration = track
        .and_then(|track| duration_of(track.timescale, track.duration))
        .or_else(|| duration_of(info.movie_timescale, info.movie_duration));
    AudioFacts {
        format: AudioKind::M4a,
        tags: Default::default(),
        duration,
        sample_rate: track
            .and_then(|track| track.sample_rate)
            .filter(|rate| *rate > 0),
        channels: track.and_then(|track| track.channels),
        bit_depth: track.and_then(|track| track.bit_depth),
        bitrate: average_bitrate(size, duration),
    }
}

pub(super) fn container_video_facts(bytes: &[u8]) -> Option<VideoFacts> {
    if bytes.get(..4)? == b"RIFF" && bytes.get(8..12)? == b"AVI " {
        return Some(VideoFacts {
            format: VideoKind::Avi,
            duration: None,
            dimensions: None,
            codec: None,
        });
    }
    if bytes.get(..4)? == b"\x1aE\xdf\xa3" {
        let webm = bytes
            .get(..4096.min(bytes.len()))
            .is_some_and(|head| head.windows(4).any(|window| window == b"webm"));
        return Some(VideoFacts {
            format: if webm {
                VideoKind::WebM
            } else {
                VideoKind::Matroska
            },
            duration: None,
            dimensions: None,
            codec: None,
        });
    }
    None
}

pub(super) fn video_from_iso(iso: &IsoFile) -> VideoFacts {
    let info = &iso.info;
    let track = info
        .tracks
        .iter()
        .find(|track| track.handler == Some(*b"vide") || track.dimensions.is_some())
        .or_else(|| info.tracks.first());
    let duration = track
        .and_then(|track| duration_of(track.timescale, track.duration))
        .or_else(|| duration_of(info.movie_timescale, info.movie_duration));
    let dimensions = track.and_then(|track| track.dimensions);
    let codec = track.and_then(|track| track.codec).map(codec_label);
    VideoFacts {
        format: iso_kind(iso.brand),
        duration,
        dimensions,
        codec,
    }
}

fn codec_label(fourcc: [u8; 4]) -> String {
    let label = match &fourcc {
        b"avc1" | b"avc3" => "H.264",
        b"hvc1" | b"hev1" => "H.265",
        b"av01" => "AV1",
        b"vp09" => "VP9",
        b"mp4v" => "MPEG-4 Visual",
        b"apch" | b"apcn" | b"apcs" | b"apco" | b"ap4h" => "ProRes",
        b"mp4a" => "AAC",
        b"alac" => "ALAC",
        b"Opus" => "Opus",
        b"fLaC" => "FLAC",
        _ => return String::from_utf8_lossy(&fourcc).into_owned(),
    };
    label.to_owned()
}
