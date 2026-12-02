//! Prefix-bounded audio header probes (WAV, FLAC, Ogg Vorbis/Opus, and MP3).

use std::time::Duration;

use super::{AudioFacts, AudioKind, average_bitrate, duration_of, u32_be};

pub(super) fn prefix_audio_facts(bytes: &[u8], size: Option<u64>) -> Option<AudioFacts> {
    if let Some(facts) = wav_facts(bytes) {
        return Some(facts);
    }
    if let Some(facts) = flac_facts(bytes, size) {
        return Some(facts);
    }
    ogg_facts(bytes)
}

fn wav_facts(bytes: &[u8]) -> Option<AudioFacts> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut facts = AudioFacts {
        format: AudioKind::Wav,
        tags: Default::default(),
        duration: None,
        sample_rate: None,
        channels: None,
        bit_depth: None,
        bitrate: None,
    };
    let mut byte_rate = None;
    let mut data_size = None;
    let mut offset = 12;
    while let Some(header) = bytes.get(offset..offset + 8) {
        let id = &header[..4];
        let length = u32_le(header, 4)? as usize;
        let body = offset + 8;
        if id == b"fmt " {
            if let Some(chunk) = bytes.get(body..body.saturating_add(length).min(bytes.len())) {
                facts.channels = u16_le(chunk, 2);
                facts.sample_rate = u32_le(chunk, 4);
                byte_rate = u32_le(chunk, 8);
                facts.bit_depth = u16_le(chunk, 14);
                facts.bitrate = byte_rate.map(|rate| u64::from(rate) * 8);
            }
        } else if id == b"data" {
            data_size = Some(length as u64);
        }
        offset = body.checked_add(length + (length & 1))?;
        if data_size.is_some() && facts.sample_rate.is_some() {
            break;
        }
    }
    facts.duration = duration_of(byte_rate, data_size);
    Some(facts)
}

fn flac_facts(bytes: &[u8], size: Option<u64>) -> Option<AudioFacts> {
    if bytes.get(..4)? != b"fLaC" {
        return None;
    }
    let block = bytes.get(4..8)?;
    let block_type = block[0] & 0x7f;
    let length = ((block[1] as usize) << 16) | ((block[2] as usize) << 8) | block[3] as usize;
    if block_type != 0 || length < 34 {
        return Some(AudioFacts {
            format: AudioKind::Flac,
            tags: Default::default(),
            duration: None,
            sample_rate: None,
            channels: None,
            bit_depth: None,
            bitrate: None,
        });
    }
    let streaminfo = bytes.get(8..8 + 34)?;
    let packed = u64_be(streaminfo, 10)?;
    let sample_rate = ((packed >> 44) & 0x000f_ffff) as u32;
    let channels = (((packed >> 41) & 0x7) + 1) as u16;
    let bit_depth = (((packed >> 36) & 0x1f) + 1) as u16;
    let total_samples = packed & 0x0000_000f_ffff_ffff;
    let duration = duration_of(Some(sample_rate), Some(total_samples));
    Some(AudioFacts {
        format: AudioKind::Flac,
        tags: Default::default(),
        duration,
        sample_rate: (sample_rate > 0).then_some(sample_rate),
        channels: Some(channels),
        bit_depth: Some(bit_depth),
        bitrate: average_bitrate(size, duration),
    })
}

fn ogg_facts(bytes: &[u8]) -> Option<AudioFacts> {
    let packet = ogg_first_packet(bytes)?;
    if packet.starts_with(b"OpusHead") {
        return Some(AudioFacts {
            format: AudioKind::Opus,
            tags: Default::default(),
            duration: None,
            sample_rate: Some(48_000),
            channels: packet.get(9).map(|&channels| u16::from(channels)),
            bit_depth: None,
            bitrate: None,
        });
    }
    let vorbis = packet.get(..7)? == b"\x01vorbis";
    if !vorbis {
        return None;
    }
    let sample_rate = u32_le(packet, 12);
    let nominal = i32_le(packet, 20).filter(|rate| *rate > 0);
    Some(AudioFacts {
        format: AudioKind::OggVorbis,
        tags: Default::default(),
        duration: None,
        sample_rate: sample_rate.filter(|rate| *rate > 0),
        channels: packet.get(11).map(|&channels| u16::from(channels)),
        bit_depth: None,
        bitrate: nominal.map(|rate| rate as u64),
    })
}

fn ogg_first_packet(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.get(..4)? != b"OggS" {
        return None;
    }
    let segments = usize::from(*bytes.get(26)?);
    let table_end = 27 + segments;
    let table = bytes.get(27..table_end)?;
    let body_len: usize = table.iter().map(|&segment| usize::from(segment)).sum();
    let end = table_end.checked_add(body_len)?;
    bytes.get(table_end..end.min(bytes.len()))
}

pub(super) fn mp3_facts(bytes: &[u8], size: Option<u64>) -> Option<AudioFacts> {
    let start = if bytes.starts_with(b"ID3") {
        10 + syncsafe(bytes.get(6..10)?)
    } else {
        0
    };
    let search = bytes.get(start..start.saturating_add(64 * 1024).min(bytes.len()))?;
    let offset = search
        .windows(2)
        .position(|pair| pair[0] == 0xff && pair[1] & 0xe0 == 0xe0)?;
    let frame = parse_mp3_frame(bytes.get(start + offset..)?)?;
    let duration = mp3_duration(bytes, start + offset, &frame);
    let bitrate = average_bitrate(size, duration).or(frame.bitrate);
    Some(AudioFacts {
        format: AudioKind::Mp3,
        tags: Default::default(),
        duration,
        sample_rate: Some(frame.sample_rate),
        channels: Some(frame.channels),
        bit_depth: None,
        bitrate,
    })
}

struct Mp3Frame {
    bitrate: Option<u64>,
    sample_rate: u32,
    channels: u16,
    samples_per_frame: u32,
    side_info: usize,
}

fn parse_mp3_frame(bytes: &[u8]) -> Option<Mp3Frame> {
    let header = bytes.get(..4)?;
    let version = (header[1] >> 3) & 0x3;
    let layer = (header[1] >> 1) & 0x3;
    if version == 1 || layer == 0 {
        return None;
    }
    let bitrate_index = usize::from(header[2] >> 4);
    let sample_rate_index = usize::from((header[2] >> 2) & 0x3);
    if bitrate_index == 0 || bitrate_index == 15 || sample_rate_index == 3 {
        return None;
    }
    let bitrate = mp3_bitrate(version, layer, bitrate_index)?;
    let sample_rate = mp3_sample_rate(version, sample_rate_index)?;
    let channels = if header[3] >> 6 == 3 { 1 } else { 2 };
    let side_info = if layer == 1 {
        let mono = channels == 1;
        match (version, mono) {
            (3, true) => 17,
            (3, false) => 32,
            (_, true) => 9,
            (_, false) => 17,
        }
    } else {
        0
    };
    Some(Mp3Frame {
        bitrate: Some(u64::from(bitrate.kbps) * 1000),
        sample_rate,
        channels,
        samples_per_frame: bitrate.samples_per_frame,
        side_info,
    })
}

fn mp3_bitrate(version: u8, layer: u8, index: usize) -> Option<Mp3Bitrate> {
    const MPEG1_LAYER1: [u32; 15] = [
        0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
    ];
    const MPEG1_LAYER2: [u32; 15] = [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
    ];
    const MPEG1_LAYER3: [u32; 15] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const MPEG2_LAYER1: [u32; 15] = [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
    ];
    const MPEG2_LAYER23: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let samples_per_frame = match layer {
        3 => 384,
        2 => 1152,
        _ if version == 3 => 1152,
        _ => 576,
    };
    let bitrate = match (version, layer) {
        (3, 3) => MPEG1_LAYER1[index],
        (3, 2) => MPEG1_LAYER2[index],
        (3, 1) => MPEG1_LAYER3[index],
        (_, 3) => MPEG2_LAYER1[index],
        _ => MPEG2_LAYER23[index],
    };
    Some(Mp3Bitrate {
        kbps: bitrate,
        samples_per_frame,
    })
}

fn mp3_sample_rate(version: u8, index: usize) -> Option<u32> {
    const MPEG1: [u32; 3] = [44_100, 48_000, 32_000];
    const MPEG2: [u32; 3] = [22_050, 24_000, 16_000];
    const MPEG25: [u32; 3] = [11_025, 12_000, 8_000];
    let table = match version {
        3 => MPEG1,
        2 => MPEG2,
        0 => MPEG25,
        _ => return None,
    };
    table.get(index).copied()
}

/// A Xing/Info header carries a frame count, which gives an exact duration.
fn mp3_duration(bytes: &[u8], frame_start: usize, frame: &Mp3Frame) -> Option<Duration> {
    let tag = frame_start + 4 + frame.side_info;
    let kind = bytes.get(tag..tag + 4)?;
    if kind != b"Xing" && kind != b"Info" {
        return None;
    }
    let flags = u32_be(bytes, tag + 4)?;
    if flags & 0x1 == 0 {
        return None;
    }
    let frames = u32_be(bytes, tag + 8)?;
    let total_samples = u64::from(frames) * u64::from(frame.samples_per_frame);
    duration_of(Some(frame.sample_rate), Some(total_samples))
}

struct Mp3Bitrate {
    kbps: u32,
    samples_per_frame: u32,
}

fn syncsafe(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take(4)
        .fold(0usize, |value, &byte| value << 7 | usize::from(byte & 0x7f))
}

fn u16_le(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn i32_le(bytes: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_be(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}
