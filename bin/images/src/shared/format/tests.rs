use super::format_byte_size;

#[test]
fn formats_binary_units_from_bytes_through_tebibytes() {
    assert_eq!(format_byte_size(0), "0 B");
    assert_eq!(format_byte_size(1023), "1023 B");
    assert_eq!(format_byte_size(1024), "1.0 KiB");
    assert_eq!(format_byte_size(2048), "2.0 KiB");
    assert_eq!(format_byte_size(1024 * 1024), "1.0 MiB");
    assert_eq!(format_byte_size(1024 * 1024 * 1024), "1.0 GiB");
    assert_eq!(format_byte_size(3 * 1024 * 1024 * 1024 / 2), "1.5 GiB");
    assert_eq!(format_byte_size(1024_u64.pow(4)), "1.0 TiB");
    assert_eq!(format_byte_size(5 * 1024_u64.pow(4) / 2), "2.5 TiB");
}
