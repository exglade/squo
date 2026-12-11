use super::*;
pub(super) struct Original {
    id: &'static str,
    format: ImageKind,
}
pub(super) static JPEG: Original = Original {
    id: "original-jpeg",
    format: ImageKind::Jpeg,
};
pub(super) static WEBP: Original = Original {
    id: "original-webp",
    format: ImageKind::WebP,
};
pub(super) static GIF: Original = Original {
    id: "original-gif",
    format: ImageKind::Gif,
};
pub(super) static BMP: Original = Original {
    id: "original-bmp",
    format: ImageKind::Bmp,
};
pub(super) static TIFF: Original = Original {
    id: "original-tiff",
    format: ImageKind::Tiff,
};
pub(super) static JPEG_XR: Original = Original {
    id: "original-jpeg-xr",
    format: ImageKind::JpegXr,
};
impl EngineAdapter for Original {
    fn output_format(&self) -> ImageKind {
        self.format
    }
    fn schema(&self) -> EngineSchema {
        schema(
            self.id,
            self.format,
            crate::OutputEngineKind::SameFormatOptimizer,
            true,
            vec![crate::MetadataPolicy::PreserveSupported],
            vec![],
        )
    }
    fn validate_input(&self, input: ImageKind) -> Result<(), ProcessingError> {
        if input == self.format {
            Ok(())
        } else {
            Err(adapter_failure(
                self,
                ProcessingErrorCode::UnsupportedConversion,
                "Original bytes require the same input and output format",
            ))
        }
    }
    fn process(
        &self,
        bytes: &[u8],
        input: ImageKind,
        _: &ResolvedConfiguration,
        _: &ProcessingControls,
    ) -> Result<ProcessingResult, ProcessingError> {
        self.validate_input(input)?;
        crate::format::dimensions(bytes, input)
            .map_err(|error| error.engine(self.id, self.schema().schema_version))?;
        Ok(self.result(bytes.to_vec()))
    }
}
