use super::*;
pub(super) struct Bmp;
impl RasterEncoder for Bmp {
    fn format(&self) -> ImageKind {
        ImageKind::Bmp
    }
    fn definition(&self) -> EngineSchema {
        schema(
            "image-bmp",
            self.output_format(),
            crate::OutputEngineKind::Encoder,
            false,
            crate::MetadataPolicy::all().to_vec(),
            vec![],
        )
    }
    fn transfer_metadata(&self) -> bool {
        false
    }
    fn encode(
        &self,
        image: &DynamicImage,
        _: &ResolvedConfiguration,
        _: Option<Vec<u8>>,
        _: Option<Vec<u8>>,
        _: &ProcessingControls,
    ) -> Result<ProcessingResult, ProcessingError> {
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(image.to_rgba8())
            .write_with_encoder(image::codecs::bmp::BmpEncoder::new(&mut bytes))
            .map_err(|error| {
                adapter_failure(self, ProcessingErrorCode::EncodeFailed, error.to_string())
            })?;
        Ok(self.result(bytes))
    }
}
