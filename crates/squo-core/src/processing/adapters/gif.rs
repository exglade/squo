use super::*;
pub(super) struct Gif;
impl RasterEncoder for Gif {
    fn format(&self) -> ImageKind {
        ImageKind::Gif
    }
    fn definition(&self) -> EngineSchema {
        schema(
            "image-gif",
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
        image::codecs::gif::GifEncoder::new(&mut bytes)
            .encode_frame(image::Frame::new(image.to_rgba8()))
            .map_err(|error| {
                adapter_failure(self, ProcessingErrorCode::EncodeFailed, error.to_string())
            })?;
        Ok(self.result(bytes))
    }
}
