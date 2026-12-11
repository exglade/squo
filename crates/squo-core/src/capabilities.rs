use crate::ImageKind;
use serde::{Deserialize, Serialize};

pub const CAPABILITY_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MetadataPolicy {
    #[default]
    PreserveSupported,
    RemoveAncillary,
}

impl MetadataPolicy {
    pub const fn all() -> &'static [Self] {
        &[Self::PreserveSupported, Self::RemoveAncillary]
    }

    pub const fn configuration_id(self) -> &'static str {
        match self {
            Self::PreserveSupported => "preserveSupported",
            Self::RemoveAncillary => "removeAncillary",
        }
    }

    pub fn from_configuration_id(id: &str) -> Option<Self> {
        Self::all()
            .iter()
            .copied()
            .find(|policy| policy.configuration_id() == id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutputEngineKind {
    Encoder,
    SameFormatOptimizer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OptionValue {
    Integer(#[serde(deserialize_with = "deserialize_integer")] i64),
    Boolean(bool),
    Text(String),
}

fn deserialize_integer<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    let number = serde_json::Number::deserialize(deserializer)?;
    if let Some(value) = number.as_i64() {
        return Ok(value);
    }
    // JSON Schema integers are mathematical integers, so 3.0 and 3 have
    // identical meaning. Keep runtime parsing consistent with exported schemas.
    if let Some(value) = number.as_f64() {
        if value.fract() == 0.0 && value >= i64::MIN as f64 && value < -(i64::MIN as f64) {
            return Ok(value as i64);
        }
    }
    Err(serde::de::Error::custom(
        "expected an integer in the i64 range",
    ))
}

impl OptionValue {
    pub fn as_integer(&self) -> Option<i64> {
        match self {
            Self::Integer(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_boolean(&self) -> Option<bool> {
        match self {
            Self::Boolean(value) => Some(*value),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum OptionValueType {
    Integer {
        minimum: i64,
        maximum: i64,
        step: i64,
    },
    Boolean,
    Choice {
        choices: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptionDefinition {
    pub id: String,
    pub value_type: OptionValueType,
    pub default_value: OptionValue,
}

impl OptionDefinition {
    /// Shared validation used by core preparation and host configuration editors.
    pub fn accepts(&self, value: &OptionValue) -> bool {
        match (&self.value_type, value) {
            (
                OptionValueType::Integer {
                    minimum,
                    maximum,
                    step,
                },
                OptionValue::Integer(value),
            ) => {
                *step > 0
                    && value >= minimum
                    && value <= maximum
                    && (i128::from(*value) - i128::from(*minimum)) % i128::from(*step) == 0
            }
            (OptionValueType::Boolean, OptionValue::Boolean(_)) => true,
            (OptionValueType::Choice { choices }, OptionValue::Text(value)) => {
                choices.contains(value)
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputEngineCapability {
    pub id: String,
    pub kind: OutputEngineKind,
    pub output_format: String,
    pub requires_same_input_format: bool,
    pub metadata_policies: Vec<MetadataPolicy>,
    pub options: Vec<OptionDefinition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputFormatCapability {
    pub id: String,
    pub engine_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputFormatCapability {
    pub id: String,
    pub output_formats: Vec<OutputFormatCapability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompressionCapabilities {
    pub schema_version: u32,
    pub input_formats: Vec<InputFormatCapability>,
    pub engines: Vec<OutputEngineCapability>,
}

pub fn capabilities() -> CompressionCapabilities {
    let engines = crate::engine_schemas()
        .into_iter()
        .filter(|engine| engine.available)
        .map(|engine| engine.capability)
        .collect();
    let input_formats = ImageKind::all()
        .iter()
        .copied()
        .filter(|kind| kind.is_supported())
        .map(|kind| InputFormatCapability {
            id: kind.capability_id().to_owned(),
            output_formats: crate::processing::supported_output_formats(kind),
        })
        .collect();
    CompressionCapabilities {
        schema_version: CAPABILITY_SCHEMA_VERSION,
        input_formats,
        engines,
    }
}
impl From<i32> for OptionValue {
    fn from(value: i32) -> Self {
        Self::Integer(i64::from(value))
    }
}
impl From<bool> for OptionValue {
    fn from(value: bool) -> Self {
        Self::Boolean(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_offers_executable_output_choices() {
        let capabilities = capabilities();
        let png = capabilities
            .input_formats
            .iter()
            .find(|input| input.id == "png")
            .expect("PNG input capability");

        assert_eq!(
            capabilities.input_formats.len(),
            ImageKind::all()
                .iter()
                .filter(|kind| kind.is_supported())
                .count()
        );
        assert_eq!(
            png.output_formats
                .iter()
                .map(|output| output.id.as_str())
                .collect::<Vec<_>>(),
            vec!["png", "jpeg", "webp", "gif", "bmp"]
        );
        assert!(png.output_formats.iter().all(|output| {
            output
                .engine_ids
                .iter()
                .all(|id| capabilities.engines.iter().any(|engine| engine.id == *id))
        }));
    }

    #[test]
    fn jpeg_offers_real_conversion_outputs() {
        let capabilities = capabilities();
        let jpeg = capabilities
            .input_formats
            .iter()
            .find(|input| input.id == "jpeg")
            .expect("JPEG input capability");

        assert_eq!(
            jpeg.output_formats
                .iter()
                .map(|output| output.id.as_str())
                .collect::<Vec<_>>(),
            vec!["png", "jpeg", "webp", "gif", "bmp"]
        );
    }

    #[test]
    fn advertised_engines_and_conversions_match_registered_preparation() {
        let capabilities = capabilities();
        let schemas = crate::engine_schemas();
        assert_eq!(
            capabilities.engines,
            schemas
                .iter()
                .filter(|schema| schema.available)
                .map(|schema| schema.capability.clone())
                .collect::<Vec<_>>()
        );
        for input in &capabilities.input_formats {
            let kind = ImageKind::from_capability_id(&input.id).unwrap();
            for schema in &schemas {
                let output =
                    ImageKind::from_capability_id(&schema.capability.output_format).unwrap();
                let request = crate::ProcessingRequest {
                    output_format: Some(output),
                    configuration: crate::ProcessingConfiguration {
                        engine_id: Some(schema.capability.id.clone()),
                        engine_schema_version: Some(schema.schema_version),
                        ..Default::default()
                    },
                };
                let advertised = input.output_formats.iter().any(|candidate| {
                    candidate.id == output.capability_id()
                        && candidate.engine_ids.contains(&schema.capability.id)
                });
                assert_eq!(
                    advertised,
                    crate::prepare(&request, kind).is_ok(),
                    "{} -> {} using {}",
                    input.id,
                    output.capability_id(),
                    schema.capability.id
                );
            }
        }
        let jpeg = capabilities
            .engines
            .iter()
            .find(|engine| engine.id == "image-jpeg")
            .unwrap();
        assert!(!jpeg.requires_same_input_format);
        assert_eq!(jpeg.metadata_policies, MetadataPolicy::all());
    }
}
