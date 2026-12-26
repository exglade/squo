# Squo CLI

Optimize or convert images from PowerShell. Squo writes copies beside the
originals and never overwrites an existing file.

## Quick start

Extract the Windows x64 ZIP. Keep `squo.exe` and `squo-worker.exe` from the
same release together. Open PowerShell in the extracted folder, then replace
the example path with the path to your image.

```powershell
.\squo.exe --version
.\squo.exe 'C:\Pictures\photo.jpg'
```

Look for `photo.squo.jpg` beside `photo.jpg`. If the result is no smaller,
Squo prints `kept original` and skips writing a copy. Use `--keep-larger`
to keep the result anyway.

## Options

```text
squo [OPTIONS] [PATH ...]
```

With no paths, Squo prints help. Use `--` before a filename that starts
with a hyphen. The examples below assume the images are in the current folder.

| Option | Effect |
| --- | --- |
| `--preset NAME` | Choose `lossless`, `balanced` (default) or `smallest`. |
| `--config PATH` | Load a TOML recipe instead of a preset. |
| `--output-format ID` | Override the target format. Without a target, keep the input format. |
| `--option NAME=VALUE` | Override an engine setting. Repeat for multiple settings. |
| `--keep-larger` | Save same-format results even at equal or greater size. |
| `-r`, `--recursive` | Include subfolders. |
| `-j N`, `--jobs N` | Run up to `N` jobs at once. The default is one. |
| `--timeout-ms N` | Limit each job to a positive number of milliseconds after dispatch. |
| `--worker PATH` | Override the worker executable found beside the CLI. |
| `--json` | Write one JSON object per result. |
| `-h`, `--help` | Show help and exit. |
| `-V`, `--version` | Show the version and exit. |

## Files and folders

```powershell
.\squo.exe photo.jpg banner.png
.\squo.exe --recursive --jobs 2 pictures
```

Folders include only their immediate files unless you pass `--recursive`.
Squo recognizes `.png`, `.jpg`, `.jpeg`, `.webp`, `.gif`, `.bmp`, `.tif` and
`.tiff`, plus `.jxr`, `.wdp` and `.hdp` on Windows. Explicit files can have
any extension. The file contents determine the actual format.

Squo visits arguments in order, sorts each directory and processes each
canonical path once. It skips links and junctions during discovery and
rejects them as explicit inputs. Discovery finishes before processing begins.
A later folder run can pick up `.squo` files left by earlier runs.

## Conversion and output names

```powershell
.\squo.exe --output-format webp photo.jpg
.\squo.exe --output-format jpeg --option quality=90 banner.png
```

For conversions, choose `png`, `jpeg`, `webp`, `gif` or `bmp` with the
default preset. The `tiff` and `jpeg-xr` recipes only retain matching
input bytes. Conversion can discard animation, additional pages, transparency
or metadata. Check the result before sharing it.

Squo saves conversions even when they are larger. The extension reflects
the output format. Converting `photo.jpg` twice to WebP creates
`photo.squo.webp` and `photo.squo-2.webp`.

## Scripting

```powershell
.\squo.exe --json --timeout-ms 5000 pictures
$LASTEXITCODE
```

With `--json`, stdout contains completed results and stderr contains
structured failures. Usage errors remain plain text. Check `path` to match
results to inputs because parallel jobs can finish out of order.

A completed result includes `event`, `path`, `outputPath`, `outputFormat`,
`inputBytes`, `outputBytes` and `diagnostics`. A null `outputPath` means
Squo kept the original without writing a copy. Failures include `error.code`,
`error.message` and `error.context`. A timeout reports `timed_out` and
`error.context.timeoutMs`.

| Exit code | Meaning |
| --- | --- |
| `0` | Success, including results where Squo kept the original |
| `1` | A file, job or output operation failed |
| `2` | Invalid arguments |
| `130` | Cancelled |

## Batch behavior and recovery

- A file failure lets the rest of the batch continue. If the result stream
  fails, Squo stops accepting work, cancels active jobs and exits with code 1.
- The job limit includes results waiting for verification and saving. The
  list of discovered paths stays in memory. Queue time does not count toward
  the timeout. There is no default timeout.
- Press Ctrl+C to cancel. Squo reports cancellation for discovered inputs
  still waiting to start. On Unix, SIGINT and SIGTERM also request cancellation.
- Squo hashes the source during preparation. The worker checks that hash
  against the bytes it processes. Squo verifies the staged result before
  saving it.
- On Windows, Squo writes and syncs a temporary file in the destination
  folder before making the complete copy visible. An interruption can leave
  a `.squo-publish-*.tmp` file. Squo cleans up job workspaces after use and
  checks for abandoned workspaces at startup.
