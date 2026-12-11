//! Shared configuration, preparation, and byte processing.
//!
//! Callers own preset selection and publication. Preparation resolves the
//! versioned core baseline and engine defaults; prepared jobs are complete
//! snapshots suitable for transport. All encoding uses this contract; resize and
//! inspection remain separate tools.

mod adapters;
mod configuration;
mod raster;
mod schema;
mod types;

pub use adapters::engine_schemas;
pub(crate) use adapters::supported_output_formats;
pub use configuration::{core_default_configuration, prepare, validate_prepared_processing};
pub use raster::{transform_input, validate_transform_options, TransformedInput};
pub use schema::processing_request_schema;
pub use types::*;

use std::path::Path;

/// Identifies content without decoding pixels or inspecting preservation traits.
pub fn detect_format(bytes: &[u8]) -> Result<crate::ImageKind, ProcessingError> {
    crate::ImageKind::from_magic(bytes).ok_or_else(|| {
        ProcessingError::new(
            ProcessingErrorCode::InvalidInput,
            "Input is not a recognized image format",
        )
    })
}

/// Resolves configuration and executes one request. No size comparison or
/// post-encode inspection is performed.
pub fn process(
    bytes: &[u8],
    request: &ProcessingRequest,
) -> Result<ProcessingResult, ProcessingError> {
    let input_format = detect_format(bytes)?;
    let prepared = prepare(request, input_format)?;
    process_prepared(bytes, &prepared)
}

/// Executes a complete snapshot, without consulting current defaults or presets.
/// Deserialized snapshots are checked for completeness and compatibility.
pub fn process_prepared(
    bytes: &[u8],
    prepared: &PreparedProcessing,
) -> Result<ProcessingResult, ProcessingError> {
    process_prepared_with_controls(bytes, prepared, &ProcessingControls::default())
}

pub fn process_prepared_with_controls(
    bytes: &[u8],
    prepared: &PreparedProcessing,
    controls: &ProcessingControls,
) -> Result<ProcessingResult, ProcessingError> {
    let input_format = detect_format(bytes)?;
    let engine = configuration::validate_prepared(prepared, input_format)?;
    let output_format = prepared.output_format.unwrap_or(input_format);
    engine.process(
        bytes,
        input_format,
        output_format,
        &prepared.configuration,
        controls,
    )
}

/// Encodes the result of the separate resize/metadata tool with the selected
/// adapter. This does not choose another encoder or re-resolve configuration.
pub fn process_transformed(
    input: &TransformedInput,
    prepared: &PreparedProcessing,
    controls: &ProcessingControls,
) -> Result<ProcessingResult, ProcessingError> {
    let engine = configuration::validate_prepared(prepared, input.source_format)?;
    engine.process_transformed(input, &prepared.configuration, controls)
}

/// Checks an explicitly composed raster tool/encoder pipeline before queueing.
pub fn validate_transformed_processing(
    prepared: &PreparedProcessing,
) -> Result<(), ProcessingError> {
    configuration::validated_snapshot(prepared)?.validate_transformed()
}

/// Thin read-only file wrapper. Naming, overwrite decisions, and publication
/// belong to the caller. The file is read when this function is invoked.
pub fn process_file(
    path: impl AsRef<Path>,
    request: &ProcessingRequest,
) -> Result<ProcessingResult, ProcessingError> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).map_err(|error| {
        let mut failure = ProcessingError::new(ProcessingErrorCode::Io, error.to_string());
        failure.context.path = Some(path.to_path_buf());
        failure
    })?;
    process(&bytes, request)
}
