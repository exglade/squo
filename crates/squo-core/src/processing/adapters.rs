//! Built-in adapters are registered once, alongside their option schemas.
mod bmp;
mod gif;
mod jpeg;
mod original;
mod oxipng;
mod png;
mod raster;
mod webp;
use super::*;
use crate::{ImageKind, OutputEngineCapability};
use image::DynamicImage;
use std::sync::OnceLock;

/// Encoded-input adapters own input preparation. Raster decoding is opt-in.
trait EngineAdapter: Send + Sync {
    fn schema(&self) -> EngineSchema;
    fn output_format(&self) -> ImageKind;
    /// Shape validation is shared; a backend can enforce relationships between options here.
    fn validate_configuration(
        &self,
        _config: &ResolvedConfiguration,
    ) -> Result<(), ProcessingError> {
        Ok(())
    }
    fn validate_input(&self, input: ImageKind) -> Result<(), ProcessingError>;
    fn raster_encoder(&self) -> Option<&dyn RasterEncoder> {
        None
    }
    fn process(
        &self,
        bytes: &[u8],
        input: ImageKind,
        config: &ResolvedConfiguration,
        controls: &ProcessingControls,
    ) -> Result<ProcessingResult, ProcessingError>;
    fn result(&self, output_bytes: Vec<u8>) -> ProcessingResult {
        ProcessingResult {
            output_bytes,
            output_format: self.output_format(),
            diagnostics: None,
        }
    }
}

/// Shared decoded-pixel preparation is an implementation choice of these codecs.
trait RasterEncoder: Send + Sync {
    fn definition(&self) -> EngineSchema;
    fn format(&self) -> ImageKind;
    fn validate_options(&self, _config: &ResolvedConfiguration) -> Result<(), ProcessingError> {
        Ok(())
    }
    fn transfer_metadata(&self) -> bool {
        true
    }
    fn process_encoded(
        &self,
        bytes: &[u8],
        input: ImageKind,
        config: &ResolvedConfiguration,
        controls: &ProcessingControls,
    ) -> Result<ProcessingResult, ProcessingError> {
        raster::process(self, bytes, input, config, controls)
    }
    fn encode(
        &self,
        image: &DynamicImage,
        config: &ResolvedConfiguration,
        icc: Option<Vec<u8>>,
        exif: Option<Vec<u8>>,
        controls: &ProcessingControls,
    ) -> Result<ProcessingResult, ProcessingError>;
}

impl<T: RasterEncoder> EngineAdapter for T {
    fn schema(&self) -> EngineSchema {
        self.definition()
    }
    fn output_format(&self) -> ImageKind {
        self.format()
    }
    fn validate_configuration(
        &self,
        config: &ResolvedConfiguration,
    ) -> Result<(), ProcessingError> {
        self.validate_options(config)
    }
    fn validate_input(&self, input: ImageKind) -> Result<(), ProcessingError> {
        if crate::format::raster_format(input).is_some() {
            Ok(())
        } else {
            Err(adapter_failure(
                self,
                ProcessingErrorCode::UnsupportedConversion,
                format!("{} cannot be raster decoded", input.capability_id()),
            ))
        }
    }
    fn raster_encoder(&self) -> Option<&dyn RasterEncoder> {
        Some(self)
    }
    fn process(
        &self,
        bytes: &[u8],
        input: ImageKind,
        config: &ResolvedConfiguration,
        controls: &ProcessingControls,
    ) -> Result<ProcessingResult, ProcessingError> {
        self.process_encoded(bytes, input, config, controls)
    }
}
fn adapter_failure<A: EngineAdapter + ?Sized>(
    adapter: &A,
    code: ProcessingErrorCode,
    message: impl Into<String>,
) -> ProcessingError {
    let schema = adapter.schema();
    ProcessingError::new(code, message).engine(&schema.capability.id, schema.schema_version)
}
pub(super) struct RegisteredEngine {
    pub schema: EngineSchema,
    adapter: &'static dyn EngineAdapter,
}
impl RegisteredEngine {
    fn new(adapter: &'static dyn EngineAdapter) -> Self {
        Self {
            schema: adapter.schema(),
            adapter,
        }
    }
    pub(super) fn validate_configuration(
        &self,
        config: &ResolvedConfiguration,
    ) -> Result<(), ProcessingError> {
        self.adapter.validate_configuration(config)
    }
    pub(super) fn validate_transformed(&self) -> Result<(), ProcessingError> {
        self.raster_encoder().map(|_| ())
    }
    fn raster_encoder(&self) -> Result<&dyn RasterEncoder, ProcessingError> {
        self.adapter.raster_encoder().ok_or_else(|| {
            adapter_failure(
                self.adapter,
                ProcessingErrorCode::UnsupportedConversion,
                "This adapter does not accept transformed pixels",
            )
        })
    }
    pub(super) fn validate_input(
        &self,
        input: ImageKind,
        output: ImageKind,
    ) -> Result<(), ProcessingError> {
        if output != self.adapter.output_format() {
            return Err(adapter_failure(
                self.adapter,
                ProcessingErrorCode::UnsupportedOutputFormat,
                format!("Adapter does not produce {}", output.capability_id()),
            ));
        }
        self.adapter.validate_input(input)
    }
    pub(super) fn process(
        &self,
        bytes: &[u8],
        input: ImageKind,
        output: ImageKind,
        config: &ResolvedConfiguration,
        controls: &ProcessingControls,
    ) -> Result<ProcessingResult, ProcessingError> {
        self.validate_input(input, output)?;
        self.adapter.process(bytes, input, config, controls)
    }
    pub(super) fn process_transformed(
        &self,
        input: &TransformedInput,
        config: &ResolvedConfiguration,
        controls: &ProcessingControls,
    ) -> Result<ProcessingResult, ProcessingError> {
        self.raster_encoder()?.encode(
            &input.image,
            config,
            input.icc.clone(),
            input.exif.clone(),
            controls,
        )
    }
}
pub(super) fn registered_engines() -> &'static [RegisteredEngine] {
    static REGISTRY: OnceLock<Vec<RegisteredEngine>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let adapters: &[&'static dyn EngineAdapter] = &[
            &oxipng::Oxipng,
            &png::Png,
            &jpeg::Jpeg,
            &webp::WebP,
            &gif::Gif,
            &bmp::Bmp,
            &original::JPEG,
            &original::WEBP,
            &original::GIF,
            &original::BMP,
            &original::TIFF,
            &original::JPEG_XR,
        ];
        let engines: Vec<_> = adapters
            .iter()
            .map(|&adapter| RegisteredEngine::new(adapter))
            .collect();
        let mut identities = std::collections::BTreeSet::new();
        for engine in &engines {
            assert_eq!(
                engine.schema.capability.output_format,
                engine.adapter.output_format().capability_id()
            );
            assert!(engine.schema.schema_version > 0);
            let mut option_ids = std::collections::BTreeSet::new();
            assert!(
                engine
                    .schema
                    .capability
                    .options
                    .iter()
                    .all(|option| !option.id.is_empty() && option_ids.insert(&option.id)),
                "duplicate or empty option identity"
            );
            assert!(
                identities.insert(engine.schema.capability.id.clone()),
                "duplicate engine identity"
            );
            assert!(
                engine
                    .schema
                    .capability
                    .options
                    .iter()
                    .all(|option| option.accepts(&option.default_value)),
                "engine declares an invalid option default"
            );
        }
        engines
    })
}
pub fn engine_schemas() -> Vec<EngineSchema> {
    registered_engines()
        .iter()
        .map(|engine| engine.schema.clone())
        .collect()
}
pub(crate) fn supported_output_formats(input: ImageKind) -> Vec<crate::OutputFormatCapability> {
    ImageKind::all()
        .iter()
        .copied()
        .filter_map(|output| {
            let engine_ids: Vec<_> = registered_engines()
                .iter()
                .filter(|engine| {
                    engine.schema.available && engine.validate_input(input, output).is_ok()
                })
                .map(|engine| engine.schema.capability.id.clone())
                .collect();
            if engine_ids.is_empty() {
                return None;
            }
            Some(crate::OutputFormatCapability {
                id: output.capability_id().into(),
                engine_ids,
            })
        })
        .collect()
}
fn schema(
    id: &str,
    output: ImageKind,
    kind: crate::OutputEngineKind,
    same_format: bool,
    metadata_policies: Vec<crate::MetadataPolicy>,
    options: Vec<crate::OptionDefinition>,
) -> EngineSchema {
    EngineSchema {
        schema_version: 1,
        available: output.is_supported(),
        capability: OutputEngineCapability {
            id: id.into(),
            kind,
            output_format: output.capability_id().into(),
            requires_same_input_format: same_format,
            metadata_policies,
            options,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DiagnosticRaster;
    impl RasterEncoder for DiagnosticRaster {
        fn definition(&self) -> EngineSchema {
            png::Png.definition()
        }
        fn format(&self) -> ImageKind {
            ImageKind::Png
        }
        fn encode(
            &self,
            image: &DynamicImage,
            config: &ResolvedConfiguration,
            icc: Option<Vec<u8>>,
            exif: Option<Vec<u8>>,
            controls: &ProcessingControls,
        ) -> Result<ProcessingResult, ProcessingError> {
            let mut result = png::Png.encode(image, config, icc, exif, controls)?;
            result.diagnostics = Some(vec![CodecDiagnostic {
                code: Some("codec-fact".into()),
                message: "Codec fact".into(),
            }]);
            Ok(result)
        }
    }

    #[test]
    fn raster_diagnostics_survive_encoded_and_transformed_paths() {
        let input = include_bytes!("../../../../fixtures/test.png");
        let prepared = prepare(
            &ProcessingRequest {
                output_format: Some(ImageKind::Png),
                configuration: ProcessingConfiguration {
                    engine_id: Some("image-png".into()),
                    engine_schema_version: Some(1),
                    ..Default::default()
                },
            },
            ImageKind::Png,
        )
        .unwrap();
        let engine = RegisteredEngine::new(&DiagnosticRaster);
        let controls = ProcessingControls::default();
        let direct = engine
            .process(
                input,
                ImageKind::Png,
                ImageKind::Png,
                prepared.configuration(),
                &controls,
            )
            .unwrap();
        let transformed = transform_input(input, &Default::default()).unwrap();
        let transformed = engine
            .process_transformed(&transformed, prepared.configuration(), &controls)
            .unwrap();
        assert!(direct.diagnostics.is_some());
        assert_eq!(direct.diagnostics, transformed.diagnostics);
    }

    struct EncodedOnly;
    impl EngineAdapter for EncodedOnly {
        fn schema(&self) -> EngineSchema {
            schema(
                "encoded-only-test",
                ImageKind::Png,
                crate::OutputEngineKind::Encoder,
                true,
                vec![crate::MetadataPolicy::PreserveSupported],
                vec![],
            )
        }
        fn output_format(&self) -> ImageKind {
            ImageKind::Png
        }
        fn validate_input(&self, input: ImageKind) -> Result<(), ProcessingError> {
            if input == ImageKind::Png {
                Ok(())
            } else {
                Err(adapter_failure(
                    self,
                    ProcessingErrorCode::UnsupportedConversion,
                    "PNG input required",
                ))
            }
        }
        fn process(
            &self,
            bytes: &[u8],
            _: ImageKind,
            _: &ResolvedConfiguration,
            _: &ProcessingControls,
        ) -> Result<ProcessingResult, ProcessingError> {
            let mut result = self.result(bytes.to_vec());
            result.diagnostics = Some(vec![CodecDiagnostic {
                code: Some("native-fact".into()),
                message: "Native processing fact".into(),
            }]);
            Ok(result)
        }
    }

    #[test]
    fn encoded_only_adapters_do_not_inherit_raster_preparation_or_transform_support() {
        let engine = RegisteredEngine::new(&EncodedOnly);
        let config = ResolvedConfiguration {
            schema_version: CONFIGURATION_SCHEMA_VERSION,
            engine_id: "encoded-only-test".into(),
            engine_schema_version: 1,
            metadata_policy: crate::MetadataPolicy::PreserveSupported,
            options: Default::default(),
        };
        // Deliberately undecodable: preparation belongs entirely to this adapter.
        let output = engine
            .process(
                b"native encoded stream",
                ImageKind::Png,
                ImageKind::Png,
                &config,
                &ProcessingControls::default(),
            )
            .unwrap();
        assert_eq!(output.output_bytes, b"native encoded stream");
        assert_eq!(
            output.diagnostics.unwrap()[0].code.as_deref(),
            Some("native-fact")
        );
        let error = engine.validate_transformed().unwrap_err();
        assert_eq!(error.code, ProcessingErrorCode::UnsupportedConversion);
        assert_eq!(
            error.context.engine_id.as_deref(),
            Some("encoded-only-test")
        );
        assert!(engine
            .validate_input(ImageKind::Jpeg, ImageKind::Png)
            .is_err());
    }
}
