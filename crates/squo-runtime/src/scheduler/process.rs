use super::*;
use crate::{JobError, RuntimeErrorCode};

fn worker_failure(message: impl Into<String>) -> RunError {
    RunError::Failed(JobError::new(RuntimeErrorCode::WorkerProcess, message))
}

fn parse_event(line: &str) -> Result<WorkerProcessEvent, JobError> {
    let invalid = |error: serde_json::Error| {
        JobError::new(
            RuntimeErrorCode::WorkerProtocol,
            format!("Could not parse worker process event: {error}"),
        )
    };
    let value: serde_json::Value = serde_json::from_str(line).map_err(invalid)?;
    let version = value
        .get("protocolVersion")
        .and_then(|version| version.as_u64());
    if version != Some(u64::from(WORKER_PROTOCOL_VERSION)) {
        let mut error = JobError::new(
            RuntimeErrorCode::UnsupportedWorkerProtocol,
            "Unsupported worker process event version",
        );
        error.context.protocol_version = version.and_then(|version| u8::try_from(version).ok());
        return Err(error);
    }
    serde_json::from_value(value).map_err(invalid)
}

pub(super) struct ProcessRunner {
    pub executable: Option<PathBuf>,
}

impl JobRunner for ProcessRunner {
    fn run(
        &self,
        spec: &OptimizationSpec,
        cancel: &AtomicBool,
        on_started: &mut dyn FnMut(),
    ) -> Result<JobCompletion, RunError> {
        let executable = match &self.executable {
            Some(path) => path.clone(),
            None => worker_process_path()?,
        };
        run_worker_process(&executable, spec, cancel, on_started)
    }
}

fn run_worker_process(
    executable: &Path,
    spec: &OptimizationSpec,
    cancel: &AtomicBool,
    on_started: &mut dyn FnMut(),
) -> Result<JobCompletion, RunError> {
    run_command(Command::new(executable), spec, cancel, &mut |event| {
        if matches!(event, WorkerProcessEvent::Started { .. }) {
            on_started();
        }
    })
}

#[derive(Debug)]
enum ProcessMessage {
    Event(Result<WorkerProcessEvent, JobError>),
    InputWritten(std::io::Result<()>),
    OutputClosed,
}

fn check_limits(
    cancel: &AtomicBool,
    started: std::time::Instant,
    timeout_ms: Option<u64>,
) -> Result<(), RunError> {
    if cancel.load(Ordering::Acquire) {
        return Err(RunError::Cancelled);
    }
    if let Some(timeout_ms) = timeout_ms {
        if started.elapsed() >= Duration::from_millis(timeout_ms) {
            let mut error = JobError::new(
                RuntimeErrorCode::TimedOut,
                format!("Job exceeded its {timeout_ms} ms execution timeout"),
            );
            error.context.timeout_ms = Some(timeout_ms);
            return Err(RunError::Failed(error));
        }
    }
    Ok(())
}

fn run_command(
    mut command: Command,
    spec: &OptimizationSpec,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(&WorkerProcessEvent),
) -> Result<JobCompletion, RunError> {
    use super::process_tree::ProcessTree;
    use std::io::Write;
    if cancel.load(Ordering::Acquire) {
        return Err(RunError::Cancelled);
    }
    let request = serde_json::to_vec(spec).map_err(|error| worker_failure(error.to_string()))?;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Start the wall-clock limit at dispatch, never at queue submission.
    let execution_started = std::time::Instant::now();
    let mut process = ProcessTree::spawn(command)
        .map_err(|error| worker_failure(format!("Could not start worker process: {error}")))?;
    let Some(mut stdin) = process.child.stdin.take() else {
        return Err(worker_failure("Worker process stdin was unavailable"));
    };
    let Some(stdout) = process.child.stdout.take() else {
        return Err(worker_failure("Worker process stdout was unavailable"));
    };
    let (sender, receiver) = mpsc::channel();
    let input_sender = sender.clone();
    let writer = thread::spawn(move || {
        let result = stdin.write_all(&request);
        drop(stdin); // EOF is part of the one-request protocol.
        let _ = input_sender.send(ProcessMessage::InputWritten(result));
    });
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let parsed = line
                .map_err(|error| JobError::new(RuntimeErrorCode::WorkerProcess, error.to_string()))
                .and_then(|line| parse_event(&line));
            if sender.send(ProcessMessage::Event(parsed)).is_err() {
                return;
            }
        }
        let _ = sender.send(ProcessMessage::OutputClosed);
    });

    let mut started = false;
    let mut input_written = false;
    let mut completion = None;
    let mut result = loop {
        if let Err(error) = check_limits(cancel, execution_started, spec.timeout_ms) {
            break Err(error);
        }
        if completion.is_some() && input_written {
            match process.has_exited() {
                Ok(true) => break Ok(completion.take().unwrap()),
                Ok(false) => {}
                Err(error) => break Err(worker_failure(error.to_string())),
            }
        }
        match receiver.recv_timeout(Duration::from_millis(25)) {
            Ok(ProcessMessage::InputWritten(Ok(()))) => input_written = true,
            Ok(ProcessMessage::InputWritten(Err(error))) => {
                break Err(worker_failure(format!(
                    "Could not write worker request: {error}"
                )))
            }
            Ok(ProcessMessage::Event(Ok(event))) => {
                match &event {
                    WorkerProcessEvent::Started { .. } if !started && completion.is_none() => {
                        started = true
                    }
                    WorkerProcessEvent::Completed { .. } if started && completion.is_none() => {}
                    WorkerProcessEvent::Failed { .. } if completion.is_none() => {}
                    _ => {
                        break Err(RunError::Failed(JobError::new(
                            RuntimeErrorCode::WorkerProtocol,
                            "Worker events arrived in an invalid order",
                        )))
                    }
                }
                on_event(&event);
                match event {
                    WorkerProcessEvent::Started { .. } => {}
                    WorkerProcessEvent::Completed {
                        completion: completed,
                        ..
                    } => {
                        if let Err(error) = completed.validate_for(spec) {
                            break Err(RunError::Failed(error));
                        }
                        completion = Some(completed);
                    }
                    WorkerProcessEvent::Failed { error, .. } => break Err(RunError::Failed(error)),
                }
            }
            Ok(ProcessMessage::Event(Err(error))) => break Err(RunError::Failed(error)),
            Ok(ProcessMessage::OutputClosed) if completion.is_none() => {
                break Err(worker_failure(
                    "Worker process closed its output without a completion event",
                ))
            }
            Ok(ProcessMessage::OutputClosed) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) if completion.is_some() => {
                // Both pipes can close before the process exits. Limits must
                // still apply while waiting, without spinning on disconnection.
                thread::sleep(Duration::from_millis(25));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break Err(worker_failure("Worker process output stopped"))
            }
        }
    };
    // Even a successful root can leave a descendant holding stdout or files.
    // Stop the entire tree before joining pipe threads and returning ownership.
    match process.stop() {
        Ok(status) => {
            let written = writer.join();
            let read = reader.join();
            if result.is_ok() && (written.is_err() || read.is_err()) {
                result = Err(worker_failure(
                    "Worker pipe supervision thread stopped unexpectedly",
                ));
            }
            // Root exit is needed to stop descendants holding stdout open, but
            // it is not proof that the protocol ended at Completed. Joining the
            // reader first makes the remaining channel contents authoritative.
            if result.is_ok() {
                for message in receiver.try_iter() {
                    match message {
                        ProcessMessage::Event(Ok(_)) => {
                            result = Err(RunError::Failed(JobError::new(
                                RuntimeErrorCode::WorkerProtocol,
                                "Worker emitted an event after completion",
                            )));
                            break;
                        }
                        ProcessMessage::Event(Err(error)) => {
                            result = Err(RunError::Failed(error));
                            break;
                        }
                        ProcessMessage::InputWritten(Err(error)) => {
                            result = Err(worker_failure(format!(
                                "Could not write worker request: {error}"
                            )));
                            break;
                        }
                        ProcessMessage::InputWritten(Ok(())) | ProcessMessage::OutputClosed => {}
                    }
                }
            }
            if result.is_ok() && !status.success() {
                result = Err(worker_failure(format!(
                    "Worker process exited with {status}"
                )));
            }
        }
        Err(error) => {
            result = Err(worker_failure(format!(
                "Could not stop worker process tree: {error}"
            )))
        }
    }
    result
}
fn worker_process_path() -> Result<PathBuf, RunError> {
    let extension = if cfg!(windows) { ".exe" } else { "" };
    if let Ok(current) = std::env::current_exe() {
        if let Some(parent) = current.parent() {
            let sibling = parent.join(format!("squo-worker{extension}"));
            if sibling.is_file() {
                return Ok(sibling);
            }
            // Cargo integration test executables live one directory below binaries.
            if parent.file_name().is_some_and(|name| name == "deps") {
                if let Some(profile) = parent.parent() {
                    let worker = profile.join(format!("squo-worker{extension}"));
                    if worker.is_file() {
                        return Ok(worker);
                    }
                }
            }
            if !cfg!(debug_assertions) {
                return Ok(sibling);
            }
        }
    }
    #[cfg(debug_assertions)]
    {
        Ok(Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("target")
            .join("debug")
            .join(format!("squo-worker{extension}")))
    }

    #[cfg(not(debug_assertions))]
    {
        Err(worker_failure(
            "Could not locate the current executable. Supply the worker path explicitly.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use squo_core::ImageKind;

    #[test]
    fn protocol_failures_stay_distinct_from_codec_failures() {
        let old = parse_event(r#"{"event":"failed","protocolVersion":2,"message":"old wire"}"#)
            .unwrap_err();
        assert_eq!(old.code, RuntimeErrorCode::UnsupportedWorkerProtocol);
        assert_eq!(old.context.protocol_version, Some(2));
        assert_eq!(
            parse_event("not JSON").unwrap_err().code,
            RuntimeErrorCode::WorkerProtocol
        );
        let mut expected = JobError::new(ProcessingErrorCode::InvalidOption, "invalid quality");
        expected.context.option = Some("quality".into());
        expected.context.engine_id = Some("image-jpeg".into());
        let event = WorkerProcessEvent::Failed {
            protocol_version: WORKER_PROTOCOL_VERSION,
            error: expected.clone(),
        };
        let WorkerProcessEvent::Failed { error, .. } =
            parse_event(&serde_json::to_string(&event).unwrap()).unwrap()
        else {
            panic!("failure expected");
        };
        assert_eq!(error, expected);

        let retired_completion = serde_json::json!({
            "event": "completed",
            "protocolVersion": WORKER_PROTOCOL_VERSION,
            "completion": { "kind": "legacy", "result": {} }
        });
        assert_eq!(
            parse_event(&retired_completion.to_string())
                .unwrap_err()
                .code,
            RuntimeErrorCode::WorkerProtocol
        );
    }

    fn spec(directory: &Path) -> OptimizationSpec {
        OptimizationSpec::process(
            directory.join("input.png"),
            directory.join("stage.png"),
            squo_core::prepare(
                &squo_core::ProcessingRequest {
                    output_format: None,
                    configuration: Default::default(),
                },
                ImageKind::Png,
            )
            .unwrap(),
        )
    }

    #[test]
    fn missing_executable_fails_without_running_inline() {
        let directory = tempfile::tempdir().unwrap();
        let spec = spec(directory.path());
        fs::write(
            &spec.input_path,
            include_bytes!("../../../../fixtures/test.png"),
        )
        .unwrap();
        let mut started = false;
        let result = run_worker_process(
            &directory.path().join("missing-codec.exe"),
            &spec,
            &AtomicBool::new(false),
            &mut || started = true,
        );
        assert!(
            matches!(result, Err(RunError::Failed(error)) if error.message.contains("Could not start worker process"))
        );
        assert!(!started);
        assert!(!spec.output_path.exists());
    }

    #[test]
    fn completed_workers_cannot_hide_trailing_protocol_events_by_exiting() {
        let directory = tempfile::tempdir().unwrap();
        let spec = spec(directory.path()).with_timeout_ms(5_000);
        let started = serde_json::to_string(&WorkerProcessEvent::Started {
            protocol_version: WORKER_PROTOCOL_VERSION,
        })
        .unwrap();
        let completed = serde_json::to_string(&WorkerProcessEvent::Completed {
            protocol_version: WORKER_PROTOCOL_VERSION,
            completion: JobCompletion {
                output_format: ImageKind::Png,
                diagnostics: None,
            },
        })
        .unwrap();
        for trailing in [started.as_str(), completed.as_str(), "invalid JSON"] {
            #[cfg(windows)]
            let mut command = {
                let mut command = Command::new("powershell.exe");
                command.args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "[Console]::In.ReadToEnd() | Out-Null; [Console]::Out.Write($env:SQUO_EVENTS)",
                ]);
                command
            };
            #[cfg(unix)]
            let mut command = {
                let mut command = Command::new("sh");
                command.args(["-c", "cat >/dev/null; printf '%s' \"$SQUO_EVENTS\""]);
                command
            };
            command.env(
                "SQUO_EVENTS",
                format!("{started}\n{completed}\n{trailing}\n"),
            );
            let result = run_command(command, &spec, &AtomicBool::new(false), &mut |event| {
                if matches!(event, WorkerProcessEvent::Completed { .. }) {
                    // Model a scheduling delay while the root exits and the
                    // pipe reader queues bytes already written after Completed.
                    thread::sleep(Duration::from_millis(100));
                }
            });
            assert!(
                matches!(result, Err(RunError::Failed(error))
                if error.code == RuntimeErrorCode::WorkerProtocol),
                "trailing event was accepted: {trailing}"
            );
        }
    }

    #[test]
    fn failure_does_not_remove_another_owners_stage_after_validation() {
        let directory = tempfile::tempdir().unwrap();
        let spec = spec(directory.path()).with_timeout_ms(5_000);
        spec.validate().unwrap();
        fs::write(&spec.output_path, b"another owner's file").unwrap();
        let expected = JobError::new(RuntimeErrorCode::SourceChanged, "source changed");
        let event = serde_json::to_string(&WorkerProcessEvent::Failed {
            protocol_version: WORKER_PROTOCOL_VERSION,
            error: expected.clone(),
        })
        .unwrap();
        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("powershell.exe");
            command.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::In.ReadToEnd() | Out-Null; [Console]::Out.WriteLine($env:SQUO_EVENT)",
            ]);
            command
        };
        #[cfg(unix)]
        let mut command = {
            let mut command = Command::new("sh");
            command.args(["-c", "cat >/dev/null; printf '%s\\n' \"$SQUO_EVENT\""]);
            command
        };
        command.env("SQUO_EVENT", event);
        let result = run_command(command, &spec, &AtomicBool::new(false), &mut |_| {});
        assert!(matches!(result, Err(RunError::Failed(error)) if error == expected));
        assert_eq!(
            fs::read(&spec.output_path).unwrap(),
            b"another owner's file"
        );
    }

    #[cfg(windows)]
    mod tree_tests {
        use super::*;
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use std::time::Instant;
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};

        fn fixture(directory: &Path, mode: &str) -> Command {
            static EXECUTABLE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
            let executable = EXECUTABLE.get_or_init(|| {
                let profile = std::env::current_exe()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .to_path_buf();
                let executable = profile.join("squo-process-fixture.exe");
                let source =
                    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/process_fixture.rs");
                let output = Command::new("rustc")
                    .args(["--edition=2021", "--crate-name", "squo_process_fixture"])
                    .arg(source)
                    .arg("-o")
                    .arg(&executable)
                    .output()
                    .expect("start Rust fixture compiler");
                assert!(
                    output.status.success(),
                    "fixture compilation failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                executable
            });
            let mut command = Command::new(executable);
            for (name, file) in [
                ("SQUO_STAGE", "stage.png"),
                ("SQUO_PID_FILE", "leaf.pid"),
                ("SQUO_FINISH_FILE", "finish"),
            ] {
                command.env(name, directory.join(file));
            }
            command.env("SQUO_MODE", mode);
            command.env(
                "SQUO_STARTED",
                serde_json::to_string(&WorkerProcessEvent::Started {
                    protocol_version: WORKER_PROTOCOL_VERSION,
                })
                .unwrap(),
            );
            command.env(
                "SQUO_COMPLETED",
                serde_json::to_string(&WorkerProcessEvent::Completed {
                    protocol_version: WORKER_PROTOCOL_VERSION,
                    completion: crate::JobCompletion {
                        output_format: ImageKind::Png,
                        diagnostics: None,
                    },
                })
                .unwrap(),
            );
            command.env(
                "SQUO_FAILED",
                serde_json::to_string(&WorkerProcessEvent::Failed {
                    protocol_version: WORKER_PROTOCOL_VERSION,
                    error: native_error(),
                })
                .unwrap(),
            );
            command
        }

        fn native_error() -> JobError {
            let mut error =
                JobError::new(ProcessingErrorCode::EncodeFailed, "fixture codec failed");
            error.context.engine_id = Some("oxipng".into());
            error
        }

        fn leaf_handle(directory: &Path) -> OwnedHandle {
            let started = Instant::now();
            loop {
                if let Ok(text) = fs::read_to_string(directory.join("leaf.pid")) {
                    let process_id = text.trim_start_matches('\u{feff}').parse::<u32>().unwrap();
                    let handle = unsafe { OpenProcess(0x00100000, 0, process_id) };
                    assert!(!handle.is_null(), "fixture leaf must be live");
                    return unsafe { OwnedHandle::from_raw_handle(handle) };
                }
                assert!(
                    started.elapsed() < Duration::from_secs(8),
                    "fixture did not start"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }

        fn assert_stopped(leaf: OwnedHandle) {
            assert_eq!(
                unsafe { WaitForSingleObject(leaf.as_raw_handle(), 2_000) },
                0,
                "grandchild must terminate before the job result is returned"
            );
        }

        #[test]
        fn timeout_after_completion_stops_descendants_before_workspace_cleanup() {
            let directory = tempfile::tempdir().unwrap();
            let workspace = crate::workspace::JobWorkspace::create_in(directory.path()).unwrap();
            let spec = spec(workspace.path()).with_timeout_ms(5_000);
            let command = fixture(workspace.path(), "complete-hang");
            let (sender, receiver) = mpsc::channel();
            let output = spec.output_path.clone();
            let worker = thread::spawn(move || {
                let mut completed = false;
                let result = run_command(command, &spec, &AtomicBool::new(false), &mut |event| {
                    completed |= matches!(event, WorkerProcessEvent::Completed { .. });
                });
                sender.send((result, completed)).unwrap();
            });
            let leaf = leaf_handle(workspace.path());
            fs::write(workspace.path().join("finish"), b"go").unwrap();
            let (result, completed) = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
            worker.join().unwrap();
            assert!(
                completed,
                "deadline must cover the wait after a completion event"
            );
            let Err(RunError::Failed(error)) = result else {
                panic!("timeout expected");
            };
            assert_eq!(error.code, RuntimeErrorCode::TimedOut);
            assert_eq!(error.context.timeout_ms, Some(5_000));
            assert_stopped(leaf);
            assert!(output.exists());
            drop(workspace);
            assert!(!output.exists());
        }

        #[test]
        fn cancellation_before_started_unblocks_stdin_and_stops_descendants() {
            let directory = tempfile::tempdir().unwrap();
            let workspace = crate::workspace::JobWorkspace::create_in(directory.path()).unwrap();
            let mut spec = spec(workspace.path()).with_timeout_ms(10_000);
            spec.input_path = PathBuf::from("x".repeat(1_000_000)); // Exceeds pipe capacity.
            let output = spec.output_path.clone();
            let command = fixture(workspace.path(), "blocked-input");
            let cancel = Arc::new(AtomicBool::new(false));
            let token = cancel.clone();
            let (sender, receiver) = mpsc::channel();
            let worker = thread::spawn(move || {
                sender
                    .send(run_command(command, &spec, &token, &mut |_| {}))
                    .unwrap();
            });
            let leaf = leaf_handle(workspace.path());
            cancel.store(true, Ordering::Release);
            assert!(matches!(
                receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
                Err(RunError::Cancelled)
            ));
            worker.join().unwrap();
            assert_stopped(leaf);
            assert!(output.exists());
            drop(workspace);
            assert!(!output.exists());
        }

        #[test]
        fn successful_and_failed_roots_cannot_leave_descendants_or_hang_pipe_joins() {
            for mode in ["completed", "failed"] {
                let directory = tempfile::tempdir().unwrap();
                let workspace =
                    crate::workspace::JobWorkspace::create_in(directory.path()).unwrap();
                let spec = spec(workspace.path()).with_timeout_ms(10_000);
                let output = spec.output_path.clone();
                let command = fixture(workspace.path(), mode);
                let (sender, receiver) = mpsc::channel();
                let worker = thread::spawn(move || {
                    sender
                        .send(run_command(
                            command,
                            &spec,
                            &AtomicBool::new(false),
                            &mut |_| {},
                        ))
                        .unwrap();
                });
                let leaf = leaf_handle(workspace.path());
                fs::write(workspace.path().join("finish"), b"go").unwrap();
                let result = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
                worker.join().unwrap();
                assert_stopped(leaf);
                if mode == "completed" {
                    assert!(result.is_ok());
                } else {
                    assert!(
                        matches!(result, Err(RunError::Failed(error)) if error == native_error())
                    );
                }
                assert!(output.exists());
                drop(workspace);
                assert!(!output.exists());
            }
        }

        #[test]
        fn timeout_also_interrupts_a_worker_that_never_reads_its_request() {
            let directory = tempfile::tempdir().unwrap();
            let mut spec = spec(directory.path()).with_timeout_ms(100);
            spec.input_path = PathBuf::from("x".repeat(1_000_000));
            let mut command = Command::new("powershell.exe");
            command.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 60",
            ]);
            let started = Instant::now();
            let result = run_command(command, &spec, &AtomicBool::new(false), &mut |_| {});
            assert!(
                matches!(result, Err(RunError::Failed(error)) if error.code == RuntimeErrorCode::TimedOut)
            );
            assert!(started.elapsed() < Duration::from_secs(3));
        }

        #[test]
        fn cancellation_after_completion_stops_the_entire_tree_before_returning() {
            let directory = tempfile::tempdir().unwrap();
            let workspace = crate::workspace::JobWorkspace::create_in(directory.path()).unwrap();
            let spec = spec(workspace.path()).with_timeout_ms(10_000);
            let output = spec.output_path.clone();
            let command = fixture(workspace.path(), "complete-hang");
            let cancel = Arc::new(AtomicBool::new(false));
            let token = cancel.clone();
            let (sender, receiver) = mpsc::channel();
            let worker = thread::spawn(move || {
                let result = run_command(command, &spec, &token, &mut |event| {
                    if matches!(event, WorkerProcessEvent::Completed { .. }) {
                        token.store(true, Ordering::Release);
                    }
                });
                sender.send(result).unwrap();
            });
            let leaf = leaf_handle(workspace.path());
            fs::write(workspace.path().join("finish"), b"go").unwrap();
            assert!(matches!(
                receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
                Err(RunError::Cancelled)
            ));
            worker.join().unwrap();
            assert_stopped(leaf);
            assert!(output.exists());
            drop(workspace);
            assert!(!output.exists());
        }

        #[test]
        fn queued_time_does_not_consume_a_job_execution_timeout() {
            struct GateRunner {
                claimed: mpsc::Sender<()>,
                release: Mutex<mpsc::Receiver<()>>,
                events: PathBuf,
            }
            impl JobRunner for GateRunner {
                fn run(
                    &self,
                    spec: &OptimizationSpec,
                    cancel: &AtomicBool,
                    on_started: &mut dyn FnMut(),
                ) -> Result<JobCompletion, RunError> {
                    if spec.input_path.file_name() == Some(std::ffi::OsStr::new("gate")) {
                        self.claimed.send(()).unwrap();
                        self.release.lock().unwrap().recv().unwrap();
                        return Ok(crate::JobCompletion {
                            output_format: ImageKind::Png,
                            diagnostics: None,
                        });
                    }
                    let mut command = Command::new("cmd.exe");
                    command.args(["/D", "/C", "type"]).arg(&self.events);
                    run_command(command, spec, cancel, &mut |event| {
                        if matches!(event, WorkerProcessEvent::Started { .. }) {
                            on_started();
                        }
                    })
                }
            }
            let directory = tempfile::tempdir().unwrap();
            let events = directory.path().join("events.txt");
            let started = WorkerProcessEvent::Started {
                protocol_version: WORKER_PROTOCOL_VERSION,
            };
            let completed = WorkerProcessEvent::Completed {
                protocol_version: WORKER_PROTOCOL_VERSION,
                completion: crate::JobCompletion {
                    output_format: ImageKind::Png,
                    diagnostics: None,
                },
            };
            fs::write(
                &events,
                format!(
                    "{}\n{}\n",
                    serde_json::to_string(&started).unwrap(),
                    serde_json::to_string(&completed).unwrap()
                ),
            )
            .unwrap();
            let (claimed, claimed_rx) = mpsc::channel();
            let (release, release_rx) = mpsc::channel();
            let scheduler = OptimizationScheduler::with_runner(
                Arc::new(GateRunner {
                    claimed,
                    release: Mutex::new(release_rx),
                    events,
                }),
                1,
            )
            .unwrap();
            let mut gate = spec(directory.path());
            gate.input_path = directory.path().join("gate");
            gate.output_path = directory.path().join("gate-output");
            let first = scheduler
                .submit(0, gate, Arc::new(AtomicBool::new(false)))
                .unwrap();
            claimed_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let second = scheduler
                .submit(
                    0,
                    spec(directory.path()).with_timeout_ms(1_000),
                    Arc::new(AtomicBool::new(false)),
                )
                .unwrap();
            thread::sleep(Duration::from_millis(1_100));
            release.send(()).unwrap();
            first.wait().unwrap();
            second.wait().unwrap();
        }
    }
}
