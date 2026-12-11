# Squo runtime

Scheduler, process supervision, staging, and the `squo-worker` executable. Processing contracts and engine validation live in `squo-core`.

## Quick start

```rust,no_run
use squo_core::{detect_format, prepare, ProcessingRequest};
use squo_runtime::{content_hash, OptimizationScheduler, OptimizationSpec};
use squo_runtime::workspace::JobWorkspace;
use std::sync::{Arc, atomic::AtomicBool};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let input = std::fs::read("image.png")?;
let request = ProcessingRequest::from_toml("[configuration]\nschemaVersion = 1")?;
let prepared = prepare(&request, detect_format(&input)?)?;
let workspace = JobWorkspace::create()?;
let stage = workspace.path().join("candidate.png");
let spec = OptimizationSpec::process("image.png".into(), stage.clone(), prepared)
    .with_expected_content_hash(content_hash(&input))
    .with_workspace_lease(workspace.lease_path())
    .with_timeout_ms(5_000);
let scheduler = OptimizationScheduler::new();
let completion = scheduler.submit(0, spec, Arc::new(AtomicBool::new(false)))?.wait()?;
// Read and verify stage, apply host acceptance policy, then publish if appropriate.
# let _ = completion;
# Ok(())
# }
```

## Responsibilities

| Module        | Owns                                                                                 |
| ------------- | ------------------------------------------------------------------------------------ |
| `protocol`    | Job envelope, completion, and worker events.                                         |
| `scheduler`   | Queue ordering and bounded worker process trees.                                     |
| `worker`      | Execution-time input/hash checks, processing, and fresh staging.                     |
| `workspace`   | Private leased directories and abandoned-job recovery.                               |
| `publication` | Complete sibling copies without overwriting existing names.                          |
| Host          | Presets, fallback engines, preservation checks, size policy, naming, and acceptance. |

## Protocol v6

1. Send one JSON job and close stdin.
2. The worker validates it, emits `started`, then one terminal `completed` or `failed` event.
3. Success creates a fresh stage, even for identical/larger output; staging never overwrites.
4. The host verifies, accepts/discards, and publishes before releasing the workspace.

```json
{ "event": "completed", "protocolVersion": 6, "completion": { "outputFormat": "png" } }
```

- Fields: `protocolVersion`, `inputPath`, `outputPath`, `prepared`, optional `pipeline`, `controls`, and optional hash/lease/deadline fields.
- The pipeline composes raster transforms with a prepared adapter. Hosts explicitly choose checks such as transparent-to-JPEG rejection.
- `JobError` preserves core codes, messages, contexts, and diagnostics through events, waits, and presentation. Execution errors use runtime codes.
- No operation tags, completion-kind wrappers, or historical adapters. Unsupported protocol/configuration versions are rejected; distribute worker and host from the same revision.

## Scheduling and shutdown

| Rule              | Behavior                                                                                                                                                                                         |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Ordering          | Higher priority first; equal priorities FIFO; no preemption.                                                                                                                                     |
| Capacity          | Fixed worker count per scheduler; pending queue is in memory and unbounded. Each host owns an instance.                                                                                          |
| Scheduler drop    | Last handle closes submissions and drains submitted jobs. Hosts must cancel tokens and await terminal results before releasing stages.                                                           |
| Deadline          | Positive `timeoutMs` starts at dispatch, excludes queue time, and covers startup, pipes, processing, and exit. No default deadline; native codec limits are advisory and separate.               |
| Process isolation | Windows: suspended launch into a private kill-on-close Job Object, then resume. Unix: private process group.                                                                                     |
| Teardown          | Cancellation, timeout, failure, and root exit stop descendants before pipe joins and completion. Buffered stdout is checked after joins, rejecting duplicate, malformed, or out-of-order events. |

Production uses disposable processes. The `test-support` inline scheduler is for host tests and cannot enforce hard deadlines. Scheduler failures never remove caller-owned staging paths.

## Workspaces and publication

- Parent and worker share lease locks. Recovery removes at most 64 established abandoned directories per pass, skipping live/uncertain entries without an age threshold.
- Destination-local workspaces support atomic host publication. Cleanup is best effort and never replaces successful processing.
- Publication writes and syncs a destination-local stage, then exposes a complete sibling atomically on Windows. Collisions reuse the stage; returned failures clean it up.
- Interruption can leave a temporary stage, never a partial final image.
