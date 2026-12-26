# Squo CLI and core

Windows-first image processing and CLI tools, independent of Tauri and desktop assets. Other platforms have no support promise; JPEG XR is advertised only on Windows.

| Package                                       | Responsibility                                                             |
| --------------------------------------------- | -------------------------------------------------------------------------- |
| [squo-core](crates/squo-core/README.md)       | Configuration, codecs, transforms, validation, preview, and inspection.    |
| [squo-runtime](crates/squo-runtime/README.md) | Scheduler, worker process, transport, workspaces, and publication helpers. |
| `squo-cli`                                    | File discovery, presets, batch policy, and terminal output.                |

## Windows download

Extract the Windows x64 ZIP from Releases. Keep `squo.exe` beside
`squo-worker.exe`. Open PowerShell in the extracted folder and run:

```powershell
.\squo.exe --help
.\squo.exe 'C:\Pictures\photo.jpg'
```

Squo saves smaller copies beside the input files with a `.squo` suffix.

## Build

### Development checks

Run these commands from the workspace root. Rustup uses the toolchain and
components pinned in [rust-toolchain.toml](rust-toolchain.toml).

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --locked
cargo test --workspace --locked
cargo build --release --locked -p squo-cli -p squo-runtime
```

To run just the CLI help and version test during development, use

```powershell
cargo test --locked -p squo-cli --test cli help_and_version_are_terminal_only_commands -- --exact
```

### Release binaries

The release build writes both executables to `target/release/`.
Keep `squo.exe` and `squo-worker.exe` from the same revision together. `--worker PATH` overrides sibling discovery; debug builds can also find the workspace's debug worker.

For source installation, install both packages:

```powershell
cargo install --path crates/squo-runtime --bin squo-worker --locked
cargo install --path crates/squo-cli --locked
```

## Release notes

Use [Conventional Commits](https://www.conventionalcommits.org/) for commit
messages. Write a short user-facing subject for `feat:`, `fix:`, and `perf:`
changes. Mark breaking changes with `!` or a `BREAKING CHANGE:` footer.
Use `chore:` for routine maintenance.

Pushing a version tag such as `v0.1.0` triggers the Windows CLI release.
The tag must match the CLI version in [Cargo.toml](Cargo.toml). GitHub
Actions runs the checks, packages the ZIP, and uses Google's
[Release Please](https://github.com/googleapis/release-please) to generate
notes from commits since the previous version tag. The workflow publishes
the ZIP and notes together. Version bumps and tags remain manual.

## Secret checks

Install [Gitleaks](https://github.com/gitleaks/gitleaks) (CI uses 8.30.1).
From the workspace root, enable the native Git hooks once per clone.

```powershell
git config --local core.hooksPath .githooks
```

If Gitleaks is outside your `PATH`, set `squo.gitleaksPath` in local Git
config to the executable's absolute path. To block personal identifiers,
use `git config --local --add squo.privateMarker "your-identifier"` for each
identifier. Keep these values local.

- Before commit, Gitleaks scans the staged diff. Optional identifiers are
  checked against all staged filenames and tracked text in the index.
- Before push, the hooks scan the history reachable from each pushed tip
  and run `cargo fmt --all -- --check` once on the current working tree.
  Formatting checks leave files unchanged.
- GitHub Actions scans Git history independently with Gitleaks.

## Usage

```powershell
squo image.png photo.jpg
squo pictures                         # Immediate supported files
squo --recursive --jobs 2 pictures    # Includes subfolders
squo --preset lossless image.png
squo --config custom.toml --option quality=92 image.png
squo --output-format bmp --json image.png
squo --timeout-ms 5000 --json pictures
```

### Inputs and outputs

- Discovery preserves argument order, sorts directory entries, and deduplicates canonical paths.
- Directory links and junctions are skipped; explicit links are rejected. Folder inputs filter extensions; explicit regular files can have any extension. Content determines format.
- Discovery finishes before processing. This run's outputs cannot enter its batch; prior `.squo` files remain eligible on later runs.
- Outputs use numbered `.squo` sibling names with the actual output extension. Inputs and existing files are never overwritten.
- Same-format output is kept only when smaller, unless `--keep-larger` is set. Conversions are published regardless of size. The CLI verifies staged bytes before publication.

## Configuration

Use `--preset` (default: Balanced) or `--config` with a TOML `ProcessingRequest`. Copy a recipe from `crates/squo-cli/presets/<format>/<name>.toml` to customize it.

```toml
outputFormat = "jpeg"

[configuration]
schemaVersion = 1
engineId = "image-jpeg"
engineSchemaVersion = 1
metadataPolicy = "preserveSupported"

[configuration.options]
quality = 82
```

- `--option` overrides recipe/file values before core preparation.
- `--output-format` overrides the configured target; omission preserves input format.
- Each recipe selects an engine/schema pair. Incompatible engines are rejected.
- Core does not search for user configuration files. See the [configuration schema](crates/squo-core/schemas/README.md).

### Built-in presets

| Format           | Lossless       | Balanced              | Smallest              |
| ---------------- | -------------- | --------------------- | --------------------- |
| PNG              | Oxipng         | Oxipng effort 4       | Oxipng effort 6       |
| JPEG             | Original bytes | Quality 82            | Quality 70            |
| WebP / GIF / BMP | Original bytes | Image-library encoder | Image-library encoder |
| TIFF / JPEG XR   | Original bytes | Original bytes        | Original bytes        |

Preset names guarantee neither savings nor full preservation; see [adapter limits](crates/squo-core/src/processing/adapters/README.md). Bundled same-format recipes retain originals for animated/extension-bearing GIF, animated/metadata-bearing WebP, and V4/V5 BMP. Custom configurations and format conversions bypass this fallback.

## Jobs and failures

| Behavior       | Contract                                                                                                                                                            |
| -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Concurrency    | One worker by default; `--jobs` bounds admitted files, including completed stages awaiting verification/publication. Discovery still holds all input paths.         |
| Source changes | Preparation hashes the source with SHA-256; the worker checks the same buffer it processes.                                                                         |
| Results        | One terminal result per input; failures continue the batch. Parallel results can arrive in completion order.                                                        |
| Cancellation   | Windows console interrupts and Unix SIGINT/SIGTERM cancel active jobs and report unadmitted discovered files as cancelled.                                          |
| Timeout        | Positive `--timeout-ms` covers execution, excluding queue time. Errors retain `timed_out` and `context.timeoutMs`.                                                  |
| Output failure | Stop admission, cancel/reap workers, release stages, exit 1; report on stderr if available.                                                                         |
| Workspaces     | Leased temporary directories; per-job cleanup and bounded startup recovery.                                                                                         |
| Publication    | Write/sync a destination-local temporary file, then atomically expose a complete output on Windows. Collisions retry; interruption can leave `.squo-publish-*.tmp`. |

Each host owns its scheduler. Workers always stage successful candidates, including identical/larger output; the CLI owns size policy. See the [runtime guide](crates/squo-runtime/README.md) for queue ordering, process-tree teardown, protocol v6, and the test-only inline adapter.

### Output and exit codes

`--json` sends completed objects to stdout and structured failures to stderr, preserving code, message, and context. Usage errors remain plain text. No input prints usage.

| Code | Meaning                            |
| ---- | ---------------------------------- |
| 0    | Success                            |
| 1    | File, execution, or output failure |
| 2    | Invalid arguments                  |
| 130  | Cancelled                          |

## License

See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
