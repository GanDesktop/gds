use super::*;
use image::{ImageBuffer, Rgba};
use std::sync::Arc;

#[test]
fn raster_uses_actual_type_and_rejects_a_broken_preview() {
    let src = ImageBuffer::from_pixel(3, 2, Rgba([50u8, 20, 80, 255]));
    let mut buf = Cursor::new(Vec::new());
    src.write_to(&mut buf, ImageFormat::Png).expect("test PNG");
    let bytes = buf.into_inner();
    assert!(kind("application/octet-stream", &bytes) == Some(Kind::Image));
    let scope = Scope::new(false);
    let page = render(Kind::Image, &bytes, 1, &scope).expect("native preview");
    assert_eq!(page.mime, "image/png");
    assert_eq!(page.count, 1);
    assert!(image::load_from_memory(&page.png).is_ok());
    assert!(render(Kind::Pdf, b"Not a PDF", 1, &scope).is_err());
    let short = Arc::<[u8]>::from(&b"GIF89a"[..]);
    assert!(render(Kind::Image, &short, 1, &scope).is_err());
}

// Run inside the mail Nix environment, with its installed Poppler and Bubblewrap.
#[test]
#[ignore = "requires usable Bubblewrap, Poppler and prlimit"]
fn sandbox_rasterizes_requested_pdf_pages_and_releases_temp_files() {
    let src = include_bytes!("test-pages.pdf");
    let scope = Scope::new(false);
    let first = render(Kind::Pdf, src, 1, &scope).expect("first PDF page");
    let second = render(Kind::Pdf, src, 2, &scope).expect("second PDF page");
    assert_eq!(first.count, 2);
    assert_ne!(first.png, second.png);
    assert!(render(Kind::Pdf, src, 3, &scope).is_err());
    assert!(render(Kind::Pdf, b"%PDF-broken", 1, &scope).is_err());
}
