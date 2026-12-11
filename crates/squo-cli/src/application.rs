use crate::{configuration, discovery};
use squo_runtime::write_unique_sibling;
use squo_runtime::{JobError, RuntimeErrorCode};

use crate::args::RunOptions;
use squo_core::{detect_format, validate_output_bytes, ImageKind, ProcessingErrorCode};
use squo_runtime::workspace::{cleanup_abandoned, default_root, JobWorkspace};
use squo_runtime::{content_hash, JobCompletion, OptimizationSpec};
use squo_runtime::{
    OptimizationEvent, OptimizationScheduler, ScheduledOptimization, SchedulerConfig,
};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchStatus {
    Success,
    Failed,
    Cancelled,
}

#[derive(Debug)]
pub struct FileOutcome {
    pub path: PathBuf,
    pub output_path: Option<PathBuf>,
    pub output_format: ImageKind,
    pub input_bytes: usize,
    pub output_bytes: usize,
    pub diagnostics: Option<Vec<squo_core::CodecDiagnostic>>,
}

pub enum BatchEvent<'a> {
    Empty,
    Failed {
        path: Option<&'a Path>,
        error: &'a JobError,
    },
    Completed(&'a FileOutcome),
}

static CANCELLED: AtomicBool = AtomicBool::new(false);

struct PendingFile {
    _workspace: JobWorkspace,
    path: PathBuf,
    stage: PathBuf,
    input_format: ImageKind,
    output_format: ImageKind,
    original_size: usize,
    job: ScheduledOptimization,
}

struct ActiveBatch {
    pending: Vec<PendingFile>,
    cancel: Arc<AtomicBool>,
}

impl ActiveBatch {
    fn sync_cancellation(&self, requested: &AtomicBool) {
        if requested.load(Ordering::Acquire) {
            self.cancel.store(true, Ordering::Release);
        }
    }
}

impl Drop for ActiveBatch {
    fn drop(&mut self) {
        // Early output errors and unwinding obey the same ownership contract as
        // Ctrl+C: reap every admitted job before releasing its workspace.
        self.cancel.store(true, Ordering::Release);
        for file in self.pending.drain(..) {
            let PendingFile {
                job, _workspace, ..
            } = file;
            job.cancel();
            let _ = job.wait();
            drop(_workspace);
        }
    }
}

fn file_error(path: &Path, error: std::io::Error) -> JobError {
    let mut failure = JobError::new(ProcessingErrorCode::Io, error.to_string());
    failure.context.path = Some(path.to_path_buf());
    failure
}

pub fn run(
    settings: &RunOptions,
    emit: &mut impl FnMut(BatchEvent<'_>) -> io::Result<()>,
) -> io::Result<BatchStatus> {
    if let Err(message) = install_cancellation_handler() {
        emit(BatchEvent::Failed {
            path: None,
            error: &JobError::new(ProcessingErrorCode::Io, message),
        })?;
        return Ok(BatchStatus::Failed);
    }
    run_with_cancellation(settings, &CANCELLED, emit)
}

fn run_with_cancellation(
    settings: &RunOptions,
    cancelled: &AtomicBool,
    emit: &mut impl FnMut(BatchEvent<'_>) -> io::Result<()>,
) -> io::Result<BatchStatus> {
    let _ = cleanup_abandoned(&default_root());
    let supplied = match settings
        .config
        .as_deref()
        .map(configuration::load)
        .transpose()
    {
        Ok(request) => request,
        Err(error) => {
            emit(BatchEvent::Failed {
                path: settings.config.as_deref(),
                error: &error,
            })?;
            return Ok(BatchStatus::Failed);
        }
    };
    let discovery = discovery::discover(&settings.paths, settings.recursive, cancelled);
    let mut failed = !discovery.errors.is_empty();
    for (path, error) in discovery.errors {
        emit(BatchEvent::Failed {
            path: Some(&path),
            error: &JobError::new(ProcessingErrorCode::Io, error),
        })?;
    }
    if cancelled.load(Ordering::Acquire) {
        for path in discovery.files {
            emit(BatchEvent::Failed {
                path: Some(&path),
                error: &cancelled_error(&path),
            })?;
        }
        return Ok(BatchStatus::Cancelled);
    }
    if discovery.files.is_empty() {
        if !failed {
            emit(BatchEvent::Empty)?;
        }
        return Ok(if failed {
            BatchStatus::Failed
        } else {
            BatchStatus::Success
        });
    }
    let scheduler = match OptimizationScheduler::with_config(SchedulerConfig {
        worker_count: settings.jobs,
        worker_path: settings.worker.clone(),
    }) {
        Ok(scheduler) => scheduler,
        Err(error) => {
            emit(BatchEvent::Failed {
                path: None,
                error: &error,
            })?;
            return Ok(BatchStatus::Failed);
        }
    };
    let mut batch = ActiveBatch {
        cancel: Arc::new(AtomicBool::new(false)),
        pending: Vec::new(),
    };
    let mut files = discovery.files.into_iter();
    // Admission owns a slot until verification/publication and workspace cleanup
    // finish, not merely until the worker exits. This bounds retained stages too.
    while !batch.pending.is_empty() || files.len() > 0 {
        batch.sync_cancellation(cancelled);
        while batch.pending.len() < settings.jobs && !batch.cancel.load(Ordering::Acquire) {
            batch.sync_cancellation(cancelled);
            if batch.cancel.load(Ordering::Acquire) {
                break;
            }
            let Some(path) = files.next() else {
                break;
            };
            match submit_file(
                &path,
                settings,
                supplied.as_ref(),
                &scheduler,
                &batch.cancel,
            ) {
                Ok(file) => batch.pending.push(file),
                Err(error) => {
                    failed = true;
                    emit(BatchEvent::Failed {
                        path: Some(&path),
                        error: &error,
                    })?;
                }
            }
        }
        if batch.pending.is_empty() {
            break;
        }
        let mut progressed = false;
        let mut index = 0;
        while index < batch.pending.len() {
            batch.sync_cancellation(cancelled);
            let completion = match poll_job(&batch.pending[index].job) {
                Ok(None) => {
                    index += 1;
                    continue;
                }
                Ok(Some(completion)) => Ok(completion),
                Err(error) => Err(error),
            };
            progressed = true;
            // A terminal event transfers stage ownership back to this host.
            // Removing the file here is safe even if emitting its result fails.
            let file = batch.pending.remove(index);
            let result = completion.and_then(|completion| {
                if batch.cancel.load(Ordering::Acquire) {
                    Err(cancelled_error(&file.path))
                } else {
                    finish(&file, completion, settings)
                }
            });
            match result {
                Ok(ref outcome) => emit(BatchEvent::Completed(outcome))?,
                Err(ref error) => {
                    failed = true;
                    emit(BatchEvent::Failed {
                        path: Some(&file.path),
                        error,
                    })?;
                }
            }
        }
        if !progressed && !batch.pending.is_empty() {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    Ok(
        if batch.cancel.load(Ordering::Acquire) || cancelled.load(Ordering::Acquire) {
            for path in files {
                emit(BatchEvent::Failed {
                    path: Some(&path),
                    error: &cancelled_error(&path),
                })?;
            }
            BatchStatus::Cancelled
        } else if failed {
            BatchStatus::Failed
        } else {
            BatchStatus::Success
        },
    )
}

fn cancelled_error(path: &Path) -> JobError {
    let mut error = JobError::new(RuntimeErrorCode::Cancelled, "Cancelled");
    error.context.path = Some(path.to_path_buf());
    error
}

fn poll_job(job: &ScheduledOptimization) -> Result<Option<JobCompletion>, JobError> {
    loop {
        match job.try_recv() {
            Ok(OptimizationEvent::Completed { completion, .. }) => return Ok(Some(completion)),
            Ok(OptimizationEvent::Failed { error, .. }) => return Err(error),
            Ok(OptimizationEvent::Cancelled { .. }) => {
                return Err(JobError::new(RuntimeErrorCode::Cancelled, "Cancelled"))
            }
            Ok(_) => {}
            Err(mpsc::TryRecvError::Empty) => return Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err(JobError::new(
                    RuntimeErrorCode::SchedulerUnavailable,
                    "Optimization scheduler stopped",
                ))
            }
        }
    }
}

fn submit_file(
    path: &Path,
    settings: &RunOptions,
    supplied: Option<&squo_core::ProcessingRequest>,
    scheduler: &OptimizationScheduler,
    cancel: &Arc<AtomicBool>,
) -> Result<PendingFile, JobError> {
    let input = fs::read(path).map_err(|error| file_error(path, error))?;
    let input_format = detect_format(&input)?;
    let mut request = match supplied {
        Some(request) => request.clone(),
        None => configuration::preset_request(
            settings.preset.unwrap_or_default(),
            input_format,
            settings.output_format,
        )?,
    };
    configuration::apply(&mut request, settings.output_format, &settings.options);
    let output_format = request.output_format.unwrap_or(input_format);
    let prepared =
        configuration::prepare_for_input(&request, input_format, &input, supplied.is_none())?;
    let workspace = JobWorkspace::create().map_err(|error| file_error(&default_root(), error))?;
    let stage = workspace
        .path()
        .join(format!("output.{}", output_format.extension()));
    let mut spec = OptimizationSpec::process(path.to_path_buf(), stage.clone(), prepared)
        .with_expected_content_hash(content_hash(&input))
        .with_workspace_lease(workspace.lease_path());
    if let Some(timeout_ms) = settings.timeout_ms {
        spec = spec.with_timeout_ms(timeout_ms);
    }
    let job = scheduler.submit(0, spec, cancel.clone())?;
    Ok(PendingFile {
        _workspace: workspace,
        path: path.to_path_buf(),
        stage,
        input_format,
        output_format,
        original_size: input.len(),
        job,
    })
}

fn finish(
    file: &PendingFile,
    completion: JobCompletion,
    settings: &RunOptions,
) -> Result<FileOutcome, JobError> {
    let result = completion;
    if result.output_format != file.output_format {
        return Err(JobError::new(
            RuntimeErrorCode::WorkerProtocol,
            "Worker reported an unexpected output format",
        ));
    }
    let bytes = fs::read(&file.stage).map_err(|error| file_error(&file.stage, error))?;
    // Publication verification is CLI policy; the core and worker do not
    // inspect or decode output solely to construct a report.
    validate_output_bytes(&bytes, result.output_format)?;
    let keep = settings.keep_larger
        || file.input_format != file.output_format
        || bytes.len() < file.original_size;
    let output = if keep {
        Some(publish(&file.path, file.output_format, &bytes)?)
    } else {
        None
    };
    Ok(FileOutcome {
        path: file.path.clone(),
        output_path: output,
        output_format: result.output_format,
        input_bytes: file.original_size,
        output_bytes: bytes.len(),
        diagnostics: result.diagnostics,
    })
}

fn publish(input: &Path, output_format: ImageKind, bytes: &[u8]) -> Result<PathBuf, JobError> {
    let naming_path = if squo_core::detect_path_kind(input) == Some(output_format) {
        input.to_path_buf()
    } else {
        input.with_extension(output_format.extension())
    };
    write_unique_sibling(&naming_path, ".squo", bytes).map_err(|error| file_error(input, error))
}

#[cfg(windows)]
fn install_cancellation_handler() -> Result<(), String> {
    use windows_sys::Win32::System::Console::{
        SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT,
    };
    unsafe extern "system" fn handler(event: u32) -> i32 {
        if event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT {
            CANCELLED.store(true, Ordering::Release);
            1
        } else {
            0
        }
    }
    if unsafe { SetConsoleCtrlHandler(Some(handler), 1) } == 0 {
        Err(format!(
            "Could not install cancellation handler: {}",
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}
#[cfg(unix)]
fn install_cancellation_handler() -> Result<(), String> {
    extern "C" fn handler(_: libc::c_int) {
        CANCELLED.store(true, Ordering::Release);
    }
    // The handler only stores a lock-free atomic flag. The ordinary CLI loop
    // cancels queued/active jobs and waits for scheduler process-tree teardown.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = handler as *const () as usize;
    if unsafe { libc::sigemptyset(&mut action.sa_mask) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    for signal in [libc::SIGINT, libc::SIGTERM] {
        if unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) } != 0 {
            return Err(format!(
                "Could not install cancellation handler: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

#[cfg(not(any(windows, unix)))]
fn install_cancellation_handler() -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_reports_every_discovered_file_without_admitting_the_rest() {
        let directory = tempfile::tempdir().unwrap();
        let bytes = include_bytes!("../../../fixtures/test.png");
        let paths: Vec<_> = (0..6)
            .map(|index| directory.path().join(format!("image-{index}.png")))
            .collect();
        for path in &paths {
            fs::write(path, bytes).unwrap();
        }
        let profile = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let settings = RunOptions {
            paths: paths.clone(),
            jobs: 2,
            keep_larger: true,
            preset: Some(configuration::Preset::Lossless),
            worker: Some(profile.join(format!("squo-worker{}", std::env::consts::EXE_SUFFIX))),
            ..Default::default()
        };
        let cancelled = AtomicBool::new(false);
        let mut records = Vec::new();
        let status = run_with_cancellation(&settings, &cancelled, &mut |event| {
            match event {
                BatchEvent::Completed(outcome) => {
                    records.push((outcome.path.clone(), true));
                    cancelled.store(true, Ordering::Release);
                }
                BatchEvent::Failed { path, error } => {
                    assert_eq!(error.code, RuntimeErrorCode::Cancelled);
                    records.push((path.unwrap().to_path_buf(), false));
                }
                BatchEvent::Empty => panic!("batch is not empty"),
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(status, BatchStatus::Cancelled);
        assert_eq!(records.len(), paths.len());
        assert_eq!(
            records.iter().filter(|(_, completed)| *completed).count(),
            1
        );
        let mut reported: Vec<_> = records.into_iter().map(|(path, _)| path).collect();
        reported.sort();
        assert_eq!(reported, paths);
        for path in &paths {
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
        assert_eq!(
            fs::read_dir(directory.path()).unwrap().count(),
            paths.len() + 1
        );
    }
}
