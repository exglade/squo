use crate::configuration::{self, Preset};
use squo_core::{EngineOptions, ImageKind};
use std::ffi::OsString;
use std::path::PathBuf;

pub(super) const HELP: &str = "\
Squo image optimizer

Usage:
  squo [OPTIONS] [PATH ...]

Arguments:
  [PATH ...]                 Image files or folders (immediate files by default)

Options:
      --preset <PRESET>       lossless, balanced, or smallest [default: balanced]
      --config <PATH>         Shared ProcessingRequest TOML, instead of a preset
      --output-format <ID>    Output format (otherwise config target or input format)
      --option <NAME=VALUE>   Override an engine option; may be repeated
      --keep-larger          Publish same-format output even if it is not smaller
      --json                 JSON lines on stdout; structured errors on stderr
  -r, --recursive             Include subfolders; directory links are not followed
  -j, --jobs <COUNT>          Maximum active workers [default: 1]
      --worker <PATH>         Worker executable [default: beside squo]
      --timeout-ms <MILLIS>   Per-job execution limit; queue time excluded
  -h, --help                  Print help
  -V, --version               Print version

Outputs use collision-safe .squo names beside each input. No paths prints help.
Explicit options override the chosen configuration or preset. Core validates all
values and resolves its versioned defaults before queueing. Install squo and
squo-worker from the same source revision together.";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Command {
    Help,
    Version,
    Run(RunOptions),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct RunOptions {
    pub paths: Vec<PathBuf>,
    pub preset: Option<Preset>,
    pub config: Option<PathBuf>,
    pub output_format: Option<ImageKind>,
    pub options: EngineOptions,
    pub recursive: bool,
    pub jobs: usize,
    pub worker: Option<PathBuf>,
    pub timeout_ms: Option<u64>,
    pub keep_larger: bool,
    pub json: bool,
}

pub(super) fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Command, String> {
    let mut args = args.into_iter();
    let mut settings = RunOptions {
        jobs: 1,
        ..Default::default()
    };
    let mut parse_options = true;
    while let Some(argument) = args.next() {
        let text = argument.to_string_lossy();
        if parse_options {
            match text.as_ref() {
                "-h" | "--help" => return Ok(Command::Help),
                "-V" | "--version" => return Ok(Command::Version),
                "--" => {
                    parse_options = false;
                    continue;
                }
                "-r" | "--recursive" => {
                    settings.recursive = true;
                    continue;
                }
                "--keep-larger" => {
                    settings.keep_larger = true;
                    continue;
                }
                "--json" => {
                    settings.json = true;
                    continue;
                }
                _ if text.starts_with('-') => {
                    let (name, inline) = text
                        .split_once('=')
                        .map_or((text.as_ref(), None), |(name, value)| (name, Some(value)));
                    if !matches!(
                        name,
                        "--preset"
                            | "--config"
                            | "--output-format"
                            | "--option"
                            | "--jobs"
                            | "-j"
                            | "--worker"
                            | "--timeout-ms"
                    ) {
                        return Err(format!("unexpected argument '{text}'"));
                    }
                    let value = inline
                        .map(OsString::from)
                        .or_else(|| args.next())
                        .ok_or_else(|| format!("{name} requires a value"))?;
                    match name {
                        "--preset" => settings.preset = Some(match value.to_string_lossy().to_ascii_lowercase().as_str() {
                            "lossless" => Preset::Lossless,
                            "balanced" => Preset::Balanced,
                            "smallest" => Preset::Smallest,
                            value => return Err(format!("invalid preset '{value}'; expected lossless, balanced, or smallest")),
                        }),
                        "--config" => settings.config = Some(value.into()),
                        "--worker" => settings.worker = Some(value.into()),
                        "--timeout-ms" => settings.timeout_ms = Some(value.to_string_lossy().parse::<u64>().ok().filter(|value| *value > 0).ok_or_else(|| "--timeout-ms requires a positive integer".to_owned())?),
                        "--output-format" => settings.output_format = Some(ImageKind::from_capability_id(&value.to_string_lossy()).ok_or_else(|| "--output-format requires png, jpeg, webp, gif, bmp, tiff, or jpeg-xr".to_owned())?),
                        "--option" => { let (name, value) = configuration::parse_option(&value.to_string_lossy())?; settings.options.insert(name, value); },
                        "--jobs" | "-j" => settings.jobs = value.to_string_lossy().parse::<usize>().ok().filter(|jobs| *jobs > 0).ok_or_else(|| "--jobs requires a positive integer".to_owned())?,
                        _ => unreachable!(),
                    }
                    continue;
                }
                _ => {}
            }
        }
        settings.paths.push(argument.into());
    }
    if settings.preset.is_some() && settings.config.is_some() {
        return Err("--preset and --config are alternative configuration sources".to_owned());
    }
    if settings.paths.is_empty() {
        Ok(Command::Help)
    } else {
        Ok(Command::Run(settings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_shared_configuration_options() {
        let Command::Run(settings) = parse_args(
            [
                "--config",
                "custom.toml",
                "--option=quality=92",
                "--output-format",
                "jpeg",
                "--jobs=2",
                "--timeout-ms=2500",
                "--recursive",
                "--json",
                "one.png",
            ]
            .map(OsString::from),
        )
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(settings.config, Some("custom.toml".into()));
        assert_eq!(
            settings.options["quality"],
            squo_core::OptionValue::Integer(92)
        );
        assert_eq!(settings.output_format, Some(ImageKind::Jpeg));
        assert!(settings.recursive && settings.json);
        assert_eq!(settings.jobs, 2);
        assert_eq!(settings.timeout_ms, Some(2_500));
        assert_eq!(parse_args([]).unwrap(), Command::Help);
        assert!(parse_args(
            ["--config", "x", "--preset", "lossless", "one.png"].map(OsString::from)
        )
        .is_err());
        assert!(parse_args(["--jobs", "0", "one.png"].map(OsString::from)).is_err());
        assert!(parse_args(["--timeout-ms", "0", "one.png"].map(OsString::from)).is_err());
    }
}
