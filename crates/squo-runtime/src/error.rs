//! Execution failures and lossless transport of core processing failures.
use serde::{Deserialize, Serialize};
use squo_core::{ProcessingError, ProcessingErrorCode, ProcessingErrorContext};
use std::ops::{Deref, DerefMut};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeErrorCode {
    SourceChanged,
    Cancelled,
    TimedOut,
    UnsupportedWorkerProtocol,
    InvalidWorkerRequest,
    WorkerProtocol,
    WorkerProcess,
    SchedulerUnavailable,
    InvalidRequest,
    Internal,
    PreservationFailed,
    PublicationFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum JobErrorCode {
    Processing(ProcessingErrorCode),
    Runtime(RuntimeErrorCode),
}
impl From<ProcessingErrorCode> for JobErrorCode {
    fn from(value: ProcessingErrorCode) -> Self {
        Self::Processing(value)
    }
}
impl From<RuntimeErrorCode> for JobErrorCode {
    fn from(value: RuntimeErrorCode) -> Self {
        Self::Runtime(value)
    }
}
impl PartialEq<ProcessingErrorCode> for JobErrorCode {
    fn eq(&self, other: &ProcessingErrorCode) -> bool {
        *self == Self::Processing(*other)
    }
}
impl PartialEq<RuntimeErrorCode> for JobErrorCode {
    fn eq(&self, other: &RuntimeErrorCode) -> bool {
        *self == Self::Runtime(*other)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobErrorContext {
    #[serde(flatten)]
    pub processing: ProcessingErrorContext,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}
impl Deref for JobErrorContext {
    type Target = ProcessingErrorContext;
    fn deref(&self) -> &Self::Target {
        &self.processing
    }
}
impl DerefMut for JobErrorContext {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.processing
    }
}

/// A flat wire envelope retains the exact core code, message, and context.
/// Runtime codes and context are owned here rather than by the codec contract.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[error("{message}")]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobError {
    pub code: JobErrorCode,
    pub message: String,
    pub context: Box<JobErrorContext>,
}
impl JobError {
    pub fn new(code: impl Into<JobErrorCode>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            context: Box::default(),
        }
    }
}
impl From<ProcessingError> for JobError {
    fn from(error: ProcessingError) -> Self {
        Self {
            code: error.code.into(),
            message: error.message,
            context: Box::new(JobErrorContext {
                processing: *error.context,
                ..Default::default()
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn core_failure_round_trips_without_losing_or_wrapping_its_details() {
        let mut core = ProcessingError::new(ProcessingErrorCode::InvalidOption, "Invalid quality");
        core.context.engine_id = Some("image-jpeg".into());
        core.context.option = Some("quality".into());
        let expected = serde_json::to_value(&core).unwrap();
        let error = JobError::from(core);
        let wire = serde_json::to_value(&error).unwrap();
        assert_eq!(wire, expected);
        assert_eq!(serde_json::from_value::<JobError>(wire).unwrap(), error);
    }
}
