use super::*;
use crate::{ImageKind, MetadataPolicy, OptionDefinition, OptionValueType};
use serde_json::{json, Map, Value};

/// One document entry point, generated from the same registered engine option
/// definitions used by preparation. Draft 4 keeps exports usable by TOML editor
/// tooling. The resolved job shape is also available through
/// `#/definitions/resolvedProcessing`.
pub fn processing_request_schema() -> Value {
    let engines = engine_schemas();
    let mut definitions = Map::new();
    definitions.insert("configuration".into(), common_configuration(false));
    definitions.insert("resolvedConfiguration".into(), common_configuration(true));
    let mut branches = Vec::new();
    let mut resolved_branches = Vec::new();
    for engine in &engines {
        let key = options_key(engine, false);
        definitions.insert(key, options_schema(&engine.capability.options, false));
        definitions.insert(
            options_key(engine, true),
            options_schema(&engine.capability.options, true),
        );
        branches.push(engine_branch(engine, false));
        resolved_branches.push(engine_branch(engine, true));
    }
    let mut inherited_options = Vec::new();
    for &format in ImageKind::all() {
        let baseline = core_default_configuration(CONFIGURATION_SCHEMA_VERSION, format)
            .expect("versioned core baseline is checked by contract tests");
        let engine = engines
            .iter()
            .find(|engine| {
                Some(&engine.capability.id) == baseline.engine_id.as_ref()
                    && Some(engine.schema_version) == baseline.engine_schema_version
            })
            .expect("baseline engine has a registered adapter and schema");
        let options = json!({"$ref": format!("#/definitions/{}", options_key(engine, false))});
        inherited_options.push(options.clone());
        branches.push(json!({
            "required": ["outputFormat"],
            "properties": {
                "outputFormat": {"enum": [format.capability_id()]},
                "configuration": {
                    "allOf": [inherited_identity()],
                    "properties": {
                        "metadataPolicy": metadata_schema(engine),
                        "options": options
                    }
                }
            }
        }));
    }
    // With neither target nor engine supplied, input bytes determine which
    // baseline applies. Editors can validate possible option shapes; runtime
    // preparation performs the format-dependent check after detection.
    branches.push(json!({
        "not": {"required": ["outputFormat"]},
        "properties": {"configuration": {
            "allOf": [inherited_identity()],
            "properties": {"options": {"anyOf": inherited_options}}
        }}
    }));
    let mut resolved = document_shape("resolvedConfiguration");
    resolved["allOf"] = json!([{ "oneOf": resolved_branches }]);
    definitions.insert("resolvedProcessing".into(), resolved);
    let mut schema = document_shape("configuration");
    schema["$schema"] = json!("http://json-schema.org/draft-04/schema#");
    schema["id"] = json!("urn:squo:processing-request:1");
    schema["title"] = json!("Squo processing request");
    schema["description"] = json!("Caller values override versioned core defaults and then engine defaults. Input bytes are supplied separately. Runtime preparation also checks actual format and engine availability.");
    schema["definitions"] = Value::Object(definitions);
    schema["allOf"] = json!([{ "oneOf": branches }]);
    schema
}

fn document_shape(configuration: &str) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["configuration"],
        "properties": {
            "outputFormat": {"type": "string", "enum": ImageKind::all().iter().map(|format| format.capability_id()).collect::<Vec<_>>()},
            "configuration": {"$ref": format!("#/definitions/{configuration}")}
        }
    })
}

fn common_configuration(resolved: bool) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": if resolved {
            vec!["schemaVersion", "engineId", "engineSchemaVersion", "metadataPolicy", "options"]
        } else { vec!["schemaVersion"] },
        "properties": {
            "schemaVersion": {"type": "integer", "enum": [CONFIGURATION_SCHEMA_VERSION]},
            "engineId": {"type": "string", "minLength": 1},
            "engineSchemaVersion": {"type": "integer", "minimum": 1},
            "metadataPolicy": {"type": "string", "enum": MetadataPolicy::all().iter().map(|policy| policy.configuration_id()).collect::<Vec<_>>()},
            "options": {"type": "object"}
        },
        "dependencies": {"engineId": ["engineSchemaVersion"], "engineSchemaVersion": ["engineId"]}
    })
}

fn inherited_identity() -> Value {
    json!({"not": {"anyOf": [{"required": ["engineId"]}, {"required": ["engineSchemaVersion"]}]}})
}

fn options_key(engine: &EngineSchema, resolved: bool) -> String {
    format!(
        "{}-v{}-{}",
        engine.capability.id,
        engine.schema_version,
        if resolved { "resolved" } else { "options" }
    )
}

fn metadata_schema(engine: &EngineSchema) -> Value {
    json!({"enum": engine.capability.metadata_policies.iter()
        .map(|policy| policy.configuration_id()).collect::<Vec<_>>()})
}

fn engine_branch(engine: &EngineSchema, resolved: bool) -> Value {
    json!({
        "properties": {
            "outputFormat": {"enum": [engine.capability.output_format]},
            "configuration": {
                "required": ["engineId", "engineSchemaVersion"],
                "properties": {
                    "engineId": {"enum": [engine.capability.id]},
                    "engineSchemaVersion": {"enum": [engine.schema_version]},
                    "metadataPolicy": metadata_schema(engine),
                    "options": {"$ref": format!("#/definitions/{}", options_key(engine, resolved))}
                }
            }
        }
    })
}

fn options_schema(definitions: &[OptionDefinition], resolved: bool) -> Value {
    let properties: Map<String, Value> = definitions
        .iter()
        .map(|definition| (definition.id.clone(), option_schema(definition)))
        .collect();
    let mut schema =
        json!({"type": "object", "additionalProperties": false, "properties": properties});
    if resolved && !definitions.is_empty() {
        schema["required"] = json!(definitions
            .iter()
            .map(|definition| &definition.id)
            .collect::<Vec<_>>());
    }
    schema
}

fn option_schema(definition: &OptionDefinition) -> Value {
    let mut schema = match &definition.value_type {
        OptionValueType::Integer {
            minimum,
            maximum,
            step,
        } => {
            let mut schema = json!({"type": "integer", "minimum": minimum, "maximum": maximum});
            if *step > 1 {
                if minimum % step == 0 {
                    schema["multipleOf"] = json!(step);
                } else {
                    // JSON Schema multipleOf is anchored at zero, while the
                    // option contract's step is anchored at minimum.
                    let values: Vec<i64> = (i128::from(*minimum)..=i128::from(*maximum))
                        .step_by(*step as usize)
                        .map(|value| value as i64)
                        .collect();
                    schema["enum"] = json!(values);
                }
            }
            schema
        }
        OptionValueType::Boolean => json!({"type": "boolean"}),
        OptionValueType::Choice { choices } => {
            json!({"type": "string", "enum": choices})
        }
    };
    schema["default"] = json!(definition.default_value);
    schema
}
