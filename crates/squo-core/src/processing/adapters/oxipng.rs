use super::*;
use image::{metadata::Orientation, ImageDecoder};
use std::io::Cursor;
pub(super) struct Oxipng;
impl RasterEncoder for Oxipng {
    fn format(&self) -> ImageKind {
        ImageKind::Png
    }
    fn definition(&self) -> EngineSchema {
        schema(
            "oxipng",
            self.output_format(),
            crate::OutputEngineKind::SameFormatOptimizer,
            false,
            crate::MetadataPolicy::all().to_vec(),
            vec![
                crate::OptionDefinition {
                    id: "effort".into(),
                    value_type: crate::OptionValueType::Integer {
                        minimum: 0,
                        maximum: 6,
                        step: 1,
                    },
                    default_value: 3.into(),
                },
                crate::OptionDefinition {
                    id: "interlace".into(),
                    value_type: crate::OptionValueType::Boolean,
                    default_value: false.into(),
                },
            ],
        )
    }
    fn process_encoded(
        &self,
        bytes: &[u8],
        input: ImageKind,
        config: &ResolvedConfiguration,
        controls: &ProcessingControls,
    ) -> Result<ProcessingResult, ProcessingError> {
        self.validate_input(input)?;
        if input != ImageKind::Png {
            return raster::process(self, bytes, input, config, controls);
        }
        self.optimize(bytes, config, controls)
    }
    fn encode(
        &self,
        image: &DynamicImage,
        config: &ResolvedConfiguration,
        icc: Option<Vec<u8>>,
        exif: Option<Vec<u8>>,
        controls: &ProcessingControls,
    ) -> Result<ProcessingResult, ProcessingError> {
        let png =
            png::encode_pixels(image, config.metadata_policy, icc, exif).map_err(|error| {
                adapter_failure(self, ProcessingErrorCode::EncodeFailed, error.to_string())
            })?;
        self.optimize(&png, config, controls)
    }
}

impl Oxipng {
    fn optimize(
        &self,
        png: &[u8],
        config: &ResolvedConfiguration,
        controls: &ProcessingControls,
    ) -> Result<ProcessingResult, ProcessingError> {
        let effort = config.options["effort"]
            .as_integer()
            .expect("validated Oxipng effort") as u8;
        let mut options = ::oxipng::Options::from_preset(effort);
        options.force = true;
        options.timeout = controls
            .codec_timeout_ms
            .map(std::time::Duration::from_millis);
        options.interlace = config.options["interlace"].as_boolean();
        let orientation = if config.metadata_policy == crate::MetadataPolicy::RemoveAncillary {
            options.strip = ::oxipng::StripChunks::Safe;
            image::codecs::png::PngDecoder::new(Cursor::new(png))
                .and_then(|mut decoder| decoder.orientation())
                .map_err(|error| {
                    adapter_failure(self, ProcessingErrorCode::DecodeFailed, error.to_string())
                })?
        } else {
            Orientation::NoTransforms
        };
        let mut bytes = ::oxipng::optimize_from_memory(png, &options).map_err(|error| {
            adapter_failure(self, ProcessingErrorCode::EncodeFailed, error.to_string())
        })?;
        self.restore_orientation(&mut bytes, orientation)?;
        Ok(self.result(bytes))
    }

    fn restore_orientation(
        &self,
        png: &mut Vec<u8>,
        orientation: Orientation,
    ) -> Result<(), ProcessingError> {
        if orientation == Orientation::NoTransforms {
            return Ok(());
        }
        // Native optimization must preserve all animation frames and encoded
        // pixels. Safe stripping removes eXIf, so restore only its display
        // orientation rather than retaining personal data or rasterizing APNG.
        const IHDR_END: usize = 8 + 12 + 13; // Signature, chunk framing, IHDR payload.
        if png.len() < IHDR_END || png.get(12..16) != Some(b"IHDR") {
            return Err(adapter_failure(
                self,
                ProcessingErrorCode::InvalidOutput,
                "PNG optimizer did not return a complete IHDR",
            ));
        }
        // Little-endian TIFF with one SHORT Orientation entry and no next IFD.
        let exif = [
            b'I',
            b'I',
            42,
            0,
            8,
            0,
            0,
            0,
            1,
            0,
            0x12,
            1,
            3,
            0,
            1,
            0,
            0,
            0,
            orientation.to_exif(),
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        let mut chunk = (exif.len() as u32).to_be_bytes().to_vec();
        chunk.extend_from_slice(b"eXIf");
        chunk.extend_from_slice(&exif);
        let checksum = crc32fast::hash(&chunk[4..]);
        chunk.extend_from_slice(&checksum.to_be_bytes());
        png.splice(IHDR_END..IHDR_END, chunk);
        Ok(())
    }
}
