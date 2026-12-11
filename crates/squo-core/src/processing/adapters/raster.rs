use super::*;
use crate::MetadataPolicy;
use image::{ImageEncoder, ImageReader};
use std::io::Cursor;
pub(super) fn process<A: RasterEncoder + ?Sized>(
    adapter: &A,
    bytes: &[u8],
    input: ImageKind,
    config: &ResolvedConfiguration,
    controls: &ProcessingControls,
) -> Result<ProcessingResult, ProcessingError> {
    let format = crate::format::raster_format(input).ok_or_else(|| {
        ProcessingError::new(
            ProcessingErrorCode::UnsupportedConversion,
            "Input cannot be raster decoded",
        )
        .engine(&config.engine_id, config.engine_schema_version)
    })?;
    let failure = |error: image::ImageError| {
        ProcessingError::new(ProcessingErrorCode::DecodeFailed, error.to_string())
            .engine(&config.engine_id, config.engine_schema_version)
    };
    let decoder = ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .map_err(failure)?;
    let copy_jpeg = adapter.transfer_metadata()
        && input == ImageKind::Jpeg
        && adapter.format() == ImageKind::Jpeg
        && config.metadata_policy == MetadataPolicy::PreserveSupported;
    let preserve = adapter.transfer_metadata()
        && config.metadata_policy == MetadataPolicy::PreserveSupported
        && !copy_jpeg;
    let raster =
        crate::raster_decode::decode_oriented(decoder, preserve, preserve).map_err(failure)?;
    let mut result = adapter.encode(&raster.image, config, raster.icc, raster.exif, controls)?;
    if copy_jpeg {
        result.output_bytes =
            crate::jpeg_metadata::copy_metadata_segments(bytes, &result.output_bytes);
    }
    Ok(result)
}
pub(super) fn metadata(
    encoder: &mut impl ImageEncoder,
    metadata: MetadataPolicy,
    icc: Option<Vec<u8>>,
    exif: Option<Vec<u8>>,
) {
    // PreserveSupported permits omission of metadata unsupported by the encoder.
    if metadata == MetadataPolicy::PreserveSupported {
        if let Some(value) = icc {
            let _ = encoder.set_icc_profile(value);
        }
        if let Some(value) = exif {
            let _ = encoder.set_exif_metadata(value);
        }
    }
}
