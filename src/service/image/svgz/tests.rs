use std::io::Write;

use flate2::{Compression, write::GzEncoder};

use super::*;

fn gzip_member(payload: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(payload).expect("write gzip payload");
    encoder.finish().expect("finish gzip member")
}

#[test]
fn crc32_matches_ieee_check_vector() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
}

#[test]
fn multi_member_exact_limit_overflow_bad_crc_and_trailing_garbage() {
    let mut two_members = gzip_member(b"abc");
    two_members.extend_from_slice(&gzip_member(b"def"));

    // Exact limit reads through the trailer and succeeds.
    assert_eq!(
        decompress_svgz_bounded(&two_members, 6).expect("exact limit"),
        b"abcdef"
    );

    // One byte over the limit reports TooLarge with the first excess byte observed.
    let err = decompress_svgz_bounded(&two_members, 5).expect_err("limit + 1 must fail");
    assert!(matches!(
        err,
        Error::TooLarge {
            limit_bytes: 5,
            actual_bytes: 6,
        }
    ));

    // Corrupted trailer CRC fails even when output length equals max_bytes.
    let mut bad_crc = gzip_member(b"abcdef");
    let crc_pos = bad_crc.len() - 8;
    bad_crc[crc_pos] ^= 0xFF;
    assert!(matches!(
        decompress_svgz_bounded(&bad_crc, 6),
        Err(Error::Svg(resvg::usvg::Error::MalformedGZip))
    ));

    // Non-gzip trailing suffix fails even when output length equals max_bytes.
    let mut trailing_garbage = gzip_member(b"abcdef");
    trailing_garbage.extend_from_slice(b"junk");
    assert!(matches!(
        decompress_svgz_bounded(&trailing_garbage, 6),
        Err(Error::Svg(resvg::usvg::Error::MalformedGZip))
    ));
}
