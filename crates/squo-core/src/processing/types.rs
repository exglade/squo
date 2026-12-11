use crate::{ImageKind, MetadataPolicy, OptionValue, OutputEngineCapability};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use thiserror::Error;

pub const CONFIGURATION_SCHEMA_VERSION: u32 = 1;
pub type EngineOptions = BTreeMap<String, OptionValue>;

/// Per-run codec controls, separate from versioned encoder configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessingControls {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_timeout_ms: Option<u64>,
}

/// Caller values. Missing options inherit; caller-specific sources are already
/// combined before reaching core. Files must state their common schema version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessingConfiguration {
    #[serde(deserialize_with = "version")]
    pub schema_version: u32,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub engine_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_version"
    )]
    pub engine_schema_version: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub metadata_policy: Option<MetadataPolicy>,
    #[serde(default)]
    pub options: EngineOptions,
}

impl Default for ProcessingConfiguration {
    fn default() -> Self {
        Self {
            schema_version: CONFIGURATION_SCHEMA_VERSION,
            engine_id: None,
            engine_schema_version: None,
            metadata_policy: None,
            options: EngineOptions::new(),
        }
    }
}

/// Input bytes are passed separately; file/job transport is not encoder config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessingRequest {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub output_format: Option<ImageKind>,
    pub configuration: ProcessingConfiguration,
}

impl ProcessingRequest {
    /// Parses TOML syntax and structure. `prepare` performs semantic validation.
    pub fn from_toml(source: &str) -> Result<Self, ProcessingError> {
        toml::from_str(source).map_err(|error| {
            ProcessingError::new(ProcessingErrorCode::InvalidConfiguration, error.to_string())
        })
    }

    pub fn to_toml(&self) -> Result<String, ProcessingError> {
        toml::to_string_pretty(self).map_err(|error| {
            ProcessingError::new(ProcessingErrorCode::InvalidConfiguration, error.to_string())
        })
    }
}

/// Complete values. Fields are read-only through the public Rust interface;
/// deserialized snapshots are validated by `process_prepared`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolvedConfiguration {
    #[serde(deserialize_with = "version")]
    pub(super) schema_version: u32,
    pub(super) engine_id: String,
    #[serde(deserialize_with = "version")]
    pub(super) engine_schema_version: u32,
    pub(super) metadata_policy: MetadataPolicy,
    pub(super) options: EngineOptions,
}

impl ResolvedConfiguration {
    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }
    pub fn engine_id(&self) -> &str {
        &self.engine_id
    }
    pub fn engine_schema_version(&self) -> u32 {
        self.engine_schema_version
    }
    pub fn metadata_policy(&self) -> MetadataPolicy {
        self.metadata_policy
    }
    pub fn options(&self) -> &EngineOptions {
        &self.options
    }

    /// A fully explicit configuration for saving or editing without inheritance.
    pub fn to_configuration(&self) -> ProcessingConfiguration {
        ProcessingConfiguration {
            schema_version: self.schema_version,
            engine_id: Some(self.engine_id.clone()),
            engine_schema_version: Some(self.engine_schema_version),
            metadata_policy: Some(self.metadata_policy),
            options: self.options.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreparedProcessing {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub(super) output_format: Option<ImageKind>,
    pub(super) configuration: ResolvedConfiguration,
}

impl PreparedProcessing {
    pub fn output_format(&self) -> Option<ImageKind> {
        self.output_format
    }
    pub fn configuration(&self) -> &ResolvedConfiguration {
        &self.configuration
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSchema {
    pub schema_version: u32,
    pub available: bool,
    pub capability: OutputEngineCapability,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessingResult {
    pub output_bytes: Vec<u8>,
    pub output_format: ImageKind,
    /// Only useful facts supplied by a codec during execution. No inspection
    /// pass is made to populate this field; current adapters return None.
    pub diagnostics: Option<Vec<CodecDiagnostic>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodecDiagnostic {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingErrorCode {
    InvalidConfiguration,
    UnsupportedConfigurationVersion,
    UnknownEngine,
    UnsupportedEngineSchemaVersion,
    UnavailableEngine,
    UnknownOption,
    InvalidOption,
    MissingOption,
    UnsupportedMetadataPolicy,
    UnsupportedOutputFormat,
    UnsupportedConversion,
    InvalidInput,
    DecodeFailed,
    EncodeFailed,
    Io,
    InvalidOutput,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessingErrorContext {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_schema_version: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

/// Stable machine-readable failure, usable unchanged by worker/scheduler DTOs.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[error("{message}")]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessingError {
    pub code: ProcessingErrorCode,
    pub message: String,
    pub context: Box<ProcessingErrorContext>,
}

impl ProcessingError {
    pub fn new(code: ProcessingErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            context: Box::default(),
        }
    }

    pub(super) fn engine(mut self, id: &str, version: u32) -> Self {
        self.context.engine_id = Some(id.to_owned());
        self.context.engine_schema_version = Some(version);
        self
    }

    pub(super) fn option(mut self, id: &str) -> Self {
        self.context.option = Some(id.to_owned());
        self
    }
}

fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

fn version<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let number = serde_json::Number::deserialize(deserializer)?;
    if let Some(value) = number.as_u64().and_then(|value| u32::try_from(value).ok()) {
        return Ok(value);
    }
    if let Some(value) = number.as_f64() {
        if value.fract() == 0.0 && value >= 0.0 && value <= u32::MAX as f64 {
            return Ok(value as u32);
        }
    }
    Err(serde::de::Error::custom(
        "expected a nonnegative u32 integer version",
    ))
}

fn optional_version<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u32>, D::Error> {
    version(deserializer).map(Some)
}
