# Built-in adapters

The registry in `../adapters.rs` contains every engine. Backends own option schemas, configuration validation, input preparation, and execution.

## Interfaces

| Interface       | Input and transforms                                                                                             |
| --------------- | ---------------------------------------------------------------------------------------------------------------- |
| `EngineAdapter` | Own encoded-input preparation; requires input validation and processing. No raster/transform support by default. |
| `RasterEncoder` | Opts into shared decoding and pixel transforms through the same engine interface.                                |

Transform support comes from the executable raster interface, not a separate flag. Both paths return `ProcessingResult` with codec diagnostics.

## Engine limits

| Engine       | Behavior and limits                                                                                                                                                  |
| ------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `oxipng`     | Native PNG optimization; other raster input uses a PNG intermediate. Effort/interlace options, supported chunk retention or safe stripping, advisory native timeout. |
| `image-png`  | One decoded image; supported ICC/EXIF transfer.                                                                                                                      |
| `image-jpeg` | One image, integer quality 1 to 100; same-format metadata segment copying. Native color/alpha conversion.                                                            |
| `image-webp` | One 8-bit lossless image; supported ICC/EXIF. No animation or arbitrary container chunks.                                                                            |
| `image-gif`  | One RGBA8-derived frame; no source metadata or animation transfer.                                                                                                   |
| `image-bmp`  | RGBA8-derived bitmap; no source container metadata transfer.                                                                                                         |
| `original-*` | Header validation and exact bytes; same format and `preserveSupported` required. No transformed pixels. JPEG XR requires Windows Imaging Component.                  |

`preserveSupported` is best effort. Raster paths can lose animation, pages, precision, metadata, and container properties. Hosts choose recipes, inspection, warnings, fallback, and publication policy; see [metadata behavior](../../../README.md#metadata-and-orientation).

## Add an engine

1. Implement the adapter and option definitions. Validate relationships between settings in the backend.
2. Register it once, with one current option schema; incompatible schemas are rejected.
3. Document limitations here.
4. Add processing-contract coverage for encoded/transformed behavior and every advertised input route. Shared PNG preparation is optional.

Keep resolved configurations with their own encoder. Oxipng's fixed PNG intermediate helper accepts pixels/metadata and never invokes the configurable PNG adapter.

Hosts own display copy keyed by engine/option IDs. Registration does not automatically add host recipes or feature eligibility.
