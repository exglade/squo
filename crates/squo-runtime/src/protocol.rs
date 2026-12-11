use crate::{JobError, RuntimeErrorCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use squo_core::{
    validate_prepared_processing, validate_transform_options, CodecDiagnostic, ImageKind,
    PreparedProcessing, ProcessingControls, ProcessingErrorCode, TransformOptions,
};
use std::fs;
use std::path::{Path, PathBuf};

pub const WORKER_PROTOCOL_VERSION: u8 = 6;

/// Optional tools/preservation policy composed by a host, outside encoder config.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessingPipeline {
    pub transform: TransformOptions,
    pub reject_transparent_jpeg: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OptimizationSpec {
    pub protocol_version: u8,
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    /// SHA-256 of the bytes used to prepare this job. Omit to process the
    /// contents present at execution instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_content_hash: Option<String>,
    /// Optional host workspace lease, shared by parent and worker until done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_lease_path: Option<PathBuf>,
    /// Optional wall-clock execution limit, enforced by the isolated scheduler.
    /// Queue time is excluded; codec-specific advisory limits remain separate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    pub prepared: PreparedProcessing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<ProcessingPipeline>,
    #[serde(default)]
    pub controls: ProcessingControls,
}

impl OptimizationSpec {
    pub fn process(
        input_path: PathBuf,
        output_path: PathBuf,
        prepared: PreparedProcessing,
    ) -> Self {
        Self::process_pipeline(
            input_path,
            output_path,
            prepared,
            None,
            ProcessingControls::default(),
        )
    }

    pub fn process_pipeline(
        input_path: PathBuf,
        output_path: PathBuf,
        prepared: PreparedProcessing,
        pipeline: Option<ProcessingPipeline>,
        controls: ProcessingControls,
    ) -> Self {
        Self {
            protocol_version: WORKER_PROTOCOL_VERSION,
            input_path,
            output_path,
            prepared,
            pipeline,
            controls,
            expected_content_hash: None,
            workspace_lease_path: None,
            timeout_ms: None,
        }
    }

    pub fn with_expected_content_hash(mut self, hash: String) -> Self {
        self.expected_content_hash = Some(hash);
        self
    }

    pub fn with_workspace_lease(mut self, path: PathBuf) -> Self {
        self.workspace_lease_path = Some(path);
        self
    }

    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = Some(timeout_ms);
        self
    }

    /// Checks the envelope and complete configuration without reading source
    /// bytes or resolving defaults. Processing requires a fresh staging path.
    /// The scheduler calls this before inserting a job.
    pub fn validate(&self) -> Result<(), JobError> {
        if self.protocol_version != WORKER_PROTOCOL_VERSION {
            let mut error = JobError::new(
                RuntimeErrorCode::UnsupportedWorkerProtocol,
                format!(
                    "Unsupported worker protocol version {}",
                    self.protocol_version
                ),
            );
            error.context.protocol_version = Some(self.protocol_version);
            return Err(error);
        }
        if self.timeout_ms == Some(0) {
            return Err(JobError::new(
                RuntimeErrorCode::InvalidWorkerRequest,
                "Execution timeout must be greater than zero milliseconds",
            ));
        }
        if self.input_path == self.output_path {
            return Err(JobError::new(
                RuntimeErrorCode::InvalidWorkerRequest,
                "Worker output must be a separate staging file",
            ));
        }
        if self.expected_content_hash.as_ref().is_some_and(|hash| {
            hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        }) {
            return Err(JobError::new(
                RuntimeErrorCode::InvalidWorkerRequest,
                "Expected content hash must be a 64-digit SHA-256 hex string",
            ));
        }
        let prepared = &self.prepared;
        let pipeline = &self.pipeline;
        validate_prepared_processing(prepared)?;
        if let Some(pipeline) = pipeline {
            validate_transform_options(&pipeline.transform)?;
            squo_core::validate_transformed_processing(prepared)?;
        }
        match fs::symlink_metadata(&self.output_path) {
            Ok(_) => return Err(staging_exists(&self.output_path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(&self.output_path, error)),
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobCompletion {
    pub output_format: ImageKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<Vec<CodecDiagnostic>>,
}

impl JobCompletion {
    pub fn validate_for(&self, spec: &OptimizationSpec) -> Result<(), JobError> {
        let result = self;
        let prepared = &spec.prepared;
        let expected = prepared
            .output_format()
            .map(|format| format.capability_id().to_owned())
            .unwrap_or_else(|| {
                squo_core::engine_schemas()
                    .into_iter()
                    .find(|engine| engine.capability.id == prepared.configuration().engine_id())
                    .map(|engine| engine.capability.output_format)
                    .unwrap_or_default()
            });
        if result.output_format.capability_id() != expected {
            return Err(wrong_completion());
        }
        Ok(())
    }
}

fn wrong_completion() -> JobError {
    JobError::new(
        RuntimeErrorCode::WorkerProtocol,
        "Worker completion does not match the requested operation or output format",
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "event",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkerProcessEvent {
    Started {
        protocol_version: u8,
    },
    Completed {
        protocol_version: u8,
        completion: JobCompletion,
    },
    Failed {
        protocol_version: u8,
        error: JobError,
    },
}

/// Hashing is optional transport policy, never part of encoding or diagnostics.
pub fn content_hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn io_error(path: &Path, error: std::io::Error) -> JobError {
    let mut failure = JobError::new(ProcessingErrorCode::Io, error.to_string());
    failure.context.path = Some(path.to_path_buf());
    failure
}

pub(crate) fn staging_exists(path: &Path) -> JobError {
    let mut error = JobError::new(
        RuntimeErrorCode::InvalidWorkerRequest,
        "Worker staging output already exists",
    );
    error.context.path = Some(path.to_path_buf());
    error
}
