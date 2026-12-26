# Contributing to Squo

For a bug report, include the CLI version, operating system, command,
expected result and actual output in a GitHub issue. Replace personal paths
and use a synthetic image when possible. For feature requests, describe
the task and show the command or API you wish you could use.

If the issue might be a vulnerability, follow the [security policy](SECURITY.md)
before sharing details.

## Build from source

Use Git, Rustup and the MSVC C++ build tools with a Windows SDK on Windows x64.
Clone the repository or your fork. Run Cargo from the workspace root so it
picks up the [pinned toolchain](rust-toolchain.toml) and the
[compiler warning policy](.cargo/config.toml).

```powershell
cargo build --release --locked -p squo-cli -p squo-runtime
.\target\release\squo.exe --help
```

Keep `squo.exe` and `squo-worker.exe` from the same revision together.
To install both on your Cargo path, run these commands from the same checkout.

```powershell
cargo install --path crates/squo-runtime --bin squo-worker --locked
cargo install --path crates/squo-cli --locked
```

## Where to make changes

| Area | Responsibility |
| --- | --- |
| [squo-cli](crates/squo-cli/README.md) | Discover inputs, resolve presets, decide which results to keep and report outcomes. |
| [squo-core](crates/squo-core/README.md) | Validate configuration, inspect images and run codecs. |
| [squo-runtime](crates/squo-runtime/README.md) | Schedule jobs, supervise workers and manage temporary files. |

When changing an encoder, review the [adapter requirements](crates/squo-core/src/processing/adapters/README.md#add-an-engine).
If the configuration schema changes, [regenerate it](crates/squo-core/schemas/README.md#regenerate)
from the source definitions.

## Secret checks

Install Gitleaks (CI uses 8.30.1) and enable the repository's native Git
hooks once per clone.

```powershell
git config --local core.hooksPath .githooks
```

If Gitleaks is outside `PATH`, set `squo.gitleaksPath` to the absolute
executable path in local Git config.

- **Before commit**, Gitleaks scans staged changes.
- **Before push**, the hooks scan the history reachable from each pushed
  branch or tag and run `cargo fmt --all -- --check` on the working tree.
- **In CI**, Gitleaks scans Git history independently.

## Development checks

Run the checks from the workspace root before opening a pull request.

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --locked
cargo test --workspace --locked
cargo build --release --locked -p squo-cli -p squo-runtime
```

For a quick CLI check while editing, run one integration test.

```powershell
cargo test --locked -p squo-cli --test cli help_and_version_are_terminal_only_commands -- --exact
```

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org/). Write
the subject as a short description of what changes for the user. Release
Please uses these messages in the release notes.

- `feat(cli): add a new output format`
- `fix: preserve image orientation during conversion`
- `perf: reduce memory use for large images`

Use `docs:` for documentation and `chore:` for maintenance. Mark breaking
changes with `!` after the type or scope, or a `BREAKING CHANGE:` footer.

## Pull requests

Keep the change focused. Explain the behavior before and after, list the
checks you ran, and call out changes to flags, JSON output, configuration
or public Rust APIs. Include a regression test for a bug fix when practical.

## Releases

Maintainers choose the version and tag manually. A pushed tag such as
`v0.1.0` must match the CLI version in [Cargo.toml](Cargo.toml). The
[release workflow](.github/workflows/checks.yml) runs the checks, builds
the Windows ZIP and generates notes using Google Release Please. It then
publishes the archive and notes on GitHub.

To inspect a package locally without publishing, run the packaging script
in PowerShell 7. It writes the ZIP to `dist/` by default.

```powershell
./scripts/package-windows.ps1
```

Extract the ZIP outside the build directory. Check the version and run a
conversion on a disposable image with the bundled worker. The archive's
`README.md` comes from the [CLI reference](crates/squo-cli/README.md).
