//! Terminal and JSON-line presentation. Application code emits typed outcomes.
use crate::application::BatchEvent;
use serde::Serialize;
use squo_runtime::JobError;
use std::io::{self, Write};
use std::path::Path;

pub fn help() -> io::Result<()> {
    writeln!(io::stdout().lock(), "{}", crate::args::HELP)
}
pub fn version() -> io::Result<()> {
    writeln!(io::stdout().lock(), "squo {}", env!("CARGO_PKG_VERSION"))
}
pub fn usage_error(message: &str) -> io::Result<()> {
    writeln!(
        io::stderr().lock(),
        "error: {message}\nFor more information, try '--help'."
    )
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Failed<'a> {
    event: &'static str,
    path: Option<&'a Path>,
    error: &'a JobError,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Completed<'a> {
    event: &'static str,
    path: &'a Path,
    output_path: Option<&'a Path>,
    output_format: &'static str,
    input_bytes: usize,
    output_bytes: usize,
    diagnostics: &'a Option<Vec<squo_core::CodecDiagnostic>>,
}

fn json_line(output: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    // Serialize before touching the stream: invalid path encodings become an
    // ordinary I/O error rather than a json! panic or a half-serialized record.
    let mut bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    bytes.push(b'\n');
    output.write_all(&bytes)?;
    output.flush()
}

pub fn render(event: BatchEvent<'_>, json: bool) -> io::Result<()> {
    let output = &mut io::stdout().lock();
    let errors = &mut io::stderr().lock();
    match event {
        BatchEvent::Empty if !json => writeln!(output, "No supported image files found."),
        BatchEvent::Empty => Ok(()),
        BatchEvent::Failed { path, error } if json => json_line(
            errors,
            &Failed {
                event: "failed",
                path,
                error,
            },
        ),
        BatchEvent::Failed { path, error } => {
            let code = serde_json::to_value(error.code).expect("error codes serialize");
            let prefix = path
                .map(|path| format!("{}: ", path.display()))
                .unwrap_or_default();
            writeln!(
                errors,
                "{prefix}[{}] {}",
                code.as_str().unwrap(),
                error.message
            )
        }
        BatchEvent::Completed(result) if json => json_line(
            output,
            &Completed {
                event: "completed",
                path: &result.path,
                output_path: result.output_path.as_deref(),
                output_format: result.output_format.capability_id(),
                input_bytes: result.input_bytes,
                output_bytes: result.output_bytes,
                diagnostics: &result.diagnostics,
            },
        ),
        BatchEvent::Completed(result) => {
            if let Some(path) = &result.output_path {
                writeln!(
                    output,
                    "{} -> {}: {} -> {} bytes",
                    result.path.display(),
                    path.display(),
                    result.input_bytes,
                    result.output_bytes
                )
            } else {
                writeln!(
                    output,
                    "{}: kept original ({} -> {} bytes)",
                    result.path.display(),
                    result.input_bytes,
                    result.output_bytes
                )
            }
        }
    }
}
