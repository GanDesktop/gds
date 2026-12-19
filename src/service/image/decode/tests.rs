use std::io::{Cursor, Write as _};

use flate2::{Compression, write::GzEncoder};
use image::{ImageEncoder as _, Rgba, RgbaImage};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::service::image::metadata::MAX_SVG_XML_BYTES;

fn gzip_compress(raw: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(raw).expect("write gzip payload");
    encoder.finish().expect("finish gzip stream")
}

#[test]
fn svgz_valid_decodes_and_gzip_bomb_fails_with_too_large() {
    let svg_xml = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect x="0" y="0" width="200" height="100" fill="#2060c0" fill-opacity="0.5"/></svg>"##;
    let svgz = gzip_compress(svg_xml);

    let origin = Origin::Memory {
        kind: super::super::source::MemoryOrigin::Clipboard,
        bytes: std::sync::Arc::from(svgz),
        format_hint: Some(Format::Svg),
    };
    let cancel = CancellationToken::new();
    let preview = decode_preview(&origin, 50, DecodeLimits::default(), &cancel)
        .expect("decode valid svgz preview");

    assert!(preview.is_preview_downscaled);
    assert_eq!(preview.rgba.dimensions(), (50, 25));
    // Intrinsic SVG metadata dimensions must stay at 200x100 even on downscaled preview.
    assert_eq!(preview.metadata.technical.width, 200);
    assert_eq!(preview.metadata.technical.height, 100);
    // Straight alpha demultiplication must keep RGB close to `#2060c0` `[32, 96, 192]`.
    let px = preview.rgba.get_pixel(25, 12).0;
    assert!((i16::from(px[0]) - 32).abs() <= 2);
    assert!((i16::from(px[1]) - 96).abs() <= 2);
    assert!((i16::from(px[2]) - 192).abs() <= 2);
    assert!(px[3] >= 126 && px[3] <= 129);

    // Gzip bomb exceeding MAX_SVG_XML_BYTES must reject deterministically with Error::TooLarge.
    let mut bomb_encoder = GzEncoder::new(Vec::new(), Compression::best());
    let chunk = [b' '; 64 * 1024];
    for _ in 0..(MAX_SVG_XML_BYTES / chunk.len() + 1) {
        bomb_encoder.write_all(&chunk).expect("write bomb chunk");
    }
    let bomb = bomb_encoder.finish().expect("finish bomb");
    let bomb_origin = Origin::Memory {
        kind: super::super::source::MemoryOrigin::Clipboard,
        bytes: std::sync::Arc::from(bomb),
        format_hint: Some(Format::Svg),
    };
    let err = decode_origin(&bomb_origin, DecodeLimits::default(), &cancel)
        .expect_err("svgz bomb must be rejected");
    assert!(matches!(err, Error::TooLarge { .. }));

    // Concatenated valid two-member .svgz succeeds.
    let mut multi_valid =
        gzip_compress(br##"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12">"##);
    multi_valid.extend_from_slice(&gzip_compress(br##"</svg>"##));
    let multi_origin = Origin::Memory {
        kind: super::super::source::MemoryOrigin::Clipboard,
        bytes: std::sync::Arc::from(multi_valid),
        format_hint: Some(Format::Svg),
    };
    let multi_decoded =
        decode_origin(&multi_origin, DecodeLimits::default(), &cancel).expect("multi-member svgz");
    assert_eq!(multi_decoded.rgba.dimensions(), (12, 12));
}

#[test]
fn decode_preview_swaps_metadata_dimensions_for_rotated_exif_images() {
    let mut src = RgbaImage::from_pixel(16, 8, Rgba([10, 20, 30, 255]));
    src.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
    let mut encoded = Vec::new();
    {
        let encoder = image::codecs::png::PngEncoder::new(&mut encoded);
        encoder
            .write_image(src.as_raw(), 16, 8, image::ExtendedColorType::Rgba8)
            .expect("encode png");
    }
    // Synthesize minimal LE EXIF TIFF with Orientation = 6 (90 deg CW -> coded 16x8 becomes 8x16).
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II*\0");
    tiff.extend_from_slice(&8u32.to_le_bytes());
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x0112u16.to_le_bytes());
    tiff.extend_from_slice(&3u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&[6, 0, 0, 0]);
    tiff.extend_from_slice(&0u32.to_le_bytes());

    let mut with_exif = Vec::new();
    // Copy PNG signature + IHDR, inject eXIf, copy IDAT + IEND.
    with_exif.extend_from_slice(&encoded[..33]);
    with_exif.extend_from_slice(&(tiff.len() as u32).to_be_bytes());
    let crc_start = with_exif.len();
    with_exif.extend_from_slice(b"eXIf");
    with_exif.extend_from_slice(&tiff);
    let crc = crc32fast::hash(&with_exif[crc_start..]);
    with_exif.extend_from_slice(&crc.to_be_bytes());
    with_exif.extend_from_slice(&encoded[33..]);

    let origin = Origin::Memory {
        kind: super::super::source::MemoryOrigin::Stdin,
        bytes: std::sync::Arc::from(with_exif),
        format_hint: Some(Format::Png),
    };
    let preview = decode_preview(
        &origin,
        8,
        DecodeLimits::default(),
        &CancellationToken::new(),
    )
    .expect("decode rotated preview");
    assert!(preview.is_preview_downscaled);
    assert_eq!(preview.rgba.dimensions(), (4, 8));
    assert_eq!(
        (
            preview.metadata.technical.width,
            preview.metadata.technical.height
        ),
        (8, 16)
    );
}

#[test]
fn decode_origin_enforces_icc_cms_limits_cancellation_and_local_fd_safety() {
    let mut src = RgbaImage::from_pixel(4, 4, Rgba([200, 100, 50, 255]));
    src.put_pixel(0, 0, Rgba([255, 255, 255, 255]));
    let mut encoded = Vec::new();
    let icc = moxcms::ColorProfile::new_srgb()
        .encode()
        .expect("encode srgb icc");
    {
        let mut encoder = image::codecs::png::PngEncoder::new(&mut encoded);
        encoder.set_icc_profile(icc).expect("set icc");
        encoder
            .write_image(src.as_raw(), 4, 4, image::ExtendedColorType::Rgba8)
            .expect("encode png");
    }

    let origin = Origin::Memory {
        kind: super::super::source::MemoryOrigin::Clipboard,
        bytes: std::sync::Arc::from(encoded.clone()),
        format_hint: None,
    };
    let cancel = CancellationToken::new();
    let decoded = decode_origin(&origin, DecodeLimits::default(), &cancel).expect("decode icc");
    assert!(decoded.metadata.technical.has_icc_profile);
    assert_eq!(decoded.rgba.dimensions(), (4, 4));

    // Edge limit produces DimensionsTooLarge.
    let small_edge = DecodeLimits {
        max_edge_px: 2,
        ..Default::default()
    };
    let dim_err = decode_origin(&origin, small_edge, &cancel).expect_err("edge limit should fail");
    assert!(matches!(dim_err, Error::DimensionsTooLarge { .. }));

    // Cancelled token returns Error::Cancelled.
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        decode_origin(&origin, DecodeLimits::default(), &cancelled),
        Err(Error::Cancelled)
    ));

    // Local file symlink & FIFO protection + FD FileStamp capture.
    let dir = tempfile::tempdir().expect("tempdir");
    let real_path = dir.path().join("real.png");
    std::fs::write(&real_path, &encoded).expect("write real png");
    let decoded_local = decode_origin(
        &Origin::local(real_path.clone()),
        DecodeLimits::default(),
        &cancel,
    )
    .expect("decode local png");
    assert!(matches!(
        decoded_local.origin,
        Origin::LocalFile { stamp: Some(_), .. }
    ));

    #[cfg(unix)]
    {
        let link = dir.path().join("sym.png");
        std::os::unix::fs::symlink(&real_path, &link).expect("symlink");
        let sym_decoded = decode_origin(&Origin::local(link), DecodeLimits::default(), &cancel)
            .expect("symlinked regular image must open cleanly");
        assert!(matches!(
            sym_decoded.origin,
            Origin::LocalFile { stamp: None, .. }
        ));
        assert_eq!(sym_decoded.rgba.dimensions(), (4, 4));

        let fifo = dir.path().join("fifo.png");
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::from_bits_truncate(0o600))
            .expect("mkfifo");
        let fifo_err = decode_origin(
            &Origin::local(fifo.clone()),
            DecodeLimits::default(),
            &cancel,
        )
        .unwrap_err();
        assert!(matches!(fifo_err, Error::Io { .. }));

        let fifo_sym = dir.path().join("sym_fifo.png");
        std::os::unix::fs::symlink(&fifo, &fifo_sym).expect("symlink to fifo");
        let fifo_sym_err =
            decode_origin(&Origin::local(fifo_sym), DecodeLimits::default(), &cancel).unwrap_err();
        assert!(matches!(fifo_sym_err, Error::Io { .. }));
    }

    // Sanity check decoded buffer matches original dimensions via cursor decode too.
    let dec = image::ImageReader::new(Cursor::new(&decoded.source_bytes))
        .with_guessed_format()
        .expect("format")
        .decode()
        .expect("decode");
    assert_eq!(dec.width(), 4);
}

#[test]
fn oversized_svg_fails_full_decode_but_succeeds_via_direct_preview_rasterization() {
    let huge_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40000" height="20000"><rect x="0" y="0" width="40000" height="20000" fill="#108040"/></svg>"##;
    let origin = Origin::Memory {
        kind: super::super::source::MemoryOrigin::Clipboard,
        bytes: std::sync::Arc::from(&huge_svg[..]),
        format_hint: Some(Format::Svg),
    };
    let cancel = CancellationToken::new();

    let full_err = decode_origin(&origin, DecodeLimits::default(), &cancel)
        .expect_err("40000px SVG exceeds full-resolution edge limit");
    assert!(matches!(full_err, Error::DimensionsTooLarge { .. }));

    let preview = decode_preview(&origin, 2048, DecodeLimits::default(), &cancel)
        .expect("SVG preview rasterizes directly at bounded target size");
    assert!(preview.is_preview_downscaled);
    assert_eq!(preview.rgba.dimensions(), (2048, 1024));
    assert_eq!(preview.metadata.technical.width, 40_000);
    assert_eq!(preview.metadata.technical.height, 20_000);
}
