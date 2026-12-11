use crate::ImageKind;

/// Conservative, optional inspection for callers that want to preserve container
/// data when using the single-raster encoders. A positive result means animation,
/// extensions, or metadata may be discarded. This is a heuristic, not a complete
/// preservation audit, and ordinary processing never invokes it automatically.
pub fn raster_reencode_may_discard_data(bytes: &[u8], kind: ImageKind) -> bool {
    match kind {
        ImageKind::WebP => bytes
            .windows(4)
            .any(|chunk| matches!(chunk, b"ANIM" | b"ANMF" | b"ICCP" | b"EXIF" | b"XMP ")),
        ImageKind::Gif => {
            bytes.iter().filter(|byte| **byte == 0x2c).count() > 1 || bytes.contains(&0x21)
        }
        ImageKind::Bmp => bytes
            .get(14..18)
            .and_then(|value| value.try_into().ok())
            .map(u32::from_le_bytes)
            .is_some_and(|size| size > 40),
        // Multi-page TIFF and its metadata need a container-aware implementation.
        ImageKind::Tiff => true,
        _ => false,
    }
}
