//! Non-destructive metadata draft validation and mutations committed on save.

#[cfg(test)]
mod tests;

use gds::service::{
    file_tags,
    image::metadata::{EditableFields, GpsCoords},
};

use crate::entities::metadata::MetadataState;

/// Validation error for EXIF `DateTimeOriginal` (`YYYY:MM:DD HH:MM:SS`) strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapturedAtError {
    InvalidFormat,
    OutOfRange,
}

/// Validation error for decimal GPS latitude/longitude inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpsParseError {
    IncompletePair,
    InvalidLatitude,
    InvalidLongitude,
}

/// Stages privacy-metadata stripping into the document's metadata draft so the file on
/// disk is only modified when the user explicitly saves.
pub fn clear_privacy_in_draft(meta: &mut MetadataState) {
    meta.clear_privacy();
}

/// Applies edited metadata fields and desktop tags into `meta` as unsaved draft changes.
///
/// Returns `true` when the normalized draft, tag list, or privacy-strip flag changed.
pub fn apply_metadata_draft(
    meta: &mut MetadataState,
    fields: EditableFields,
    tags: Vec<String>,
) -> bool {
    let before = (
        meta.draft.normalized(),
        meta.tags.clone(),
        meta.strip_privacy_on_save,
    );
    meta.apply_edit(fields, tags);
    let after = (
        meta.draft.normalized(),
        meta.tags.clone(),
        meta.strip_privacy_on_save,
    );
    before != after
}

/// Validates and normalizes an EXIF capture timestamp (`YYYY:MM:DD HH:MM:SS`).
///
/// Blank inputs yield `Ok(None)` so users can clear the field.
pub fn parse_captured_at(raw: &str) -> Result<Option<String>, CapturedAtError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() != 19
        || bytes[4] != b':'
        || bytes[7] != b':'
        || bytes[10] != b' '
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return Err(CapturedAtError::InvalidFormat);
    }
    let parse_part = |range: std::ops::Range<usize>| -> Result<u32, CapturedAtError> {
        let slice = &trimmed[range];
        if !slice.bytes().all(|b| b.is_ascii_digit()) {
            return Err(CapturedAtError::InvalidFormat);
        }
        slice
            .parse::<u32>()
            .map_err(|_| CapturedAtError::InvalidFormat)
    };
    let year = parse_part(0..4)?;
    let month = parse_part(5..7)?;
    let day = parse_part(8..10)?;
    let hour = parse_part(11..13)?;
    let minute = parse_part(14..16)?;
    let second = parse_part(17..19)?;

    let max_day = days_in_month(year, month).ok_or(CapturedAtError::OutOfRange)?;
    if year == 0 || day == 0 || day > max_day || hour > 23 || minute > 59 || second > 59 {
        return Err(CapturedAtError::OutOfRange);
    }
    Ok(Some(trimmed.to_owned()))
}

const fn days_in_month(year: u32, month: u32) -> Option<u32> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => {
            let leap =
                (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
            Some(if leap { 29 } else { 28 })
        }
        _ => None,
    }
}

/// Validates and parses a decimal GPS latitude/longitude pair.
///
/// Both fields empty yields `Ok(None)`; filling only one field yields
/// [`GpsParseError::IncompletePair`].
pub fn parse_gps_pair(lat_raw: &str, lon_raw: &str) -> Result<Option<GpsCoords>, GpsParseError> {
    let lat_trimmed = lat_raw.trim();
    let lon_trimmed = lon_raw.trim();
    if lat_trimmed.is_empty() && lon_trimmed.is_empty() {
        return Ok(None);
    }
    if lat_trimmed.is_empty() || lon_trimmed.is_empty() {
        return Err(GpsParseError::IncompletePair);
    }
    let latitude = lat_trimmed
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && (-90.0..=90.0).contains(v))
        .ok_or(GpsParseError::InvalidLatitude)?;
    let longitude = lon_trimmed
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && (-180.0..=180.0).contains(v))
        .ok_or(GpsParseError::InvalidLongitude)?;
    Ok(Some(GpsCoords {
        latitude,
        longitude,
    }))
}

/// Formats a GPS decimal coordinate cleanly with up to 6 fractional digits.
pub fn format_gps_coord(value: f64) -> String {
    let formatted = format!("{value:.6}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Parses and validates comma-separated `user.xdg.tags` input, deduplicating in order.
pub fn parse_tags_input(raw: &str) -> Result<Vec<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let parts = file_tags::decode(trimmed.as_bytes()).map_err(|err| err.to_string())?;
    let mut parsed = Vec::with_capacity(parts.len());
    for part in parts {
        let candidate = part.trim();
        if candidate.is_empty() {
            continue;
        }
        file_tags::validate(candidate).map_err(|err| err.to_string())?;
        if !parsed.iter().any(|existing| existing == candidate) {
            parsed.push(candidate.to_owned());
        }
    }
    Ok(parsed)
}

/// Formats desktop file tags for single-line editing in the metadata dialog.
pub fn format_tags_input(tags: &[String]) -> String {
    tags.join(", ")
}
