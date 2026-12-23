//! Lossless container chunk rewriters for JPEG, PNG, and WebP metadata updates.
//!
//! PNG and WebP container framing, CRC32 validation, RIFF padding, and `VP8X` dimension
//! upgrades delegate to [`img_parts`]. JPEG rewriting retains a strict full-stream marker/ECS
//! scanner because `img_parts::jpeg::Jpeg` stops at the first `SOS` and skips non-`0xFF`
//! pre-scan bytes, which would neither strip post-`SOS` privacy markers nor reject malformed
//! marker padding.

use img_parts::{
    Bytes, ImageEXIF as _,
    png::{Png, PngChunk},
    riff::RiffContent,
    webp::{
        CHUNK_ALPH, CHUNK_ANIM, CHUNK_ANMF, CHUNK_EXIF as WEBP_CHUNK_EXIF, CHUNK_ICCP, CHUNK_VP8,
        CHUNK_VP8L, CHUNK_VP8X, CHUNK_XMP, WebP,
    },
};
use png::text_metadata::EncodableTextChunk as _;

use crate::service::image::{Error, source::Format};

use super::{
    EditableFields, SanitizePolicy,
    exif_ifd::{TiffBuildOptions, build_exif_tiff, strip_exif_header},
};

const JPEG_EXIF_HEADER: &[u8; 6] = b"Exif\0\0";
const MAX_PNG_TEXT_BYTES: usize = 1024 * 1024;
const MAX_PNG_CHUNK_LEN: usize = 0x7FFF_FFFF;
const PNG_CHUNK_IHDR: [u8; 4] = *b"IHDR";
const PNG_CHUNK_EXIF: [u8; 4] = *b"eXIf";
const PNG_CHUNK_IDAT: [u8; 4] = *b"IDAT";
const PNG_CHUNK_IEND: [u8; 4] = *b"IEND";
const PNG_CHUNK_TIME: [u8; 4] = *b"tIME";

/// Rewrites metadata chunks in a JPEG, PNG, or WebP container without re-encoding pixels.
///
/// # Errors
/// Returns [`Error::UnsupportedOperation`] for formats without lossless container rewriting or
/// [`Error::InvalidMetadata`] when the container framing is truncated or malformed.
pub fn rewrite_container_metadata(
    container_bytes: &[u8],
    format: Format,
    edits: Option<&EditableFields>,
    policy: SanitizePolicy,
) -> Result<Vec<u8>, Error> {
    if !format.capabilities().can_losslessly_rewrite_metadata {
        return Err(Error::UnsupportedOperation(
            "format does not support lossless metadata container rewriting",
        ));
    }
    match format {
        Format::Jpeg => rewrite_jpeg(container_bytes, edits, policy),
        Format::Png => rewrite_png(container_bytes, edits, policy),
        Format::WebP => rewrite_webp(container_bytes, edits, policy),
        _ => Err(Error::UnsupportedOperation(
            "format does not support lossless metadata container rewriting",
        )),
    }
}

pub(super) fn inspect_png_text_chunks(bytes: &[u8], fields: &mut EditableFields) {
    let mut decoder = png::Decoder::new_with_limits(
        std::io::Cursor::new(bytes),
        png::Limits {
            bytes: MAX_PNG_TEXT_BYTES.saturating_mul(4),
        },
    );
    decoder.set_ignore_iccp_chunk(true);
    let Ok(mut reader) = decoder.read_info() else {
        return;
    };
    // Advance past IDAT without decompressing pixels so post-IDAT text chunks populate `info`.
    let _ = reader.finish();

    let info = reader.info();
    let mut text_budget = MAX_PNG_TEXT_BYTES;

    for chunk in &info.utf8_text {
        let mut owned = chunk.clone();
        if owned.decompress_text_with_limit(text_budget).is_ok()
            && let Ok(text) = owned.get_text()
            && text.len() <= text_budget
        {
            text_budget = text_budget.saturating_sub(text.len());
            assign_png_text_field(fields, &owned.keyword, text);
        }
    }
    for chunk in &info.uncompressed_latin1_text {
        if chunk.text.len() <= text_budget {
            text_budget = text_budget.saturating_sub(chunk.text.len());
            assign_png_text_field(fields, &chunk.keyword, chunk.text.clone());
        }
    }
    for chunk in &info.compressed_latin1_text {
        let mut owned = chunk.clone();
        if owned.decompress_text_with_limit(text_budget).is_ok()
            && let Ok(text) = owned.get_text()
            && text.len() <= text_budget
        {
            text_budget = text_budget.saturating_sub(text.len());
            assign_png_text_field(fields, &owned.keyword, text);
        }
    }
}

fn assign_png_text_field(fields: &mut EditableFields, key: &str, value: String) {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return;
    }
    let owned = trimmed.to_owned();
    match key {
        "Title" if fields.title.is_none() => fields.title = Some(owned),
        "Description" if fields.description.is_none() => fields.description = Some(owned),
        "Author" if fields.artist.is_none() => fields.artist = Some(owned),
        "Copyright" if fields.copyright.is_none() => fields.copyright = Some(owned),
        _ => {}
    }
}

fn rewrite_jpeg(
    bytes: &[u8],
    edits: Option<&EditableFields>,
    policy: SanitizePolicy,
) -> Result<Vec<u8>, Error> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Err(Error::InvalidMetadata("missing JPEG SOI marker"));
    }

    let mut existing_exif: Option<&[u8]> = None;
    let mut pre_sos: Vec<&[u8]> = Vec::new();
    let mut from_sos: Vec<&[u8]> = Vec::new();
    let mut seen_sos = false;
    let mut seen_eoi = false;
    let mut pos = 2usize;

    while pos < bytes.len() {
        if bytes[pos] != 0xFF {
            return Err(Error::InvalidMetadata("missing JPEG marker 0xFF prefix"));
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        let Some(&marker) = bytes.get(pos) else {
            return Err(Error::InvalidMetadata("truncated JPEG marker"));
        };
        let marker_pair_start = pos - 1;
        pos += 1;

        if marker == 0x00 || marker == 0xD8 {
            return Err(Error::InvalidMetadata("unexpected JPEG control marker"));
        }
        if marker == 0xD9 {
            if !seen_sos {
                return Err(Error::InvalidMetadata("JPEG missing SOS marker before EOI"));
            }
            from_sos.push(&bytes[marker_pair_start..pos]);
            seen_eoi = true;
            break;
        }
        if matches!(marker, 0x01 | 0xD0..=0xD7) {
            let target = if seen_sos {
                &mut from_sos
            } else {
                &mut pre_sos
            };
            target.push(&bytes[marker_pair_start..pos]);
            continue;
        }

        let len_bytes = bytes
            .get(pos..pos + 2)
            .ok_or(Error::InvalidMetadata("truncated JPEG segment length"))?;
        let seg_len = usize::from(u16::from_be_bytes([len_bytes[0], len_bytes[1]]));
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return Err(Error::InvalidMetadata("invalid JPEG segment length"));
        }
        let payload = &bytes[pos + 2..pos + seg_len];
        let full_seg = &bytes[marker_pair_start..pos + seg_len];
        pos += seg_len;

        if marker == 0xDA {
            seen_sos = true;
            from_sos.push(full_seg);
            let ecs_end = scan_jpeg_entropy_end(bytes, pos)?;
            if ecs_end > pos {
                from_sos.push(&bytes[pos..ecs_end]);
            }
            pos = ecs_end;
            continue;
        }

        if should_strip_jpeg_segment(marker, payload, edits.is_some(), policy, &mut existing_exif) {
            continue;
        }

        let target = if seen_sos {
            &mut from_sos
        } else {
            &mut pre_sos
        };
        target.push(full_seg);
    }

    if !seen_sos || !seen_eoi {
        return Err(Error::InvalidMetadata("incomplete JPEG entropy stream"));
    }

    let new_tiff = build_exif_tiff(
        existing_exif,
        TiffBuildOptions {
            policy,
            edits,
            preserve_orientation: true,
            pixel_dims: None,
        },
    )?;

    let mut out = Vec::with_capacity(bytes.len() + new_tiff.len() + 32);
    out.extend_from_slice(&[0xFF, 0xD8]);

    let mut segments = pre_sos.into_iter().peekable();
    if let Some(first) = segments.peek()
        && first.len() >= 2
        && first[1] == 0xE0
        && let Some(app0) = segments.next()
    {
        out.extend_from_slice(app0);
    }

    if !new_tiff.is_empty() {
        let app1_len = 2 + JPEG_EXIF_HEADER.len() + new_tiff.len();
        let Ok(app1_len_u16) = u16::try_from(app1_len) else {
            return Err(Error::InvalidMetadata("EXIF segment exceeds 64 KiB"));
        };
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&app1_len_u16.to_be_bytes());
        out.extend_from_slice(JPEG_EXIF_HEADER);
        out.extend_from_slice(&new_tiff);
    }

    for seg in segments {
        out.extend_from_slice(seg);
    }
    for slice in from_sos {
        out.extend_from_slice(slice);
    }
    Ok(out)
}

fn scan_jpeg_entropy_end(bytes: &[u8], start: usize) -> Result<usize, Error> {
    let mut idx = start;
    while idx < bytes.len() {
        if bytes[idx] != 0xFF {
            idx += 1;
            continue;
        }
        let Some(&next) = bytes.get(idx + 1) else {
            return Err(Error::InvalidMetadata("truncated JPEG scan stream"));
        };
        if next == 0x00 {
            idx += 2;
            continue;
        }
        let mut marker_pos = idx + 1;
        while marker_pos < bytes.len() && bytes[marker_pos] == 0xFF {
            marker_pos += 1;
        }
        let Some(&marker) = bytes.get(marker_pos) else {
            return Err(Error::InvalidMetadata("truncated JPEG scan stream"));
        };
        if marker == 0x00 {
            return Err(Error::InvalidMetadata(
                "malformed JPEG marker padding before 0x00",
            ));
        }
        if (0xD0..=0xD7).contains(&marker) {
            idx = marker_pos + 1;
        } else {
            return Ok(idx);
        }
    }
    Err(Error::InvalidMetadata("truncated JPEG scan before EOI"))
}

fn should_strip_jpeg_segment<'a>(
    marker: u8,
    payload: &'a [u8],
    has_edits: bool,
    policy: SanitizePolicy,
    existing_exif: &mut Option<&'a [u8]>,
) -> bool {
    let strips_privacy_or_all = matches!(
        policy,
        SanitizePolicy::StripPrivacy | SanitizePolicy::StripAll
    );
    if marker == 0xE1 && payload.starts_with(JPEG_EXIF_HEADER) {
        if existing_exif.is_none() {
            *existing_exif = Some(&payload[JPEG_EXIF_HEADER.len()..]);
        }
        return true;
    }
    if marker == 0xE1
        && (has_edits || strips_privacy_or_all)
        && (payload.starts_with(b"http://ns.adobe.com/xap/1.0/\0")
            || payload.starts_with(b"http://ns.adobe.com/xmp/extension/\0"))
    {
        return true;
    }
    strips_privacy_or_all && matches!(marker, 0xED | 0xFE)
}

fn rewrite_png(
    bytes: &[u8],
    edits: Option<&EditableFields>,
    policy: SanitizePolicy,
) -> Result<Vec<u8>, Error> {
    let mut png = Png::from_bytes(Bytes::copy_from_slice(bytes))
        .map_err(|_| Error::InvalidMetadata("invalid or corrupted PNG container"))?;

    let chunks = png.chunks();
    if chunks.first().map(PngChunk::kind) != Some(PNG_CHUNK_IHDR)
        || chunks[1..]
            .iter()
            .any(|chunk| chunk.kind() == PNG_CHUNK_IHDR)
    {
        return Err(Error::InvalidMetadata(
            "missing, duplicate, or misplaced PNG IHDR chunk",
        ));
    }
    if !chunks.iter().any(|chunk| chunk.kind() == PNG_CHUNK_IDAT) {
        return Err(Error::InvalidMetadata("missing PNG IDAT chunk"));
    }
    if chunks.last().map(PngChunk::kind) != Some(PNG_CHUNK_IEND) {
        return Err(Error::InvalidMetadata("missing PNG IEND chunk"));
    }
    if chunks
        .iter()
        .any(|chunk| chunk.contents().len() > MAX_PNG_CHUNK_LEN)
    {
        return Err(Error::InvalidMetadata("PNG chunk exceeds 2 GiB"));
    }

    let existing_exif = png
        .chunks_by_type(PNG_CHUNK_EXIF)
        .last()
        .map(|chunk| chunk.contents().clone());

    let new_tiff = build_exif_tiff(
        existing_exif.as_deref(),
        TiffBuildOptions {
            policy,
            edits,
            preserve_orientation: true,
            pixel_dims: None,
        },
    )?;
    if new_tiff.len() > MAX_PNG_CHUNK_LEN {
        return Err(Error::InvalidMetadata("PNG chunk exceeds 2 GiB"));
    }

    let has_edits = edits.is_some();
    png.chunks_mut().retain(|chunk| {
        let kind = chunk.kind();
        if kind == PNG_CHUNK_EXIF {
            return false;
        }
        if kind == PNG_CHUNK_TIME
            && matches!(
                policy,
                SanitizePolicy::StripPrivacy | SanitizePolicy::StripAll
            )
        {
            return false;
        }
        if matches!(&kind, b"tEXt" | b"iTXt" | b"zTXt") {
            return !should_drop_png_text(chunk.contents(), has_edits, policy);
        }
        true
    });

    let mut inserted = Vec::new();
    if !new_tiff.is_empty() {
        inserted.push(PngChunk::new(PNG_CHUNK_EXIF, Bytes::from(new_tiff)));
    }
    if policy != SanitizePolicy::StripAll
        && let Some(fields) = edits
    {
        let mut pairs = vec![
            ("Title", fields.title.as_deref()),
            ("Description", fields.description.as_deref()),
        ];
        if policy != SanitizePolicy::StripPrivacy {
            pairs.push(("Author", fields.artist.as_deref()));
            pairs.push(("Copyright", fields.copyright.as_deref()));
        }
        for (keyword, value) in pairs {
            if let Some(trimmed) = value.map(str::trim).filter(|t| !t.is_empty()) {
                let mut encoded = Vec::new();
                png::text_metadata::ITXtChunk::new(keyword, trimmed).encode(&mut encoded)?;
                let mut raw = Bytes::from(encoded);
                let chunk = PngChunk::from_bytes(&mut raw)
                    .map_err(|_| Error::InvalidMetadata("failed to encode PNG iTXt chunk"))?;
                inserted.push(chunk);
            }
        }
    }

    let insert_pos = png
        .chunks()
        .iter()
        .position(|chunk| chunk.kind() == PNG_CHUNK_IDAT)
        .unwrap_or(1);
    png.chunks_mut().splice(insert_pos..insert_pos, inserted);

    let mut out = Vec::with_capacity(png.len());
    png.encoder()
        .write_to(&mut out)
        .map_err(|_| Error::InvalidMetadata("failed to encode PNG container"))?;
    Ok(out)
}

fn should_drop_png_text(data: &[u8], has_edits: bool, policy: SanitizePolicy) -> bool {
    let key = png_text_keyword(data);
    if policy == SanitizePolicy::StripAll {
        return true;
    }
    if policy == SanitizePolicy::StripPrivacy {
        return has_edits || !matches!(key, Some("Title" | "Description"));
    }
    has_edits
        && matches!(
            key,
            Some(
                "Title"
                    | "Description"
                    | "Author"
                    | "Copyright"
                    | "XML:com.adobe.xmp"
                    | "Raw profile type xmp"
            )
        )
}

fn png_text_keyword(data: &[u8]) -> Option<&str> {
    let sep = data.iter().position(|&b| b == 0)?;
    std::str::from_utf8(&data[..sep]).ok()
}

fn rewrite_webp(
    bytes: &[u8],
    edits: Option<&EditableFields>,
    policy: SanitizePolicy,
) -> Result<Vec<u8>, Error> {
    let mut webp = WebP::from_bytes(Bytes::copy_from_slice(bytes))
        .map_err(|_| Error::InvalidMetadata("invalid or truncated WebP container"))?;
    if usize::try_from(webp.len()).ok() != Some(bytes.len()) {
        return Err(Error::InvalidMetadata("WebP container has trailing bytes"));
    }
    if let Some(vp8x) = webp.chunk_by_id(CHUNK_VP8X)
        && vp8x.content().data().map(Bytes::len) != Some(10)
    {
        return Err(Error::InvalidMetadata("invalid WebP VP8X chunk size"));
    }

    // Read raw EXIF payload verbatim so malformed/truncated inputs still reach `build_exif_tiff`
    // rather than being hidden by `WebP::exif()`'s TIFF-prefix filter.
    let existing_exif = webp
        .chunks_by_id(WEBP_CHUNK_EXIF)
        .last()
        .and_then(|chunk| chunk.content().data())
        .cloned();
    let new_tiff = build_exif_tiff(
        existing_exif.as_deref().map(strip_exif_header),
        TiffBuildOptions {
            policy,
            edits,
            preserve_orientation: true,
            pixel_dims: None,
        },
    )?;

    if u32::try_from(new_tiff.len()).is_err()
        || u32::try_from(
            bytes
                .len()
                .saturating_add(new_tiff.len())
                .saturating_add(32),
        )
        .is_err()
    {
        return Err(Error::InvalidMetadata("WebP container exceeds 4 GiB"));
    }

    if edits.is_some()
        || matches!(
            policy,
            SanitizePolicy::StripPrivacy | SanitizePolicy::StripAll
        )
    {
        webp.remove_chunks_by_id(CHUNK_XMP);
    }

    if !webp.has_chunk(CHUNK_VP8X) && !new_tiff.is_empty() && webp.dimensions().is_none() {
        return Err(Error::InvalidMetadata(
            "cannot determine WebP canvas dimensions for VP8X header",
        ));
    }

    webp.set_exif((!new_tiff.is_empty()).then(|| Bytes::from(new_tiff)));
    sync_webp_vp8x_xmp_flag(&mut webp);
    webp.chunks_mut()
        .sort_by_key(|chunk| webp_chunk_order(chunk.id()));

    let mut out = Vec::with_capacity(webp.len() as usize);
    webp.encoder()
        .write_to(&mut out)
        .map_err(|_| Error::InvalidMetadata("failed to encode WebP container"))?;
    Ok(out)
}

fn sync_webp_vp8x_xmp_flag(webp: &mut WebP) {
    const VP8X_XMP_BIT: u8 = 1 << 2;
    let has_xmp = webp.has_chunk(CHUNK_XMP);
    if let Some(vp8x) = webp
        .chunks_mut()
        .iter_mut()
        .find(|chunk| chunk.id() == CHUNK_VP8X)
        && let RiffContent::Data(data) = vp8x.content_mut()
        && let Some(&first) = data.first()
    {
        let updated = if has_xmp {
            first | VP8X_XMP_BIT
        } else {
            first & !VP8X_XMP_BIT
        };
        if updated != first {
            let mut next = data.to_vec();
            next[0] = updated;
            *data = Bytes::from(next);
        }
    }
}

fn webp_chunk_order(id: [u8; 4]) -> u8 {
    match id {
        CHUNK_VP8X => 0,
        CHUNK_ICCP => 1,
        CHUNK_ANIM | CHUNK_ANMF | CHUNK_ALPH | CHUNK_VP8 | CHUNK_VP8L => 2,
        WEBP_CHUNK_EXIF => 3,
        CHUNK_XMP => 4,
        _ => 5,
    }
}
