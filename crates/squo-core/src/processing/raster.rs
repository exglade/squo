use super::*;
use crate::{ImageKind, TransformOptions};
use image::{DynamicImage, ImageReader};
use std::io::Cursor;

/// Decoded output of the separate resize/metadata tool. Pixel storage is opaque
/// so callers cannot bypass the tool's source-format and metadata bookkeeping.
pub struct TransformedInput {
    pub(super) source_format: ImageKind,
    pub(super) image: DynamicImage,
    pub(super) icc: Option<Vec<u8>>,
    pub(super) exif: Option<Vec<u8>>,
}

impl TransformedInput {
    /// Optional caller policy check; ordinary core processing never invokes it.
    pub fn has_transparency(&self) -> bool {
        self.image
            .to_rgba8()
            .pixels()
            .any(|pixel| pixel.0[3] != u8::MAX)
    }
}

pub fn validate_transform_options(options: &TransformOptions) -> Result<(), ProcessingError> {
    options.resize.validate()
}

/// Decodes and resizes one raster, retaining ICC/EXIF according to the explicit
/// tool settings. It performs no encoding or preset/engine selection.
pub fn transform_input(
    bytes: &[u8],
    options: &TransformOptions,
) -> Result<TransformedInput, ProcessingError> {
    validate_transform_options(options)?;
    let source_format = detect_format(bytes)?;
    let format = crate::format::raster_format(source_format).ok_or_else(|| {
        ProcessingError::new(
            ProcessingErrorCode::UnsupportedConversion,
            format!(
                "{} cannot be decoded for this transform",
                source_format.label()
            ),
        )
    })?;
    let failure = |error: image::ImageError| {
        ProcessingError::new(ProcessingErrorCode::DecodeFailed, error.to_string())
    };
    let decoder = ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .map_err(failure)?;
    let raster = crate::raster_decode::decode_oriented(
        decoder,
        options.keep_color_profile,
        !options.remove_personal_metadata,
    )
    .map_err(failure)?;
    let image = crate::resize::resize_image(raster.image, options.resize)?;
    Ok(TransformedInput {
        source_format,
        image,
        icc: raster.icc,
        exif: raster.exif,
    })
}
