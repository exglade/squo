# Squo

## Processing and output

- Keep codec behavior in `squo-core` and worker scheduling in `squo-runtime`.
  Let `squo-cli` decide which staged results to keep. Other hosts can apply
  different size policies.
- Preserve inputs and existing outputs. If a destination exists, retry with
  a numbered sibling so concurrent jobs cannot overwrite each other's files.
- When changing the worker protocol, update both ends together. Cover
  incompatible versions in `crates/squo-runtime/tests/protocol.rs` so a
  mismatched worker fails before processing a job.

## Verification

- Run the [development checks](CONTRIBUTING.md#development-checks) from this
  workspace root after Rust changes. Cargo loads the workspace warning
  policy from `.cargo/config.toml`.
- When changing the configuration schema, follow the
  [regeneration steps](crates/squo-core/schemas/README.md#regenerate).
  The contract test compares the checked-in schema with the generator.

## Publishing

- Use [Conventional Commits](CONTRIBUTING.md#commit-messages). Describe the user-visible
  change in the subject because Release Please uses it in the release notes.
- Preserve the configured Git author and committer identity unless asked to change it.
- Enable the [secret checks](CONTRIBUTING.md#secret-checks) when setting up a new clone.
- Get explicit approval before pushing, publishing, or changing remote
  repository settings. Pushing a matching version tag publishes a release
  automatically. Local tags, resets and rebases need no extra project approval.
