mod application;
mod args;
mod configuration;
mod discovery;
mod presentation;

use std::process::ExitCode;

fn main() -> ExitCode {
    let (result, json) = match args::parse_args(std::env::args_os().skip(1)) {
        Ok(args::Command::Help) => (presentation::help().map(|_| 0), false),
        Ok(args::Command::Version) => (presentation::version().map(|_| 0), false),
        Ok(args::Command::Run(settings)) => {
            let status = application::run(&settings, &mut |event| {
                presentation::render(event, settings.json)
            });
            (
                status.map(|status| match status {
                    application::BatchStatus::Success => 0,
                    application::BatchStatus::Failed => 1,
                    application::BatchStatus::Cancelled => 130,
                }),
                settings.json,
            )
        }
        Err(message) => (presentation::usage_error(&message).map(|_| 2), false),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            let error = squo_runtime::JobError::new(
                squo_core::ProcessingErrorCode::Io,
                format!("Could not write command output: {error}"),
            );
            let _ = presentation::render(
                application::BatchEvent::Failed {
                    path: None,
                    error: &error,
                },
                json,
            );
            ExitCode::from(1)
        }
    }
}
