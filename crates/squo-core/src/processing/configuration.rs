use super::adapters::{registered_engines, RegisteredEngine};
use super::*;
use crate::ImageKind;
use std::sync::OnceLock;

const V1_DEFAULTS: &[&str] = &[
    include_str!("../../configuration/v1/png/default.toml"),
    include_str!("../../configuration/v1/jpeg/default.toml"),
    include_str!("../../configuration/v1/webp/default.toml"),
    include_str!("../../configuration/v1/gif/default.toml"),
    include_str!("../../configuration/v1/bmp/default.toml"),
    include_str!("../../configuration/v1/tiff/default.toml"),
    include_str!("../../configuration/v1/jpeg-xr/default.toml"),
];

/// Returns core's shipped baseline, never a caller/user-directory override.
/// Existing versioned files and their engine defaults must remain stable.
pub fn core_default_configuration(
    schema_version: u32,
    output_format: ImageKind,
) -> Result<ProcessingConfiguration, ProcessingError> {
    check_version(schema_version)?;
    static DEFAULTS: OnceLock<Result<Vec<ProcessingRequest>, ProcessingError>> = OnceLock::new();
    let defaults = DEFAULTS.get_or_init(|| {
        V1_DEFAULTS
            .iter()
            .map(|source| ProcessingRequest::from_toml(source))
            .collect()
    });
    defaults
        .as_ref()
        .map_err(Clone::clone)?
        .iter()
        .find(|entry| entry.output_format == Some(output_format))
        .map(|entry| entry.configuration.clone())
        .ok_or_else(|| {
            ProcessingError::new(
                ProcessingErrorCode::UnsupportedOutputFormat,
                format!("No core baseline for {}", output_format.label()),
            )
        })
}

/// Resolves caller values over compatible core defaults and engine defaults.
/// The input format is detected before preparing queued work. An omitted target
/// remains omitted in the snapshot and is checked against actual execution
/// bytes; it is not silently converted into an explicit conversion request.
/// No image decode or user-file lookup occurs.
pub fn prepare(
    request: &ProcessingRequest,
    input_format: ImageKind,
) -> Result<PreparedProcessing, ProcessingError> {
    let supplied = &request.configuration;
    let output_format = request.output_format.unwrap_or(input_format);
    let baseline = core_default_configuration(supplied.schema_version, output_format)?;
    let (engine_id, engine_schema_version) =
        match (&supplied.engine_id, supplied.engine_schema_version) {
            (None, None) => (
                baseline.engine_id.as_deref().unwrap(),
                baseline.engine_schema_version.unwrap(),
            ),
            (Some(id), Some(version)) => (id.as_str(), version),
            _ => {
                return Err(ProcessingError::new(
                    ProcessingErrorCode::InvalidConfiguration,
                    "engineId and engineSchemaVersion must be supplied or omitted together",
                ))
            }
        };
    let engine = find_engine(engine_id, engine_schema_version, Some(output_format))?;
    engine.validate_input(input_format, output_format)?;
    let mut options: EngineOptions = engine
        .schema
        .capability
        .options
        .iter()
        .map(|definition| (definition.id.clone(), definition.default_value.clone()))
        .collect();
    if baseline.engine_id.as_deref() == Some(engine_id)
        && baseline.engine_schema_version == Some(engine_schema_version)
    {
        options.extend(baseline.options);
    }
    options.extend(supplied.options.clone());
    let prepared = PreparedProcessing {
        output_format: request.output_format,
        configuration: ResolvedConfiguration {
            schema_version: supplied.schema_version,
            engine_id: engine_id.to_owned(),
            engine_schema_version,
            metadata_policy: supplied
                .metadata_policy
                .or(baseline.metadata_policy)
                .unwrap(),
            options,
        },
    };
    validate_configuration(&prepared.configuration, engine)?;
    Ok(prepared)
}

pub(super) fn check_version(version: u32) -> Result<(), ProcessingError> {
    if version == CONFIGURATION_SCHEMA_VERSION {
        return Ok(());
    }
    let mut error = ProcessingError::new(
        ProcessingErrorCode::UnsupportedConfigurationVersion,
        format!("Unsupported configuration schema version {version}"),
    );
    error.context.schema_version = Some(version);
    Err(error)
}

fn find_engine(
    id: &str,
    version: u32,
    output: Option<ImageKind>,
) -> Result<&'static RegisteredEngine, ProcessingError> {
    let engines = registered_engines();
    if !engines
        .iter()
        .any(|engine| engine.schema.capability.id == id)
    {
        return Err(ProcessingError::new(
            ProcessingErrorCode::UnknownEngine,
            format!("Unknown engine {id}"),
        )
        .engine(id, version));
    }
    let engine = engines
        .iter()
        .find(|engine| engine.schema.capability.id == id && engine.schema.schema_version == version)
        .ok_or_else(|| {
            ProcessingError::new(
                ProcessingErrorCode::UnsupportedEngineSchemaVersion,
                format!("Unsupported {id} option-schema version {version}"),
            )
            .engine(id, version)
        })?;
    if let Some(output) =
        output.filter(|output| engine.schema.capability.output_format != output.capability_id())
    {
        let mut error = ProcessingError::new(
            ProcessingErrorCode::UnsupportedOutputFormat,
            format!("{id} does not produce {}", output.label()),
        )
        .engine(id, version);
        error.context.output_format = Some(output.capability_id().to_owned());
        return Err(error);
    }
    if !engine.schema.available {
        return Err(ProcessingError::new(
            ProcessingErrorCode::UnavailableEngine,
            format!("{id} is unavailable on this platform"),
        )
        .engine(id, version));
    }
    Ok(engine)
}

pub(super) fn validate_prepared(
    prepared: &PreparedProcessing,
    input: ImageKind,
) -> Result<&'static RegisteredEngine, ProcessingError> {
    let config = &prepared.configuration;
    check_version(config.schema_version)?;
    let engine = find_engine(
        &config.engine_id,
        config.engine_schema_version,
        Some(prepared.output_format.unwrap_or(input)),
    )?;
    validate_configuration(config, engine)?;
    Ok(engine)
}

/// Validates a transported snapshot before queueing, without re-resolving any
/// defaults or reading input. Actual input compatibility is checked at execution.
pub fn validate_prepared_processing(prepared: &PreparedProcessing) -> Result<(), ProcessingError> {
    validated_snapshot(prepared).map(|_| ())
}

pub(super) fn validated_snapshot(
    prepared: &PreparedProcessing,
) -> Result<&'static RegisteredEngine, ProcessingError> {
    let config = &prepared.configuration;
    check_version(config.schema_version)?;
    let engine = find_engine(
        &config.engine_id,
        config.engine_schema_version,
        prepared.output_format,
    )?;
    validate_configuration(config, engine)?;
    Ok(engine)
}

fn validate_configuration(
    config: &ResolvedConfiguration,
    engine: &RegisteredEngine,
) -> Result<(), ProcessingError> {
    let failure = |code, message| {
        ProcessingError::new(code, message).engine(&config.engine_id, config.engine_schema_version)
    };
    if !engine
        .schema
        .capability
        .metadata_policies
        .contains(&config.metadata_policy)
    {
        return Err(failure(
            ProcessingErrorCode::UnsupportedMetadataPolicy,
            format!(
                "{} does not support {}",
                config.engine_id,
                config.metadata_policy.configuration_id()
            ),
        ));
    }
    for (id, value) in &config.options {
        let definition = engine
            .schema
            .capability
            .options
            .iter()
            .find(|definition| definition.id == *id)
            .ok_or_else(|| {
                failure(
                    ProcessingErrorCode::UnknownOption,
                    format!("Unknown {} option {id}", config.engine_id),
                )
                .option(id)
            })?;
        if !definition.accepts(value) {
            return Err(failure(
                ProcessingErrorCode::InvalidOption,
                format!("Invalid value for {} option {id}", config.engine_id),
            )
            .option(id));
        }
    }
    for definition in &engine.schema.capability.options {
        if !config.options.contains_key(&definition.id) {
            return Err(failure(
                ProcessingErrorCode::MissingOption,
                format!("Resolved configuration is missing {}", definition.id),
            )
            .option(&definition.id));
        }
    }
    engine.validate_configuration(config)
}
