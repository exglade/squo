//! One-job execution and exclusive staging. Publication belongs to the host.
use crate::protocol::*;
use crate::{JobError, RuntimeErrorCode};
use squo_core::{process_prepared_with_controls, process_transformed, transform_input, ImageKind};
use std::fs;
use std::io::Write;

pub fn execute_spec(spec: &OptimizationSpec) -> Result<JobCompletion, JobError> {
    spec.validate()?;
    // Keep the workspace live if the parent exits while this worker runs.
    let _workspace_lease = spec
        .workspace_lease_path
        .as_ref()
        .map(|path| {
            let file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .map_err(|error| io_error(path, error))?;
            file.lock_shared().map_err(|error| io_error(path, error))?;
            Ok::<_, JobError>(file)
        })
        .transpose()?;
    let input = fs::read(&spec.input_path).map_err(|error| io_error(&spec.input_path, error))?;
    if spec
        .expected_content_hash
        .as_ref()
        .is_some_and(|expected| !expected.eq_ignore_ascii_case(&content_hash(&input)))
    {
        let mut error = JobError::new(
            RuntimeErrorCode::SourceChanged,
            "Input content changed after this job was prepared",
        );
        error.context.path = Some(spec.input_path.clone());
        return Err(error);
    }
    let prepared = &spec.prepared;
    let pipeline = &spec.pipeline;
    let controls = &spec.controls;
    let result = if let Some(pipeline) = pipeline {
        let transformed = transform_input(&input, &pipeline.transform)?;
        if pipeline.reject_transparent_jpeg
            && prepared.output_format() == Some(ImageKind::Jpeg)
            && transformed.has_transparency()
        {
            let mut error = JobError::new(
                RuntimeErrorCode::PreservationFailed,
                "JPEG output cannot preserve input transparency",
            );
            error.context.engine_id = Some(prepared.configuration().engine_id().to_owned());
            error.context.engine_schema_version =
                Some(prepared.configuration().engine_schema_version());
            error.context.output_format = Some("jpeg".to_owned());
            return Err(error);
        }
        process_transformed(&transformed, prepared, controls)?
    } else {
        process_prepared_with_controls(&input, prepared, controls)?
    };
    // Always stage a valid candidate, including identical or larger bytes.
    // Exclusive creation prevents an accidental overwrite of another file.
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&spec.output_path)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                staging_exists(&spec.output_path)
            } else {
                io_error(&spec.output_path, error)
            }
        })?;
    if let Err(error) = output.write_all(&result.output_bytes) {
        drop(output);
        let _ = fs::remove_file(&spec.output_path);
        return Err(io_error(&spec.output_path, error));
    }
    Ok(JobCompletion {
        output_format: result.output_format,
        diagnostics: result.diagnostics,
    })
}
