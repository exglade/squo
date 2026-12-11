use crate::format::raster_format;
use crate::resize::resize_image;
use crate::{ImageKind, ProcessingError, ProcessingErrorCode, ResizeMode};
use image::codecs::png::PngEncoder;
use image::ImageReader;
use std::io::Cursor;

pub fn render_preview_png(
    bytes: &[u8],
    kind: ImageKind,
    max_width: u32,
    max_height: u32,
) -> Result<Vec<u8>, ProcessingError> {
    let format = raster_format(kind).ok_or_else(|| {
        ProcessingError::new(
            ProcessingErrorCode::UnsupportedConversion,
            format!("{} preview is unavailable", kind.label()),
        )
    })?;
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|error| {
            ProcessingError::new(ProcessingErrorCode::InvalidInput, error.to_string())
        })?;
    if width.max(height) > 24_000 || u64::from(width) * u64::from(height) > 100_000_000 {
        return Err(ProcessingError::new(
            ProcessingErrorCode::InvalidInput,
            "This image is too large to preview safely",
        ));
    }
    let failure = |error: image::ImageError| {
        ProcessingError::new(ProcessingErrorCode::DecodeFailed, error.to_string())
    };
    let decoder = ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .map_err(failure)?;
    let raster = crate::raster_decode::decode_oriented(decoder, false, false).map_err(failure)?;
    let preview = resize_image(
        raster.image,
        ResizeMode::Fit {
            max_width: max_width.max(1),
            max_height: max_height.max(1),
        },
    )?;
    let mut output = Vec::new();
    preview
        .write_with_encoder(PngEncoder::new(&mut output))
        .map_err(|error| {
            ProcessingError::new(ProcessingErrorCode::EncodeFailed, error.to_string())
        })?;
    Ok(output)
}
