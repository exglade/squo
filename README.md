# Squo

[![CI](https://github.com/exglade/squo/actions/workflows/checks.yml/badge.svg?branch=main)](https://github.com/exglade/squo/actions/workflows/checks.yml)
[![Latest release](https://img.shields.io/github/v/release/exglade/squo)](https://github.com/exglade/squo/releases/latest)
[![License](https://img.shields.io/badge/license-Apache%202.0-blue)](LICENSE)

Optimize and convert images from the command line. Squo processes individual
files or entire folders and saves copies beside the originals. It never
overwrites your input files.

[Download for Windows](https://github.com/exglade/squo/releases/latest) · [Quick start](#quick-start) · [CLI reference](crates/squo-cli/README.md) · [Contributing](CONTRIBUTING.md)

## Installation

### Windows x64

1. Open the [latest release](https://github.com/exglade/squo/releases/latest) and download
   `squo-cli-v<version>-windows-x64.zip`.
2. Extract the ZIP. Keep `squo.exe` and `squo-worker.exe` together.
3. Open PowerShell in the extracted folder and check the version.

```powershell
.\squo.exe --version
```

Windows x64 is the supported release platform. To build from a checkout,
follow the [source build instructions](CONTRIBUTING.md#build-from-source).

## Quick start

Replace the path below with a photo on your computer.

```powershell
.\squo.exe 'C:\Pictures\photo.jpg'
```

If the optimized image is smaller, Squo saves `photo.squo.jpg` in the same
folder. If that name is taken, it tries `photo.squo-2.jpg`. If you see
`kept original`, processing succeeded but the result was no smaller.

## Usage

These examples use files and folders in the current directory.

```powershell
# Optimize two files using the default Balanced preset
.\squo.exe photo.jpg banner.png

# Include subfolders and process up to two images at a time
.\squo.exe --recursive --jobs 2 pictures

# Convert a photo to WebP
.\squo.exe --output-format webp photo.jpg

# Write one JSON result per image for a script
.\squo.exe --json pictures
```

Conversions are saved even if the result is larger. Use `--keep-larger`
to do the same for a file that stays in its original format.

## Formats and presets

Choose `--preset lossless`, `--preset balanced` or `--preset smallest`.
The preset controls the encoder settings for the target format.

| Format | Same-format behavior | Conversion target |
| --- | --- | --- |
| PNG | Optimize with Oxipng | Yes |
| JPEG | Adjust quality or keep the original bytes | Yes |
| WebP, GIF, BMP | Re-encode or keep the original bytes | Yes |
| TIFF, JPEG XR | Keep the original bytes | No |

JPEG XR requires Windows. Conversions can lose animation, additional pages,
transparency or metadata. Check the [configuration guide](docs/configuration.md)
for preset details, TOML recipes and preservation limits.

## Documentation

| Guide | Use it to |
| --- | --- |
| [CLI reference](crates/squo-cli/README.md) | Look up flags, file handling, JSON output and exit codes. |
| [Configuration](docs/configuration.md) | Choose a preset or customize a conversion. |
| [Squo Core](crates/squo-core/README.md) | Process image bytes and inspect codec capabilities in Rust. |
| [Squo Runtime](crates/squo-runtime/README.md) | Schedule jobs and supervise worker processes from Rust. |

## Contributing

Use [GitHub Issues](https://github.com/exglade/squo/issues) for bugs and feature requests. The [contributing guide](CONTRIBUTING.md)
covers local setup, testing and pull requests. For vulnerabilities, follow
the [security policy](SECURITY.md) before posting anything publicly.

## License

Squo is licensed under [Apache 2.0](LICENSE). See the [third-party notices](THIRD_PARTY_NOTICES.md)
for dependency information.
