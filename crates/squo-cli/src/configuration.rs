use squo_core::{
    EngineOptions, ImageKind, OptionValue, PreparedProcessing, ProcessingErrorCode,
    ProcessingRequest,
};
use squo_runtime::JobError;
use std::path::Path;

/// CLI recipe names are caller policy, outside core's processing contract.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Preset {
    Lossless,
    #[default]
    Balanced,
    Smallest,
}

// A recipe binds one format and preset name to one engine. Configuration
// validation and default resolution remain entirely in core.
const PRESETS: &[(ImageKind, Preset, &str)] = &[
    (
        ImageKind::Png,
        Preset::Lossless,
        include_str!("../presets/png/lossless.toml"),
    ),
    (
        ImageKind::Png,
        Preset::Balanced,
        include_str!("../presets/png/balanced.toml"),
    ),
    (
        ImageKind::Png,
        Preset::Smallest,
        include_str!("../presets/png/smallest.toml"),
    ),
    (
        ImageKind::Jpeg,
        Preset::Lossless,
        include_str!("../presets/jpeg/lossless.toml"),
    ),
    (
        ImageKind::Jpeg,
        Preset::Balanced,
        include_str!("../presets/jpeg/balanced.toml"),
    ),
    (
        ImageKind::Jpeg,
        Preset::Smallest,
        include_str!("../presets/jpeg/smallest.toml"),
    ),
    (
        ImageKind::WebP,
        Preset::Lossless,
        include_str!("../presets/webp/lossless.toml"),
    ),
    (
        ImageKind::WebP,
        Preset::Balanced,
        include_str!("../presets/webp/balanced.toml"),
    ),
    (
        ImageKind::WebP,
        Preset::Smallest,
        include_str!("../presets/webp/smallest.toml"),
    ),
    (
        ImageKind::Gif,
        Preset::Lossless,
        include_str!("../presets/gif/lossless.toml"),
    ),
    (
        ImageKind::Gif,
        Preset::Balanced,
        include_str!("../presets/gif/balanced.toml"),
    ),
    (
        ImageKind::Gif,
        Preset::Smallest,
        include_str!("../presets/gif/smallest.toml"),
    ),
    (
        ImageKind::Bmp,
        Preset::Lossless,
        include_str!("../presets/bmp/lossless.toml"),
    ),
    (
        ImageKind::Bmp,
        Preset::Balanced,
        include_str!("../presets/bmp/balanced.toml"),
    ),
    (
        ImageKind::Bmp,
        Preset::Smallest,
        include_str!("../presets/bmp/smallest.toml"),
    ),
    (
        ImageKind::Tiff,
        Preset::Lossless,
        include_str!("../presets/tiff/lossless.toml"),
    ),
    (
        ImageKind::Tiff,
        Preset::Balanced,
        include_str!("../presets/tiff/balanced.toml"),
    ),
    (
        ImageKind::Tiff,
        Preset::Smallest,
        include_str!("../presets/tiff/smallest.toml"),
    ),
    (
        ImageKind::JpegXr,
        Preset::Lossless,
        include_str!("../presets/jpeg-xr/lossless.toml"),
    ),
    (
        ImageKind::JpegXr,
        Preset::Balanced,
        include_str!("../presets/jpeg-xr/balanced.toml"),
    ),
    (
        ImageKind::JpegXr,
        Preset::Smallest,
        include_str!("../presets/jpeg-xr/smallest.toml"),
    ),
];

pub(super) fn preset_request(
    preset: Preset,
    input: ImageKind,
    output: Option<ImageKind>,
) -> Result<ProcessingRequest, JobError> {
    let target = output.unwrap_or(input);
    let source = PRESETS
        .iter()
        .find(|(format, name, _)| *format == target && *name == preset)
        .ok_or_else(|| {
            JobError::new(
                ProcessingErrorCode::InvalidConfiguration,
                "No CLI recipe for this output format and preset",
            )
        })?
        .2;
    let mut request = ProcessingRequest::from_toml(source)?;
    // Lookup uses input when target is omitted, but execution must retain that
    // omission rather than silently turning it into an explicit conversion.
    request.output_format = output;
    Ok(request)
}
pub(super) fn load(path: &Path) -> Result<ProcessingRequest, JobError> {
    let source = std::fs::read_to_string(path)
        .map_err(|error| JobError::new(ProcessingErrorCode::Io, error.to_string()))?;
    Ok(ProcessingRequest::from_toml(&source)?)
}

/// Bundled same-format recipes retain the CLI's conservative container policy.
/// A full user configuration or a conversion is an explicit processing choice.
pub(super) fn prepare_for_input(
    request: &ProcessingRequest,
    input: ImageKind,
    bytes: &[u8],
    bundled_recipe: bool,
) -> Result<PreparedProcessing, JobError> {
    // Validate supplied options before selecting the caller-owned fallback.
    let prepared = squo_core::prepare(request, input)?;
    if bundled_recipe
        && request.output_format.unwrap_or(input) == input
        && matches!(
            prepared.configuration().engine_id(),
            "image-webp" | "image-gif" | "image-bmp"
        )
        && squo_core::raster_reencode_may_discard_data(bytes, input)
    {
        let fallback = preset_request(Preset::Lossless, input, request.output_format)?;
        return Ok(squo_core::prepare(&fallback, input)?);
    }
    Ok(prepared)
}

pub(super) fn parse_option(source: &str) -> Result<(String, OptionValue), String> {
    let (name, value) = source
        .split_once('=')
        .filter(|(name, _)| !name.is_empty())
        .ok_or_else(|| "--option requires NAME=VALUE".to_owned())?;
    // JSON scalar spellings support quoted strings as well as integer/bool
    // values. Bare words are convenient for enum options such as `fast`.
    let value = match serde_json::from_str::<serde_json::Value>(value) {
        Ok(value) => serde_json::from_value(value)
            .map_err(|_| "--option requires an integer, boolean, or string value".to_owned())?,
        Err(_) => OptionValue::Text(value.to_owned()),
    };
    Ok((name.to_owned(), value))
}

pub(super) fn apply(
    request: &mut ProcessingRequest,
    output: Option<ImageKind>,
    options: &EngineOptions,
) {
    if output.is_some() {
        request.output_format = output;
    }
    request.configuration.options.extend(options.clone());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_recipe_matches_the_shared_schema_and_its_format() {
        for (format, _, source) in PRESETS {
            let request = ProcessingRequest::from_toml(source).unwrap();
            assert_eq!(request.output_format, Some(*format));
            let result = squo_core::prepare(&request, *format);
            if format.is_supported() {
                let resolved = result.unwrap();
                assert_eq!(
                    request.configuration.engine_id.as_deref(),
                    Some(resolved.configuration().engine_id())
                );
            } else {
                assert_eq!(
                    result.unwrap_err().code,
                    ProcessingErrorCode::UnavailableEngine
                );
            }
        }
        let request = preset_request(Preset::Balanced, ImageKind::Png, None).unwrap();
        assert!(request.output_format.is_none());
        assert_eq!(request.configuration.engine_id.as_deref(), Some("oxipng"));
    }
}
