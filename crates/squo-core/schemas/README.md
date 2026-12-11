# Configuration schema

| Definition                                                       | Validates                                                                                                |
| ---------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| [processing-request.schema.json](processing-request.schema.json) | Draft 4 schema for JSON requests and parsed TOML; common v1 rules and registered engine/schema branches. |
| `#/definitions/resolvedProcessing`                               | Complete prepared configurations for job transport.                                                      |

## Regenerate

Run from the public workspace; do not edit generated output:

```powershell
cargo run --locked -p squo-core --example export_schema -- crates/squo-core/schemas/processing-request.schema.json
```

- Source: core option catalog and versioned baselines, shared with runtime preparation.
- Contract tests check generated output; `tests/schema-cases.json` provides shared valid/invalid cases for independent validators.

## Runtime checks

- Without target/engine fields, the schema accepts possible baseline option shapes. Runtime preparation checks the actual format.
- Engine availability and source decoding require runtime checks.
- Schema annotations show engine defaults; compatible core baselines can override them.
