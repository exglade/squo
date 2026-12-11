use super::*;
pub(super) struct Jpeg;
impl RasterEncoder for Jpeg {
    fn format(&self) -> ImageKind {
        ImageKind::Jpeg
    }
    fn definition(&self) -> EngineSchema {
        schema(
            "image-jpeg",
            self.output_format(),
            crate::OutputEngineKind::Encoder,
            false,
            crate::MetadataPolicy::all().to_vec(),
            vec![crate::OptionDefinition {
                id: "quality".into(),
                value_type: crate::OptionValueType::Integer {
                    minimum: 1,
                    maximum: 100,
                    step: 1,
                },
                default_value: 84.into(),
            }],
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
        let quality = config.options["quality"]
            .as_integer()
            .expect("validated JPEG quality") as u8;
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality);
        raster::metadata(&mut encoder, config.metadata_policy, icc, exif);
        encoder.encode_image(image).map_err(|error| {
            adapter_failure(self, ProcessingErrorCode::EncodeFailed, error.to_string())
        })?;
        Ok(self.result(bytes))
    }
}
