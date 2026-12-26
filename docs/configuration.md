# Configuring Squo

Start with a preset for a folder of mixed images. Use `--option` to adjust one
setting for a compatible set of files. Save a TOML recipe when you want to
repeat the same conversion.

## Presets

```powershell
.\squo.exe --preset lossless banner.png
.\squo.exe --preset smallest photo.jpg
```

Squo chooses a [built-in recipe](../crates/squo-cli/presets) for the output
format. Without `--output-format`, it chooses a recipe for each input's
detected format. **Balanced** is the default.

| Target | Lossless | Balanced | Smallest |
| --- | --- | --- | --- |
| PNG | Oxipng effort 2 | Oxipng effort 4 | Oxipng effort 6 |
| JPEG | Original bytes | Quality 82 | Quality 70 |
| WebP, GIF, BMP | Original bytes | Re-encode | Re-encode |
| TIFF, JPEG XR | Original bytes | Original bytes | Original bytes |

**Original bytes** means the recipe accepts only a matching input format
and returns it unchanged. With the default size check, no new file appears.
For example, `--preset lossless photo.jpg` leaves the JPEG alone.
Use Balanced to convert a PNG to JPEG. Higher PNG effort can take longer
and does not guarantee a smaller file.

## Override a setting

```powershell
.\squo.exe --output-format jpeg --option quality=90 banner.png
.\squo.exe --option effort=3 --option interlace=false banner.png
```

The JPEG encoder accepts integer quality values from 1 to 100. PNG effort
belongs to Oxipng. Squo validates options for each file, so applying JPEG
quality to a mixed folder can produce errors unless you specify JPEG output.

## Save a recipe

Save this as `photo.toml` to convert images to JPEG at quality 82.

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

```powershell
.\squo.exe --config photo.toml banner.png
.\squo.exe --config photo.toml --option quality=92 banner.png
```

The second command overrides the quality for that run. It leaves the file
unchanged. Each successful conversion gets a unique name beside the input.

## How settings combine

1. Choose either `--preset` or `--config`. Squo reads a custom recipe only
   when you specify its path. It does not search for configuration files.
2. `--output-format` overrides `outputFormat`. A custom recipe keeps its
   chosen engine, so changing the target to an incompatible format fails.
3. Each `--option` replaces the corresponding value by name. If you repeat
   a name, the last value wins. Values can be integers, booleans or strings.
4. Core fills in missing values from the compatible format baseline and
   then the engine defaults. Supply `engineId` and `engineSchemaVersion`
   together or omit both. The JPEG baseline preserves original bytes,
   so use `image-jpeg` explicitly for a custom JPEG conversion.

See the [configuration schema](../crates/squo-core/schemas/README.md) for
validation rules and the [core guide](../crates/squo-core/README.md#configuration)
for programmatic requests.

## Metadata and animation

`preserveSupported` keeps what the encoder supports. `removeAncillary`
requests metadata removal where supported. Some headers and display
information can remain. Inspect the result before sharing sensitive images.

For same-format processing, bundled recipes keep the original bytes when
re-encoding could discard GIF animation or extensions, WebP animation or
metadata, or BMP V4/V5 information. A custom TOML file or a conversion
bypasses that fallback, even if you copied a built-in recipe.

Raster conversions can lose animation, additional pages, transparency,
precision or metadata. Review the [engine limits](../crates/squo-core/src/processing/adapters/README.md#engine-limits)
and [orientation behavior](../crates/squo-core/README.md#metadata-and-orientation)
when those details matter.
