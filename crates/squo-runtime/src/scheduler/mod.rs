use crate::{JobError, RuntimeErrorCode};

use crate::{JobCompletion, OptimizationSpec, WorkerProcessEvent, WORKER_PROTOCOL_VERSION};
#[cfg(test)]
use squo_core::ProcessingErrorCode;
use std::cmp::Ordering as CompareOrdering;
use std::collections::BinaryHeap;
#[cfg(test)]
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, Weak};
use std::thread;
use std::time::Duration;

pub type OptimizationJobId = u64;

/// Each host owns its own queue and worker limit. Active jobs are not preempted.
#[derive(Debug, Clone)]
pub struct SchedulerConfig {
    pub worker_count: usize,
    /// Explicit worker location, or discovery beside the current executable.
    pub worker_path: Option<PathBuf>,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            worker_count: 1,
            worker_path: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum OptimizationEvent {
    Queued {
        job_id: OptimizationJobId,
        priority: i32,
    },
    Started {
        job_id: OptimizationJobId,
    },
    Completed {
        job_id: OptimizationJobId,
        completion: JobCompletion,
    },
    Failed {
        job_id: OptimizationJobId,
        error: JobError,
    },
    Cancelled {
        job_id: OptimizationJobId,
    },
}

pub struct ScheduledOptimization {
    job_id: OptimizationJobId,
    cancel: Arc<AtomicBool>,
    events: mpsc::Receiver<OptimizationEvent>,
    queue: Weak<Queue>,
}

impl ScheduledOptimization {
    pub fn job_id(&self) -> OptimizationJobId {
        self.job_id
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        self.cancel_pending();
    }

    fn cancel_pending(&self) {
        let Some(queue) = self.queue.upgrade() else {
            return;
        };
        let mut state = queue.state.lock().unwrap_or_else(|p| p.into_inner());
        state.pending.retain(|job| {
            if job.job_id != self.job_id {
                return true;
            }
            let _ = job.events.send(OptimizationEvent::Cancelled {
                job_id: self.job_id,
            });
            false
        });
    }

    /// Poll lifecycle events when a host manages several jobs together.
    pub fn try_recv(&self) -> Result<OptimizationEvent, mpsc::TryRecvError> {
        self.events.try_recv()
    }

    pub fn wait(self) -> Result<JobCompletion, JobError> {
        self.wait_with(|_| {})
    }

    pub fn wait_with(
        self,
        mut on_event: impl FnMut(&OptimizationEvent),
    ) -> Result<JobCompletion, JobError> {
        let mut started = false;
        let mut requested_pending_cancellation = false;
        loop {
            match self.events.recv_timeout(Duration::from_millis(25)) {
                Ok(event) => {
                    on_event(&event);
                    match event {
                        OptimizationEvent::Completed { completion, .. } => return Ok(completion),
                        OptimizationEvent::Failed { error, .. } => return Err(error),
                        OptimizationEvent::Cancelled { .. } => {
                            return Err(JobError::new(RuntimeErrorCode::Cancelled, "Cancelled"))
                        }
                        OptimizationEvent::Started { .. } => started = true,
                        OptimizationEvent::Queued { .. } => {}
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout)
                    if !started
                        && !requested_pending_cancellation
                        && self.cancel.load(Ordering::Acquire) =>
                {
                    // Remove an actually pending job immediately. Once claimed,
                    // wait for the runner to stop/reap its tree before returning.
                    self.cancel_pending();
                    requested_pending_cancellation = true;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(JobError::new(
                        RuntimeErrorCode::SchedulerUnavailable,
                        "Optimization scheduler stopped before the job completed",
                    ))
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct OptimizationScheduler {
    submission: Arc<Submission>,
}

struct SubmissionState {
    pending: BinaryHeap<QueuedOptimization>,
    next_id: OptimizationJobId,
    closed: bool,
}

struct Queue {
    state: Mutex<SubmissionState>,
    ready: Condvar,
}

struct Submission {
    queue: Arc<Queue>,
}

impl Drop for Submission {
    fn drop(&mut self) {
        let mut state = self.queue.state.lock().unwrap_or_else(|p| p.into_inner());
        state.closed = true;
        self.queue.ready.notify_all();
    }
}

impl OptimizationScheduler {
    pub fn new() -> Self {
        Self::with_config(SchedulerConfig::default()).expect("start default optimization scheduler")
    }

    pub fn with_config(config: SchedulerConfig) -> Result<Self, JobError> {
        if config.worker_count == 0 {
            return Err(JobError::new(
                RuntimeErrorCode::InvalidRequest,
                "Worker count must be greater than zero",
            ));
        }
        Self::with_runner(
            Arc::new(ProcessRunner {
                executable: config.worker_path,
            }),
            config.worker_count,
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn inline_for_test() -> Self {
        Self::with_runner(Arc::new(InlineRunner), 1).expect("start test scheduler")
    }

    fn with_runner(runner: Arc<dyn JobRunner>, workers: usize) -> Result<Self, JobError> {
        let queue = Arc::new(Queue {
            state: Mutex::new(SubmissionState {
                pending: BinaryHeap::new(),
                next_id: 1,
                closed: false,
            }),
            ready: Condvar::new(),
        });
        for _ in 0..workers {
            let worker_queue = queue.clone();
            let runner = runner.clone();
            if let Err(error) = thread::Builder::new()
                .name("squo-runtime-worker".into())
                .spawn(move || scheduler_loop(worker_queue, runner))
            {
                let mut state = queue.state.lock().unwrap_or_else(|p| p.into_inner());
                state.closed = true;
                queue.ready.notify_all();
                return Err(JobError::new(
                    RuntimeErrorCode::SchedulerUnavailable,
                    format!("Could not start scheduler worker: {error}"),
                ));
            }
        }
        Ok(Self {
            submission: Arc::new(Submission { queue }),
        })
    }

    /// Rejects invalid wire/configuration snapshots before emitting Queued.
    /// Core `prepare` must already have resolved all options; submission never
    /// chooses presets or fills missing defaults.
    pub fn submit(
        &self,
        priority: i32,
        spec: OptimizationSpec,
        cancel: Arc<AtomicBool>,
    ) -> Result<ScheduledOptimization, JobError> {
        spec.validate()?;
        let queue = &self.submission.queue;
        let mut submission = queue
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let job_id = submission.next_id;
        submission.next_id = submission.next_id.saturating_add(1);
        let (events, receiver) = mpsc::channel();
        let _ = events.send(OptimizationEvent::Queued { job_id, priority });
        submission.pending.push(QueuedOptimization {
            job_id,
            priority,
            spec,
            cancel: cancel.clone(),
            events,
        });
        queue.ready.notify_one();
        drop(submission);
        Ok(ScheduledOptimization {
            job_id,
            cancel,
            events: receiver,
            queue: Arc::downgrade(queue),
        })
    }
}

impl Default for OptimizationScheduler {
    fn default() -> Self {
        Self::new()
    }
}

struct QueuedOptimization {
    job_id: OptimizationJobId,
    priority: i32,
    spec: OptimizationSpec,
    cancel: Arc<AtomicBool>,
    events: mpsc::Sender<OptimizationEvent>,
}

impl PartialEq for QueuedOptimization {
    fn eq(&self, other: &Self) -> bool {
        self.job_id == other.job_id
    }
}

impl Eq for QueuedOptimization {}

impl PartialOrd for QueuedOptimization {
    fn partial_cmp(&self, other: &Self) -> Option<CompareOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for QueuedOptimization {
    fn cmp(&self, other: &Self) -> CompareOrdering {
        self.priority
            .cmp(&other.priority)
            .then_with(|| other.job_id.cmp(&self.job_id))
    }
}

fn scheduler_loop(queue: Arc<Queue>, runner: Arc<dyn JobRunner>) {
    loop {
        let job = {
            let mut state = queue.state.lock().unwrap_or_else(|p| p.into_inner());
            while state.pending.is_empty() && !state.closed {
                state = queue.ready.wait(state).unwrap_or_else(|p| p.into_inner());
            }
            match state.pending.pop() {
                Some(job) => job,
                None => return,
            }
        };
        if job.cancel.load(Ordering::Acquire) {
            let _ = job
                .events
                .send(OptimizationEvent::Cancelled { job_id: job.job_id });
            continue;
        }

        let events = job.events.clone();
        let mut started = || {
            let _ = events.send(OptimizationEvent::Started { job_id: job.job_id });
        };
        match runner.run(&job.spec, &job.cancel, &mut started) {
            Ok(completion) if !job.cancel.load(Ordering::Acquire) => {
                let _ = job.events.send(OptimizationEvent::Completed {
                    job_id: job.job_id,
                    completion,
                });
            }
            Ok(_) | Err(RunError::Cancelled) => {
                let _ = job
                    .events
                    .send(OptimizationEvent::Cancelled { job_id: job.job_id });
            }
            Err(RunError::Failed(error)) => {
                let _ = job.events.send(OptimizationEvent::Failed {
                    job_id: job.job_id,
                    error,
                });
            }
        }
    }
}

enum RunError {
    Cancelled,
    Failed(JobError),
}

trait JobRunner: Send + Sync {
    fn run(
        &self,
        spec: &OptimizationSpec,
        cancel: &AtomicBool,
        on_started: &mut dyn FnMut(),
    ) -> Result<JobCompletion, RunError>;
}

mod process;
mod process_tree;
use process::ProcessRunner;

#[cfg(any(test, feature = "test-support"))]
use crate::execute_spec;

#[cfg(any(test, feature = "test-support"))]
struct InlineRunner;

#[cfg(any(test, feature = "test-support"))]
impl JobRunner for InlineRunner {
    fn run(
        &self,
        spec: &OptimizationSpec,
        cancel: &AtomicBool,
        on_started: &mut dyn FnMut(),
    ) -> Result<JobCompletion, RunError> {
        if let Some(timeout_ms) = spec.timeout_ms {
            let mut error = JobError::new(RuntimeErrorCode::InvalidWorkerRequest,
                "Hard execution timeouts require the process runner; the inline test runner cannot interrupt codecs");
            error.context.timeout_ms = Some(timeout_ms);
            return Err(RunError::Failed(error));
        }
        on_started();
        if cancel.load(Ordering::Acquire) {
            return Err(RunError::Cancelled);
        }
        let completion = execute_spec(spec).map_err(RunError::Failed)?;
        if cancel.load(Ordering::Acquire) {
            return Err(RunError::Cancelled);
        }
        Ok(completion)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::JobCompletion;
    use squo_core::ImageKind;
    use std::sync::atomic::AtomicUsize;

    struct RecordingRunner {
        calls: AtomicUsize,
        order: Arc<Mutex<Vec<String>>>,
        started: mpsc::Sender<String>,
        release_first: Mutex<mpsc::Receiver<()>>,
    }

    impl JobRunner for RecordingRunner {
        fn run(
            &self,
            spec: &OptimizationSpec,
            cancel: &AtomicBool,
            on_started: &mut dyn FnMut(),
        ) -> Result<JobCompletion, RunError> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let name = spec
                .input_path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("unknown")
                .to_string();
            self.order.lock().unwrap().push(name.clone());
            on_started();
            let _ = self.started.send(name);
            if call == 0 {
                let _ = self.release_first.lock().unwrap().recv();
            }
            if cancel.load(Ordering::Acquire) {
                return Err(RunError::Cancelled);
            }
            Ok(JobCompletion {
                output_format: ImageKind::Png,
                diagnostics: None,
            })
        }
    }

    fn spec(name: &str) -> OptimizationSpec {
        OptimizationSpec::process(
            PathBuf::from(format!("{name}.png")),
            PathBuf::from(format!("{name}-out.png")),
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
    fn cancellation_at_runner_return_leaves_cleanup_to_the_workspace_owner() {
        struct CancellingRunner;
        impl JobRunner for CancellingRunner {
            fn run(
                &self,
                spec: &OptimizationSpec,
                cancel: &AtomicBool,
                _: &mut dyn FnMut(),
            ) -> Result<JobCompletion, RunError> {
                fs::write(&spec.output_path, b"candidate").unwrap();
                cancel.store(true, Ordering::Release);
                Ok(JobCompletion {
                    output_format: ImageKind::Png,
                    diagnostics: None,
                })
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let workspace = crate::workspace::JobWorkspace::create_in(directory.path()).unwrap();
        let mut spec = spec("cancel-at-return");
        let output = workspace.path().join("stage.png");
        spec.output_path = output.clone();
        let scheduler = OptimizationScheduler::with_runner(Arc::new(CancellingRunner), 1).unwrap();
        let job = scheduler
            .submit(0, spec, Arc::new(AtomicBool::new(false)))
            .unwrap();
        assert_eq!(job.wait().unwrap_err().code, RuntimeErrorCode::Cancelled);
        assert!(output.exists());
        drop(workspace);
        assert!(!output.exists());
    }

    #[test]
    fn higher_priority_runs_first_and_equal_priority_is_fifo() {
        let (started, started_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let order = Arc::new(Mutex::new(Vec::new()));
        let scheduler = OptimizationScheduler::with_runner(
            Arc::new(RecordingRunner {
                calls: AtomicUsize::new(0),
                order: order.clone(),
                started,
                release_first: Mutex::new(release_rx),
            }),
            1,
        )
        .unwrap();

        let first = scheduler
            .submit(100, spec("first"), Arc::new(AtomicBool::new(false)))
            .unwrap();
        assert_eq!(started_rx.recv().unwrap(), "first");
        let low_one = scheduler
            .submit(100, spec("low-one"), Arc::new(AtomicBool::new(false)))
            .unwrap();
        let low_two = scheduler
            .submit(100, spec("low-two"), Arc::new(AtomicBool::new(false)))
            .unwrap();
        let high = scheduler
            .submit(500, spec("high"), Arc::new(AtomicBool::new(false)))
            .unwrap();
        release.send(()).unwrap();

        first.wait().unwrap();
        high.wait().unwrap();
        low_one.wait().unwrap();
        low_two.wait().unwrap();
        assert_eq!(
            *order.lock().unwrap(),
            vec!["first", "high", "low-one", "low-two"]
        );
    }

    #[test]
    fn cancelling_queued_work_returns_without_waiting_for_the_active_job() {
        let (started, started_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let scheduler = OptimizationScheduler::with_runner(
            Arc::new(RecordingRunner {
                calls: AtomicUsize::new(0),
                order: Arc::new(Mutex::new(Vec::new())),
                started,
                release_first: Mutex::new(release_rx),
            }),
            1,
        )
        .unwrap();
        let first = scheduler
            .submit(100, spec("first"), Arc::new(AtomicBool::new(false)))
            .unwrap();
        assert_eq!(started_rx.recv().unwrap(), "first");
        let cancel = Arc::new(AtomicBool::new(false));
        let queued = scheduler
            .submit(100, spec("queued"), cancel.clone())
            .unwrap();

        cancel.store(true, Ordering::Release);
        let started_at = std::time::Instant::now();
        assert_eq!(queued.wait().unwrap_err().code, RuntimeErrorCode::Cancelled);
        assert!(started_at.elapsed() < Duration::from_secs(1));

        release.send(()).unwrap();
        first.wait().unwrap();
    }

    #[test]
    fn cancellation_before_started_waits_for_an_already_claimed_runner() {
        struct ClaimRunner {
            claimed: mpsc::Sender<()>,
            release: Mutex<mpsc::Receiver<()>>,
        }
        impl JobRunner for ClaimRunner {
            fn run(
                &self,
                _: &OptimizationSpec,
                _: &AtomicBool,
                _: &mut dyn FnMut(),
            ) -> Result<JobCompletion, RunError> {
                self.claimed.send(()).unwrap();
                self.release.lock().unwrap().recv().unwrap();
                Err(RunError::Cancelled)
            }
        }
        let (claimed, claimed_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let scheduler = OptimizationScheduler::with_runner(
            Arc::new(ClaimRunner {
                claimed,
                release: Mutex::new(release_rx),
            }),
            1,
        )
        .unwrap();
        let job = scheduler
            .submit(0, spec("claimed"), Arc::new(AtomicBool::new(false)))
            .unwrap();
        claimed_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        job.cancel();
        let (result, received) = mpsc::channel();
        let waiter = thread::spawn(move || result.send(job.wait()).unwrap());
        assert!(matches!(
            received.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        release.send(()).unwrap();
        assert_eq!(
            received
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap_err()
                .code,
            RuntimeErrorCode::Cancelled
        );
        waiter.join().unwrap();
    }

    struct BlockingRunner {
        active: AtomicUsize,
        peak: AtomicUsize,
        started: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl JobRunner for BlockingRunner {
        fn run(
            &self,
            spec: &OptimizationSpec,
            cancel: &AtomicBool,
            on_started: &mut dyn FnMut(),
        ) -> Result<JobCompletion, RunError> {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(active, Ordering::SeqCst);
            on_started();
            self.started.send(()).unwrap();
            self.release.lock().unwrap().recv().unwrap();
            self.active.fetch_sub(1, Ordering::SeqCst);
            if cancel.load(Ordering::Acquire) {
                return Err(RunError::Cancelled);
            }
            if spec.input_path == Path::new("bad.png") {
                return Err(RunError::Failed(JobError::new(
                    RuntimeErrorCode::WorkerProcess,
                    "worker crashed",
                )));
            }
            Ok(JobCompletion {
                output_format: ImageKind::Png,
                diagnostics: None,
            })
        }
    }

    #[test]
    fn bounded_pool_fills_capacity_and_continues_after_failure() {
        let (started, starts) = mpsc::channel();
        let (release, releases) = mpsc::channel();
        let runner = Arc::new(BlockingRunner {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            started,
            release: Mutex::new(releases),
        });
        let scheduler = OptimizationScheduler::with_runner(runner.clone(), 2).unwrap();
        let jobs: Vec<_> = ["bad", "good", "next"]
            .into_iter()
            .map(|name| {
                scheduler
                    .submit(0, spec(name), Arc::new(AtomicBool::new(false)))
                    .unwrap()
            })
            .collect();
        starts.recv_timeout(Duration::from_secs(5)).unwrap();
        starts.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(
            starts.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(runner.peak.load(Ordering::SeqCst), 2);
        for _ in 0..3 {
            release.send(()).unwrap();
        }
        let mut jobs = jobs.into_iter();
        assert_eq!(
            jobs.next().unwrap().wait().unwrap_err().code,
            RuntimeErrorCode::WorkerProcess
        );
        assert!(jobs.all(|job| job.wait().is_ok()));
        assert_eq!(runner.peak.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn rejects_zero_worker_capacity() {
        let error = OptimizationScheduler::with_config(SchedulerConfig {
            worker_count: 0,
            worker_path: None,
        })
        .err()
        .expect("zero worker capacity must be rejected");
        assert_eq!(error.code, RuntimeErrorCode::InvalidRequest);
    }

    #[test]
    fn invalid_snapshots_never_enter_the_queue_or_consume_a_job_id() {
        let scheduler = OptimizationScheduler::inline_for_test();
        let prepared = squo_core::prepare(
            &squo_core::ProcessingRequest {
                output_format: None,
                configuration: Default::default(),
            },
            ImageKind::Png,
        )
        .unwrap();
        let mut value = serde_json::to_value(OptimizationSpec::process(
            "missing.png".into(),
            "unused-stage".into(),
            prepared,
        ))
        .unwrap();
        value["prepared"]["configuration"]["options"]["unknown"] = serde_json::json!(true);
        let spec: OptimizationSpec = serde_json::from_value(value).unwrap();
        let error = scheduler
            .submit(0, spec, Arc::new(AtomicBool::new(false)))
            .err()
            .unwrap();
        assert_eq!(error.code, ProcessingErrorCode::UnknownOption);
        assert_eq!(error.context.engine_id.as_deref(), Some("oxipng"));
        assert_eq!(error.context.option.as_deref(), Some("unknown"));
        let state = scheduler.submission.queue.state.lock().unwrap();
        assert!(state.pending.is_empty());
        assert_eq!(state.next_id, 1);
    }

    #[test]
    fn native_errors_are_identical_in_terminal_events_and_wait_results() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("bad.png");
        let bytes = b"\x89PNG\r\n\x1a\ncorrupt";
        fs::write(&input, bytes).unwrap();
        let prepared = squo_core::prepare(
            &squo_core::ProcessingRequest {
                output_format: None,
                configuration: Default::default(),
            },
            ImageKind::Png,
        )
        .unwrap();
        let expected = squo_core::process_prepared(bytes, &prepared).unwrap_err();
        let spec = OptimizationSpec::process(input, directory.path().join("stage"), prepared);
        let scheduler = OptimizationScheduler::inline_for_test();
        let mut terminal = None;
        let actual = scheduler
            .submit(0, spec, Arc::new(AtomicBool::new(false)))
            .unwrap()
            .wait_with(|event| {
                if let OptimizationEvent::Failed { error, .. } = event {
                    terminal = Some(error.clone());
                }
            })
            .unwrap_err();
        assert_eq!(actual, JobError::from(expected.clone()));
        assert_eq!(terminal, Some(JobError::from(expected)));
    }
}
