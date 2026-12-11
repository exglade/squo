//! JPEG APP/comment segment retention for orientation-normalized raster output.

use image::metadata::Orientation;
use std::ops::Range;

pub(crate) fn copy_metadata_segments(input: &[u8], encoded: &[u8]) -> Vec<u8> {
    let metadata = metadata_segments(input);
    if metadata.is_empty() || !encoded.starts_with(&[0xff, 0xd8]) {
        return encoded.to_vec();
    }

    let stripped = strip_metadata_segments(encoded);
    let mut output = Vec::with_capacity(stripped.len() + metadata.len());
    output.extend_from_slice(&[0xff, 0xd8]);
    output.extend_from_slice(&metadata);
    output.extend_from_slice(&stripped[2..]);
    output
}

struct Segment {
    bytes: Range<usize>,
    payload: Range<usize>,
    marker: u8,
}

impl Segment {
    fn is_metadata(&self) -> bool {
        matches!(self.marker, 0xe0..=0xef | 0xfe)
    }
}

/// Read only pre-scan segments. Fill bytes belong to the following marker;
/// entropy-coded data and malformed tails are left untouched by the caller.
fn segment_at(input: &[u8], start: usize) -> Option<Segment> {
    if input.get(start) != Some(&0xff) {
        return None;
    }
    let mut cursor = start + 1;
    while input.get(cursor) == Some(&0xff) {
        cursor += 1;
    }
    let marker = *input.get(cursor)?;
    if matches!(marker, 0x00 | 0xda | 0xd9) {
        return None;
    }
    cursor += 1;
    let (payload, end) = if matches!(marker, 0x01 | 0xd0..=0xd8) {
        (cursor..cursor, cursor)
    } else {
        let length = u16::from_be_bytes([*input.get(cursor)?, *input.get(cursor + 1)?]) as usize;
        let end = cursor.checked_add(length)?;
        if length < 2 || end > input.len() {
            return None;
        }
        (cursor + 2..end, end)
    };
    Some(Segment {
        bytes: start..end,
        payload,
        marker,
    })
}

fn metadata_segments(input: &[u8]) -> Vec<u8> {
    if !input.starts_with(&[0xff, 0xd8]) {
        return Vec::new();
    }
    let mut cursor = 2;
    let mut output = Vec::new();
    while let Some(segment) = segment_at(input, cursor) {
        cursor = segment.bytes.end;
        if segment.is_metadata() {
            let offset = output.len();
            output.extend_from_slice(&input[segment.bytes.clone()]);
            if segment.marker == 0xe1 && input[segment.payload.clone()].starts_with(b"Exif\0\0") {
                let payload_start = offset + segment.payload.start - segment.bytes.start + 6;
                let _ = Orientation::remove_from_exif_chunk(&mut output[payload_start..]);
            }
        }
    }
    output
}

fn strip_metadata_segments(input: &[u8]) -> Vec<u8> {
    if !input.starts_with(&[0xff, 0xd8]) {
        return input.to_vec();
    }
    let mut cursor = 2;
    let mut output = vec![0xff, 0xd8];
    while let Some(segment) = segment_at(input, cursor) {
        cursor = segment.bytes.end;
        if !segment.is_metadata() {
            output.extend_from_slice(&input[segment.bytes]);
        }
    }
    output.extend_from_slice(&input[cursor..]);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_markers_share_one_parser_and_preserve_the_scan_verbatim() {
        let source = b"\xff\xd8\xff\xff\xe1\x00\x05abc\xff\xff\xfe\x00\x05def\xff\xd9";
        let encoded = b"\xff\xd8\xff\xff\xe0\x00\x05old\xff\xff\x01\xff\xff\xdb\x00\x03q\xff\xda\x00\x02\xff\x00\xfe\xff\xd9";
        let expected = b"\xff\xd8\xff\xff\xe1\x00\x05abc\xff\xff\xfe\x00\x05def\xff\xff\x01\xff\xff\xdb\x00\x03q\xff\xda\x00\x02\xff\x00\xfe\xff\xd9";
        assert_eq!(copy_metadata_segments(source, encoded), expected);
    }

    #[test]
    fn truncated_and_invalid_segment_tails_are_never_dropped_or_indexed() {
        for tail in [
            b"\xff".as_slice(),
            b"\xff\xff",
            b"\xff\xe1\x00",
            b"\xff\xe1\x00\x01",
            b"\xff\xe1\x00\x08x",
        ] {
            let input = [b"\xff\xd8".as_slice(), tail].concat();
            assert!(metadata_segments(&input).is_empty());
            assert_eq!(strip_metadata_segments(&input), input);
        }
    }
}
