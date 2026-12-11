# Squo core

Image bytes in, processed bytes out. Core returns the actual output format and optional codec diagnostics; callers decide whether to save larger or identical results.

## Quick start

```rust,no_run
use squo_core::{process, ProcessingRequest};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let request = ProcessingRequest::from_toml(r#"
outputFormat = "png"

[configuration]
schemaVersion = 1

[configuration.options]
effort = 4
"#)?;
let input = std::fs::read("image.png")?;
let result = process(&input, &request)?;
// The caller can inspect, compare, save, or discard result.output_bytes.
# Ok(())
# }
```

## API

| Task                                                | Entry point                                                              |
| --------------------------------------------------- | ------------------------------------------------------------------------ |
| Process encoded bytes                               | `process`                                                                |
| Read and process a file without writing it          | `process_file`                                                           |
| Prepare a complete configuration snapshot           | `detect_format`, `prepare`                                               |
| Execute a snapshot without resolving defaults again | `process_prepared`, `process_prepared_with_controls`                     |
| Decode/resize and select ICC/EXIF                   | `transform_input` with `TransformOptions`                                |
| Encode transformed pixels                           | `process_transformed` with `PreparedProcessing` and `ProcessingControls` |
| Query formats, engines, options, and availability   | `capabilities()`, `engine_schemas()`                                     |

Core owns codecs, configuration, and structured `ProcessingError` values, including preview/inspection errors. Callers own presets, display copy, preservation decisions, savings reports, file revisions, and publication. [squo-runtime](../squo-runtime/README.md) owns scheduling, transport, and execution failures.

## Configuration

Rust values, TOML, and JSON share one [configuration schema](schemas/README.md).

- Format detection uses contents. Omit `outputFormat` to retain the input format.
- A configuration is required. Omit both engine fields to use the core pair; explicit selection requires `engineId` and `engineSchemaVersion` together.
- JPEG's baseline is same-format `original-jpeg`; conversion to JPEG requires `image-jpeg`, schema version 1.
- Unknown settings, incompatible versions, invalid values, and unsupported metadata policies return structured errors.

Precedence, highest first:

1. Caller values.
2. Embedded `configuration/v1/<format>/default.toml`, fixed for common configuration v1.
3. Declared engine defaults.

Options merge by name; supplied values replace whole values. Engine-specific baseline defaults require a matching engine/schema pair. Core does not discover user files or choose named presets; recommended presets belong to callers. Schema versions fix parameter contracts, not encoded bytes across codec builds/platforms.

## Queued and transformed jobs

1. Detect the input format and call `prepare` before queueing.
2. Serialize `PreparedProcessing`; `validate_prepared_processing` checks transported snapshots without input I/O.
3. Execute with `process_prepared`. Complete snapshots are revalidated without reapplying defaults.

An omitted output target stays omitted. If source format changes, the selected engine must support the actual input/output pair; otherwise execution fails. Callers enforce source revisions.

For transforms, choose a raster-capable engine and check it with `validate_transformed_processing`. Pass the opaque `transform_input` result to `process_transformed`; defaults remain resolved. Raster encoders accept pixels directly; Oxipng uses a PNG intermediate. Original-byte adapters cannot encode transformed pixels.

## Metadata and orientation

| Adapter                    | `preserveSupported`                                                   | `removeAncillary`                                                   |
| -------------------------- | --------------------------------------------------------------------- | ------------------------------------------------------------------- |
| Original bytes             | Exact bytes after header validation; same format only                 | Unsupported                                                         |
| Native Oxipng              | Supported PNG chunks, including native C2PA handling                  | Native safe stripping; retain display-critical chunks               |
| PNG / JPEG / WebP encoders | Supported ICC/EXIF; same-format JPEG also copies APP/comment segments | Drop carried source metadata; generated/required headers may remain |
| GIF / BMP encoders         | No source metadata transfer                                           | No source metadata transfer                                         |

- Decoding applies EXIF rotation/reflection before preview, resize, or re-encoding, regardless of metadata policy. Retained orientation is reset.
- Same-format JPEG copying accepts padded markers and retains APP/comment segments.
- Original-byte and native PNG paths retain container display metadata without normalizing pixels. Native PNG stripping keeps non-identity orientation in a minimal EXIF block, removes other EXIF fields, and retains native animation frames.

## Codec limits

- Raster conversion processes one decoded image/frame. Animation, pages, transparency, precision, and unsupported metadata may be lost.
- Technically supported conversions run without preservation prompts or automatic alpha-loss rejection. Hosts can use the transformed-image transparency check and `raster_reencode_may_discard_data` inspection.
- Results do not include a post-encode decode, inspection pass, or savings calculation. Call validation/inspection helpers explicitly.
- Oxipng converts non-PNG raster input through PNG before optimization.

## Engines

The immutable registry in `processing/adapters.rs` drives preparation, execution, capabilities, and schema export. Each backend owns option definitions and defaults; hosts can restrict advertised features without changing them.

New engines need adapter code and a matching schema. Current engines use linked libraries; runtime plugins and arbitrary commands are unsupported. See [adapter contracts and limits](src/processing/adapters/README.md).
