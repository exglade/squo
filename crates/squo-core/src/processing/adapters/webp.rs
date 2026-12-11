use super::*;
pub(super) struct WebP;
impl RasterEncoder for WebP {
    fn format(&self) -> ImageKind {
        ImageKind::WebP
    }
    fn definition(&self) -> EngineSchema {
        schema(
            "image-webp",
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
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut bytes);
        raster::metadata(&mut encoder, config.metadata_policy, icc, exif);
        DynamicImage::ImageRgba8(image.to_rgba8())
            .write_with_encoder(encoder)
            .map_err(|error| {
                adapter_failure(self, ProcessingErrorCode::EncodeFailed, error.to_string())
            })?;
        Ok(self.result(bytes))
    }
}
