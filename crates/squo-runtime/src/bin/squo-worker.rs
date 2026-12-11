use squo_core::ProcessingErrorCode;
use squo_runtime::{execute_spec, OptimizationSpec, WorkerProcessEvent, WORKER_PROTOCOL_VERSION};
use squo_runtime::{JobError, RuntimeErrorCode};
use std::io::{self, Read, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let result = read_request().and_then(|spec| {
        write_event(&WorkerProcessEvent::Started {
            protocol_version: WORKER_PROTOCOL_VERSION,
        })?;
        execute_spec(&spec)
    });
    match result {
        Ok(completion) => {
            if write_event(&WorkerProcessEvent::Completed {
                protocol_version: WORKER_PROTOCOL_VERSION,
                completion,
            })
            .is_ok()
            {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(error) => {
            let _ = write_event(&WorkerProcessEvent::Failed {
                protocol_version: WORKER_PROTOCOL_VERSION,
                error,
            });
            ExitCode::from(1)
        }
    }
}

fn read_request() -> Result<OptimizationSpec, JobError> {
    let mut source = String::new();
    io::stdin()
        .read_to_string(&mut source)
        .map_err(|error| JobError::new(ProcessingErrorCode::Io, error.to_string()))?;
    let value: serde_json::Value = serde_json::from_str(&source).map_err(invalid_request)?;
    // Inspect the envelope before deserializing the operation, so an old wire
    // shape is rejected as a version mismatch rather than a codec/config error.
    let version = value
        .get("protocolVersion")
        .and_then(|value| value.as_u64());
    if version != Some(u64::from(WORKER_PROTOCOL_VERSION)) {
        let mut error = JobError::new(
            RuntimeErrorCode::UnsupportedWorkerProtocol,
            format!(
                "Unsupported worker protocol version {}",
                value
                    .get("protocolVersion")
                    .unwrap_or(&serde_json::Value::Null)
            ),
        );
        error.context.protocol_version = version.and_then(|version| u8::try_from(version).ok());
        return Err(error);
    }
    let spec: OptimizationSpec = serde_json::from_value(value).map_err(invalid_request)?;
    spec.validate()?;
    Ok(spec)
}

fn invalid_request(error: serde_json::Error) -> JobError {
    JobError::new(RuntimeErrorCode::InvalidWorkerRequest, error.to_string())
}

fn write_event(event: &WorkerProcessEvent) -> Result<(), JobError> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    serde_json::to_writer(&mut output, event).map_err(invalid_request)?;
    output
        .write_all(b"\n")
        .and_then(|_| output.flush())
        .map_err(|error| JobError::new(ProcessingErrorCode::Io, error.to_string()))
}
