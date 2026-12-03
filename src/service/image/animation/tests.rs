use std::{num::NonZeroU32, sync::Arc, time::Duration};

use image::{
    Delay, Frame, ImageEncoder as _, Rgba, RgbaImage,
    codecs::{
        gif::{GifEncoder, Repeat},
        png::PngEncoder,
        webp::WebPEncoder,
    },
};
use tokio_util::sync::CancellationToken;

use super::{
    Animation, AnimationFrame, AnimationLimits, AnimationRepeat, AnimationStep,
    decode_animation_bytes, normalize_frame_delay,
};
use crate::service::image::{
    Error,
    decode::{DecodeLimits, decode_origin},
    metadata::inspect_bytes,
    source::{Format, MemoryOrigin, Origin},
};

fn solid_rgba(w: u32, h: u32, color: [u8; 4]) -> RgbaImage {
    RgbaImage::from_pixel(w, h, Rgba(color))
}

fn build_animated_gif(frames: &[([u8; 4], u32)], repeat: Repeat) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut bytes);
        encoder.set_repeat(repeat).expect("gif repeat");
        for &(color, delay_ms) in frames {
            let rgba = solid_rgba(4, 4, color);
            let frame = Frame::from_parts(rgba, 0, 0, Delay::from_numer_denom_ms(delay_ms, 1));
            encoder.encode_frame(frame).expect("encode gif frame");
        }
    }
    bytes
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn png_chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    let crc = crc32_ieee(&out[4..]);
    out.extend_from_slice(&crc.to_be_bytes());
    out
}

fn encode_static_png(rgba: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            image::ExtendedColorType::Rgba8,
        )
        .expect("encode static png");
    out
}

fn extract_png_chunk(png: &[u8], target: &[u8; 4]) -> Vec<u8> {
    let mut pos = 8usize;
    let mut collected = Vec::new();
    while pos + 12 <= png.len() {
        let len = u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
        let kind = &png[pos + 4..pos + 8];
        let payload = &png[pos + 8..pos + 8 + len];
        if kind == target {
            collected.extend_from_slice(payload);
        }
        pos += 12 + len;
    }
    collected
}

fn build_apng(frames: &[([u8; 4], u16, u16)], num_plays: u32) -> Vec<u8> {
    assert!(!frames.is_empty());
    let encoded_frames: Vec<Vec<u8>> = frames
        .iter()
        .map(|&(color, _, _)| encode_static_png(&solid_rgba(4, 4, color)))
        .collect();
    let ihdr = extract_png_chunk(&encoded_frames[0], b"IHDR");

    let mut out = Vec::new();
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));

    let mut actl = Vec::with_capacity(8);
    actl.extend_from_slice(&(frames.len() as u32).to_be_bytes());
    actl.extend_from_slice(&num_plays.to_be_bytes());
    out.extend_from_slice(&png_chunk(b"acTL", &actl));

    let mut seq = 0u32;
    for (idx, (&(_, delay_num, delay_den), png)) in frames.iter().zip(&encoded_frames).enumerate() {
        let idat = extract_png_chunk(png, b"IDAT");
        let mut fctl = Vec::with_capacity(26);
        fctl.extend_from_slice(&seq.to_be_bytes());
        seq += 1;
        fctl.extend_from_slice(&4u32.to_be_bytes()); // width
        fctl.extend_from_slice(&4u32.to_be_bytes()); // height
        fctl.extend_from_slice(&0u32.to_be_bytes()); // x_offset
        fctl.extend_from_slice(&0u32.to_be_bytes()); // y_offset
        fctl.extend_from_slice(&delay_num.to_be_bytes());
        fctl.extend_from_slice(&delay_den.to_be_bytes());
        fctl.push(0); // dispose_op: APNG_DISPOSE_OP_NONE
        fctl.push(0); // blend_op: APNG_BLEND_OP_SOURCE
        out.extend_from_slice(&png_chunk(b"fcTL", &fctl));

        if idx == 0 {
            out.extend_from_slice(&png_chunk(b"IDAT", &idat));
        } else {
            let mut fdat = Vec::with_capacity(4 + idat.len());
            fdat.extend_from_slice(&seq.to_be_bytes());
            seq += 1;
            fdat.extend_from_slice(&idat);
            out.extend_from_slice(&png_chunk(b"fdAT", &fdat));
        }
    }

    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

fn riff_chunk(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len() + (payload.len() & 1));
    out.extend_from_slice(fourcc);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        out.push(0);
    }
    out
}

fn encode_static_webp(rgba: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    WebPEncoder::new_lossless(&mut out)
        .encode(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            image::ExtendedColorType::Rgba8,
        )
        .expect("encode static webp");
    out
}

fn build_animated_webp(frames: &[([u8; 4], u32)], loop_count: u16) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"WEBP");

    // VP8X: flags = alpha (0x10) | animation (0x02), canvas 4x4 (stored as size - 1).
    let mut vp8x = [0u8; 10];
    vp8x[0] = 0x10 | 0x02;
    vp8x[4..7].copy_from_slice(&3u32.to_le_bytes()[..3]);
    vp8x[7..10].copy_from_slice(&3u32.to_le_bytes()[..3]);
    body.extend_from_slice(&riff_chunk(b"VP8X", &vp8x));

    // ANIM: 4-byte BGRA background + 2-byte loop count.
    let mut anim = [0u8; 6];
    anim[4..6].copy_from_slice(&loop_count.to_le_bytes());
    body.extend_from_slice(&riff_chunk(b"ANIM", &anim));

    for &(color, duration_ms) in frames {
        let single = encode_static_webp(&solid_rgba(4, 4, color));
        // Static lossless WebP starts with RIFF(4) + size(4) + WEBP(4) + VP8L chunk.
        let vp8l_chunk = &single[12..];
        let mut anmf = Vec::with_capacity(16 + vp8l_chunk.len());
        anmf.extend_from_slice(&[0, 0, 0]); // x/2 = 0
        anmf.extend_from_slice(&[0, 0, 0]); // y/2 = 0
        anmf.extend_from_slice(&3u32.to_le_bytes()[..3]); // width - 1
        anmf.extend_from_slice(&3u32.to_le_bytes()[..3]); // height - 1
        anmf.extend_from_slice(&duration_ms.to_le_bytes()[..3]);
        anmf.push(0x02); // do not blend (replace), do not dispose
        anmf.extend_from_slice(vp8l_chunk);
        body.extend_from_slice(&riff_chunk(b"ANMF", &anmf));
    }

    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

#[test]
fn delay_normalization_matches_viewer_semantics() {
    assert_eq!(
        normalize_frame_delay(Delay::from_numer_denom_ms(0, 1), Format::Gif),
        Duration::from_millis(100)
    );
    assert_eq!(
        normalize_frame_delay(Delay::from_numer_denom_ms(10, 1), Format::Gif),
        Duration::from_millis(100)
    );
    assert_eq!(
        normalize_frame_delay(Delay::from_numer_denom_ms(20, 1), Format::Gif),
        Duration::from_millis(20)
    );
    assert_eq!(
        normalize_frame_delay(Delay::from_numer_denom_ms(0, 1), Format::WebP),
        Duration::from_millis(100)
    );
    assert_eq!(
        normalize_frame_delay(Delay::from_numer_denom_ms(4, 1), Format::WebP),
        Duration::from_millis(10)
    );
    assert_eq!(
        normalize_frame_delay(Delay::from_numer_denom_ms(5, 1), Format::Png),
        Duration::from_millis(10)
    );
    assert_eq!(
        normalize_frame_delay(Delay::from_numer_denom_ms(120_000, 1), Format::Png),
        Duration::from_secs(60)
    );
}

#[test]
fn decodes_animated_gif_with_colors_delays_and_repeat_policy() {
    let gif = build_animated_gif(
        &[
            ([255, 0, 0, 255], 0),
            ([0, 255, 0, 255], 10),
            ([0, 0, 255, 255], 50),
        ],
        Repeat::Infinite,
    );
    let cancel = CancellationToken::new();
    let origin = Origin::Memory {
        kind: MemoryOrigin::Stdin,
        bytes: Arc::from(gif.as_slice()),
        format_hint: None,
    };
    let decoded = decode_origin(&origin, DecodeLimits::default(), &cancel).expect("decode gif");
    assert_eq!(decoded.format, Format::Gif);
    assert!(decoded.may_be_animated());
    assert_eq!(decoded.metadata.technical.frame_count, Some(3));
    assert_eq!(*decoded.rgba.get_pixel(0, 0), Rgba([255, 0, 0, 255]));

    let anim = decode_animation_bytes(
        &gif,
        Format::Gif,
        &decoded.metadata,
        AnimationLimits::default(),
        &cancel,
    )
    .expect("decode gif animation")
    .expect("multi-frame gif");

    assert_eq!(anim.frame_count(), 3);
    assert_eq!(anim.repeat, AnimationRepeat::Infinite);
    assert!(!anim.truncated);
    assert_eq!(anim.frames[0].delay, Duration::from_millis(100));
    assert_eq!(anim.frames[1].delay, Duration::from_millis(100));
    assert_eq!(anim.frames[2].delay, Duration::from_millis(50));
    assert_eq!(anim.total_duration, Duration::from_millis(250));
    assert_eq!(*anim.frames[0].rgba.get_pixel(1, 1), Rgba([255, 0, 0, 255]));
    assert_eq!(*anim.frames[1].rgba.get_pixel(1, 1), Rgba([0, 255, 0, 255]));
    assert_eq!(*anim.frames[2].rgba.get_pixel(1, 1), Rgba([0, 0, 255, 255]));
}

#[test]
fn finite_repeat_stops_after_budget_completes() {
    let gif = build_animated_gif(
        &[([255, 0, 0, 255], 40), ([0, 0, 255, 255], 40)],
        Repeat::Finite(2),
    );
    let cancel = CancellationToken::new();
    let meta = inspect_bytes(&gif, Format::Gif, Some(gif.len() as u64)).expect("inspect gif");
    let anim = decode_animation_bytes(
        &gif,
        Format::Gif,
        &meta,
        AnimationLimits::default(),
        &cancel,
    )
    .expect("decode finite gif")
    .expect("two frames");

    assert_eq!(
        anim.repeat,
        AnimationRepeat::Finite(NonZeroU32::new(2).expect("nonzero"))
    );
    assert_eq!(
        anim.next_step(0, 0),
        Some(AnimationStep {
            frame_index: 1,
            completed_loops: 0,
        })
    );
    assert_eq!(
        anim.next_step(1, 0),
        Some(AnimationStep {
            frame_index: 0,
            completed_loops: 1,
        })
    );
    assert_eq!(
        anim.next_step(0, 1),
        Some(AnimationStep {
            frame_index: 1,
            completed_loops: 1,
        })
    );
    assert_eq!(anim.next_step(1, 1), None);

    let single_loop = Animation {
        frames: vec![AnimationFrame {
            rgba: Arc::new(solid_rgba(2, 2, [0, 0, 0, 255])),
            delay: Duration::from_millis(50),
        }],
        repeat: AnimationRepeat::Finite(NonZeroU32::new(1).expect("nonzero")),
        total_duration: Duration::from_millis(50),
        truncated: false,
    };
    assert_eq!(single_loop.next_step(0, 0), None);
}

#[test]
fn decodes_apng_and_ignores_static_png() {
    let apng = build_apng(
        &[
            ([220, 30, 30, 255], 0, 1000),
            ([30, 220, 30, 255], 5, 1000),
            ([30, 30, 220, 255], 80, 1000),
        ],
        0,
    );
    let cancel = CancellationToken::new();
    let meta = inspect_bytes(&apng, Format::Png, Some(apng.len() as u64)).expect("inspect apng");
    assert_eq!(meta.technical.frame_count, Some(3));

    let anim = decode_animation_bytes(
        &apng,
        Format::Png,
        &meta,
        AnimationLimits::default(),
        &cancel,
    )
    .expect("decode apng")
    .expect("multi-frame apng");

    assert_eq!(anim.frame_count(), 3);
    assert_eq!(anim.repeat, AnimationRepeat::Infinite);
    assert_eq!(anim.frames[0].delay, Duration::from_millis(100));
    assert_eq!(anim.frames[1].delay, Duration::from_millis(10));
    assert_eq!(anim.frames[2].delay, Duration::from_millis(80));
    assert_eq!(
        *anim.frames[0].rgba.get_pixel(2, 2),
        Rgba([220, 30, 30, 255])
    );
    assert_eq!(
        *anim.frames[1].rgba.get_pixel(2, 2),
        Rgba([30, 220, 30, 255])
    );
    assert_eq!(
        *anim.frames[2].rgba.get_pixel(2, 2),
        Rgba([30, 30, 220, 255])
    );

    let static_png = encode_static_png(&solid_rgba(4, 4, [10, 20, 30, 255]));
    let static_meta = inspect_bytes(&static_png, Format::Png, None).expect("inspect static png");
    assert!(
        decode_animation_bytes(
            &static_png,
            Format::Png,
            &static_meta,
            AnimationLimits::default(),
            &cancel
        )
        .expect("static png decode")
        .is_none()
    );
}

#[test]
fn decodes_animated_webp_and_ignores_static_webp() {
    let webp = build_animated_webp(&[([240, 40, 20, 255], 0), ([20, 60, 240, 255], 60)], 0);
    let cancel = CancellationToken::new();
    let meta =
        inspect_bytes(&webp, Format::WebP, Some(webp.len() as u64)).expect("inspect anim webp");
    assert_eq!(meta.technical.frame_count, Some(2));

    let anim = decode_animation_bytes(
        &webp,
        Format::WebP,
        &meta,
        AnimationLimits::default(),
        &cancel,
    )
    .expect("decode animated webp")
    .expect("multi-frame webp");

    assert_eq!(anim.frame_count(), 2);
    assert_eq!(anim.repeat, AnimationRepeat::Infinite);
    assert_eq!(anim.frames[0].delay, Duration::from_millis(100));
    assert_eq!(anim.frames[1].delay, Duration::from_millis(60));
    assert_eq!(
        *anim.frames[0].rgba.get_pixel(0, 0),
        Rgba([240, 40, 20, 255])
    );
    assert_eq!(
        *anim.frames[1].rgba.get_pixel(0, 0),
        Rgba([20, 60, 240, 255])
    );

    let static_webp = encode_static_webp(&solid_rgba(4, 4, [10, 20, 30, 255]));
    let static_meta = inspect_bytes(&static_webp, Format::WebP, None).expect("inspect static webp");
    assert!(
        decode_animation_bytes(
            &static_webp,
            Format::WebP,
            &static_meta,
            AnimationLimits::default(),
            &cancel
        )
        .expect("static webp decode")
        .is_none()
    );
}

#[test]
fn animation_limits_truncate_gracefully_and_respect_cancellation() {
    let gif = build_animated_gif(
        &[
            ([255, 0, 0, 255], 40),
            ([0, 255, 0, 255], 40),
            ([0, 0, 255, 255], 40),
        ],
        Repeat::Infinite,
    );
    let cancel = CancellationToken::new();
    let meta = inspect_bytes(&gif, Format::Gif, None).expect("inspect gif");

    // Frame count cap truncates cleanly at 2 frames.
    let capped_frames = decode_animation_bytes(
        &gif,
        Format::Gif,
        &meta,
        AnimationLimits {
            max_frames: 2,
            ..AnimationLimits::default()
        },
        &cancel,
    )
    .expect("frame capped")
    .expect("2 frames kept");
    assert_eq!(capped_frames.frame_count(), 2);
    assert!(capped_frames.truncated);

    // Byte budget of 128 fits 2 frames of 4x4 RGBA8 (64 bytes each), truncating frame 3.
    let capped_bytes = decode_animation_bytes(
        &gif,
        Format::Gif,
        &meta,
        AnimationLimits {
            max_total_decoded_bytes: 128,
            ..AnimationLimits::default()
        },
        &cancel,
    )
    .expect("byte capped")
    .expect("2 frames fit in 128 bytes");
    assert_eq!(capped_bytes.frame_count(), 2);
    assert!(capped_bytes.truncated);

    // Budget smaller than 2 frames falls back cleanly to static (`Ok(None)`).
    assert!(
        decode_animation_bytes(
            &gif,
            Format::Gif,
            &meta,
            AnimationLimits {
                max_total_decoded_bytes: 64,
                ..AnimationLimits::default()
            },
            &cancel,
        )
        .expect("under-budget returns None")
        .is_none()
    );

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let err = decode_animation_bytes(
        &gif,
        Format::Gif,
        &meta,
        AnimationLimits::default(),
        &cancelled,
    )
    .expect_err("cancelled");
    assert!(matches!(err, Error::Cancelled));
}
