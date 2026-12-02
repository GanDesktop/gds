use std::io::Write;

use flate2::{Compression, write::GzEncoder};

use super::*;

fn gzip_member(payload: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(payload).expect("write gzip payload");
    encoder.finish().expect("finish gzip member")
}

#[test]
fn sniffs_plain_and_gzipped_svg_while_rejecting_non_svg_gzip() {
    let plain = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"8\" height=\"8\"/>";
    let svgz = gzip_member(plain);
    let other_gz = gzip_member(b"hello world, not an svg document");

    assert!(is_svg_bytes(plain));
    assert!(is_svg_or_svgz_bytes(plain));
    assert!(!is_svg_bytes(&svgz));
    assert!(is_svg_or_svgz_bytes(&svgz));
    assert!(!is_svg_or_svgz_bytes(&other_gz));
}

#[test]
fn multi_member_exact_limit_overflow_bad_crc_and_trailing_garbage() {
    let mut two_members = gzip_member(b"abc");
    two_members.extend_from_slice(&gzip_member(b"def"));

    assert_eq!(
        decompress_svgz_bounded(&two_members, 6).expect("exact limit"),
        b"abcdef"
    );

    let err = decompress_svgz_bounded(&two_members, 5).expect_err("limit + 1 must fail");
    assert!(matches!(
        err,
        SvgError::TooLarge {
            limit_bytes: 5,
            actual_bytes: 6,
        }
    ));

    let mut bad_crc = gzip_member(b"abcdef");
    let crc_pos = bad_crc.len() - 8;
    bad_crc[crc_pos] ^= 0xFF;
    assert!(matches!(
        decompress_svgz_bounded(&bad_crc, 6),
        Err(SvgError::Usvg(usvg::Error::MalformedGZip))
    ));

    let mut trailing_garbage = gzip_member(b"abcdef");
    trailing_garbage.extend_from_slice(b"junk");
    assert!(matches!(
        decompress_svgz_bounded(&trailing_garbage, 6),
        Err(SvgError::Usvg(usvg::Error::MalformedGZip))
    ));
}
