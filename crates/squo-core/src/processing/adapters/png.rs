use super::*;
pub(super) struct Png;
impl RasterEncoder for Png {
    fn format(&self) -> ImageKind {
        ImageKind::Png
    }
    fn definition(&self) -> EngineSchema {
        schema(
            "image-png",
            self.output_format(),
            crate::OutputEngineKind::Encoder,
            false,
            crate::MetadataPolicy::all().to_vec(),
            vec![],
        )
    }
    fn encode(
        &self,
        image: &DynamicImage,
        config: &ResolvedConfiguration,
        icc: Option<Vec<u8>>,
        exif: Option<Vec<u8>>,
        _: &ProcessingControls,
    ) -> Result<ProcessingResult, ProcessingError> {
        let bytes = encode_pixels(image, config.metadata_policy, icc, exif).map_err(|error| {
            adapter_failure(self, ProcessingErrorCode::EncodeFailed, error.to_string())
        })?;
        Ok(self.result(bytes))
    }
}

/// Fixed intermediate PNG representation, independent of an adapter's options.
pub(super) fn encode_pixels(
    image: &DynamicImage,
    metadata: crate::MetadataPolicy,
    icc: Option<Vec<u8>>,
    exif: Option<Vec<u8>>,
) -> Result<Vec<u8>, image::ImageError> {
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
    raster::metadata(&mut encoder, metadata, icc, exif);
    image.write_with_encoder(encoder)?;
    Ok(bytes)
}
