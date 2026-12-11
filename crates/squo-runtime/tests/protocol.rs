use squo_core::{
    prepare, ImageKind, ProcessingConfiguration, ProcessingErrorCode, ProcessingRequest,
};
use squo_runtime::{
    content_hash, execute_spec, OptimizationSpec, WorkerProcessEvent, WORKER_PROTOCOL_VERSION,
};
use squo_runtime::{JobError, RuntimeErrorCode};
use std::io::Write;
use std::process::{Command, Stdio};

fn run(source: &[u8]) -> (bool, Vec<WorkerProcessEvent>) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_squo-worker"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(source).unwrap();
    let output = child.wait_with_output().unwrap();
    let events = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).expect("structured event"))
        .collect();
    (output.status.success(), events)
}

fn request(engine: &str, output: Option<ImageKind>) -> ProcessingRequest {
    ProcessingRequest {
        output_format: output,
        configuration: ProcessingConfiguration {
            engine_id: Some(engine.into()),
            engine_schema_version: Some(1),
            ..Default::default()
        },
    }
}

#[test]
fn unsupported_protocol_is_rejected_before_deserializing_old_operations() {
    let (success, events) = run(br#"{"protocolVersion":3,"operation":{"kind":"optimize"}}"#);
    assert!(!success);
    assert_eq!(events.len(), 1);
    let WorkerProcessEvent::Failed {
        protocol_version,
        error,
    } = &events[0]
    else {
        panic!("failure expected");
    };
    assert_eq!(*protocol_version, WORKER_PROTOCOL_VERSION);
    assert_eq!(error.code, RuntimeErrorCode::UnsupportedWorkerProtocol);
    assert_eq!(error.context.protocol_version, Some(3));
}

#[test]
fn malformed_request_returns_a_structured_error() {
    let (success, events) = run(b"not JSON");
    assert!(!success);
    assert!(
        matches!(&events[0], WorkerProcessEvent::Failed { error, .. } if error.code == RuntimeErrorCode::InvalidWorkerRequest)
    );
}

#[test]
fn timeout_limits_are_validated_and_previous_protocol_is_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let prepared = prepare(&request("oxipng", None), ImageKind::Png).unwrap();
    let mut spec = OptimizationSpec::process(
        directory.path().join("missing.png"),
        directory.path().join("stage.png"),
        prepared,
    )
    .with_timeout_ms(0);
    let (_, events) = run(&serde_json::to_vec(&spec).unwrap());
    assert_eq!(events.len(), 1);
    assert!(
        matches!(&events[0], WorkerProcessEvent::Failed { error, .. } if error.code == RuntimeErrorCode::InvalidWorkerRequest)
    );
    spec.protocol_version = 4;
    let (_, events) = run(&serde_json::to_vec(&spec).unwrap());
    assert!(
        matches!(&events[0], WorkerProcessEvent::Failed { error, .. } if error.code == RuntimeErrorCode::UnsupportedWorkerProtocol && error.context.protocol_version == Some(4))
    );
}

#[test]
fn retired_operations_are_rejected_under_the_current_protocol() {
    for kind in ["legacyOptimize", "legacyTransform", "legacyInspect"] {
        let request = serde_json::json!({
            "protocolVersion": WORKER_PROTOCOL_VERSION,
            "inputPath": "missing-input.png",
            "outputPath": "unused-stage.png",
            "operation": { "kind": kind }
        });
        let (success, events) = run(&serde_json::to_vec(&request).unwrap());
        assert!(!success);
        assert_eq!(
            events.len(),
            1,
            "retired operations must fail before Started"
        );
        assert!(matches!(
            &events[0],
            WorkerProcessEvent::Failed { error, .. }
                if error.code == RuntimeErrorCode::InvalidWorkerRequest
        ));
    }
}

#[test]
fn a_blocked_worker_can_be_terminated_for_cancellation() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_squo-worker"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
}

#[test]
fn prepared_job_round_trips_and_always_stages_the_core_candidate() {
    let directory = tempfile::tempdir().unwrap();
    let bytes = include_bytes!("../../../fixtures/test.png");
    let input = directory.path().join("input.without-image-extension");
    let output = directory.path().join("stage");
    std::fs::write(&input, bytes).unwrap();
    let request = request("image-bmp", Some(ImageKind::Bmp));
    let prepared = prepare(&request, ImageKind::Png).unwrap();
    let candidate = squo_core::process_prepared(bytes, &prepared).unwrap();
    assert!(
        candidate.output_bytes.len() > bytes.len(),
        "fixture must exercise a larger valid output"
    );
    let spec = OptimizationSpec::process(input.clone(), output.clone(), prepared)
        .with_expected_content_hash(content_hash(bytes));
    let (success, events) = run(&serde_json::to_vec(&spec).unwrap());
    assert!(success, "{events:?}");
    assert!(matches!(&events[0], WorkerProcessEvent::Started { .. }));
    assert!(
        matches!(&events[1], WorkerProcessEvent::Completed { completion: result, .. } if result.output_format == ImageKind::Bmp && result.diagnostics.is_none())
    );
    assert_eq!(std::fs::read(output).unwrap(), candidate.output_bytes);
    assert_eq!(std::fs::read(input).unwrap(), bytes);
}

#[test]
fn native_processing_errors_cross_the_binary_protocol_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let bytes = b"\x89PNG\r\n\x1a\ncorrupt";
    let input = directory.path().join("bad.png");
    let output = directory.path().join("stage");
    std::fs::write(&input, bytes).unwrap();
    let prepared = prepare(&request("oxipng", None), ImageKind::Png).unwrap();
    let expected = squo_core::process_prepared(bytes, &prepared).unwrap_err();
    let spec = OptimizationSpec::process(input, output.clone(), prepared);
    let (success, events) = run(&serde_json::to_vec(&spec).unwrap());
    assert!(!success);
    let WorkerProcessEvent::Failed { error, .. } = events.last().unwrap() else {
        panic!("failure expected");
    };
    assert_eq!(*error, JobError::from(expected));
    assert!(!output.exists());
}

#[test]
fn tampered_snapshots_are_rejected_without_inheriting_missing_options() {
    let prepared = prepare(&request("oxipng", None), ImageKind::Png).unwrap();
    let mut value = serde_json::to_value(OptimizationSpec::process(
        "missing.png".into(),
        "stage".into(),
        prepared,
    ))
    .unwrap();
    value["prepared"]["configuration"]["options"]
        .as_object_mut()
        .unwrap()
        .remove("effort");
    let (success, events) = run(&serde_json::to_vec(&value).unwrap());
    assert!(!success);
    assert_eq!(events.len(), 1, "must fail before Started or source I/O");
    assert!(
        matches!(&events[0], WorkerProcessEvent::Failed { error, .. } if error.code == ProcessingErrorCode::MissingOption && error.context.option.as_deref() == Some("effort"))
    );
}

#[test]
fn optional_hash_checks_the_exact_bytes_used_for_processing() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("input.png");
    let bytes = include_bytes!("../../../fixtures/test.png");
    std::fs::write(&input, bytes).unwrap();
    let prepared = prepare(&request("oxipng", None), ImageKind::Png).unwrap();
    let spec = OptimizationSpec::process(input.clone(), directory.path().join("stage"), prepared)
        .with_expected_content_hash(content_hash(b"previous revision"));
    let failure = execute_spec(&spec).unwrap_err();
    assert_eq!(failure.code, RuntimeErrorCode::SourceChanged);
    assert_eq!(failure.context.path, Some(input));
    assert!(!spec.output_path.exists());
    let mut no_precondition = spec.clone();
    no_precondition.expected_content_hash = None;
    execute_spec(&no_precondition).unwrap();
}

#[test]
fn identical_output_and_existing_files_are_left_to_caller_policy() {
    let directory = tempfile::tempdir().unwrap();
    let bytes = squo_core::process(
        include_bytes!("../../../fixtures/test.png"),
        &request("image-bmp", Some(ImageKind::Bmp)),
    )
    .unwrap()
    .output_bytes;
    let input = directory.path().join("input.bmp");
    let stage = directory.path().join("stage");
    std::fs::write(&input, &bytes).unwrap();
    let prepared = prepare(&request("original-bmp", None), ImageKind::Bmp).unwrap();
    let spec = OptimizationSpec::process(input.clone(), stage.clone(), prepared);
    execute_spec(&spec).unwrap();
    assert_eq!(std::fs::read(&stage).unwrap(), bytes);
    let error = execute_spec(&spec).unwrap_err();
    assert_eq!(error.code, RuntimeErrorCode::InvalidWorkerRequest);
    assert_eq!(std::fs::read(&stage).unwrap(), bytes);
    assert_eq!(std::fs::read(input).unwrap(), bytes);
}

#[test]
fn structured_error_json_preserves_all_context() {
    let mut error = JobError::new(ProcessingErrorCode::InvalidOption, "quality is invalid");
    error.context.engine_id = Some("image-jpeg".into());
    error.context.engine_schema_version = Some(1);
    error.context.option = Some("quality".into());
    let decoded: JobError = serde_json::from_slice(&serde_json::to_vec(&error).unwrap()).unwrap();
    assert_eq!(decoded, error);
}

#[test]
fn incompatible_configuration_versions_and_options_fail_before_source_access() {
    let prepared = prepare(&request("oxipng", None), ImageKind::Png).unwrap();
    let spec = OptimizationSpec::process("missing.png".into(), "unused-stage".into(), prepared);
    for (field, value, code) in [
        (
            "schemaVersion",
            serde_json::json!(99),
            ProcessingErrorCode::UnsupportedConfigurationVersion,
        ),
        (
            "engineSchemaVersion",
            serde_json::json!(99),
            ProcessingErrorCode::UnsupportedEngineSchemaVersion,
        ),
        (
            "engineId",
            serde_json::json!("missing-engine"),
            ProcessingErrorCode::UnknownEngine,
        ),
        (
            "options",
            serde_json::json!({"effort": 9, "interlace": false}),
            ProcessingErrorCode::InvalidOption,
        ),
    ] {
        let mut value_spec = serde_json::to_value(&spec).unwrap();
        value_spec["prepared"]["configuration"][field] = value;
        let (success, events) = run(&serde_json::to_vec(&value_spec).unwrap());
        assert!(!success);
        assert_eq!(events.len(), 1);
        assert!(
            matches!(&events[0], WorkerProcessEvent::Failed { error, .. } if error.code == code),
            "{events:?}"
        );
    }
}

#[test]
fn inferred_output_is_checked_against_execution_content_without_an_expected_hash() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("changed.png");
    let png = include_bytes!("../../../fixtures/test.png");
    let prepared = prepare(&request("oxipng", None), ImageKind::Png).unwrap();
    let bmp = squo_core::process(png, &request("image-bmp", Some(ImageKind::Bmp)))
        .unwrap()
        .output_bytes;
    std::fs::write(&input, bmp).unwrap();
    let spec = OptimizationSpec::process(input, directory.path().join("stage"), prepared);
    let error = execute_spec(&spec).unwrap_err();
    assert_eq!(error.code, ProcessingErrorCode::UnsupportedOutputFormat);
    assert_eq!(error.context.output_format.as_deref(), Some("bmp"));
    assert!(!spec.output_path.exists());
}

#[test]
fn prepared_resize_pipeline_round_trips_through_the_worker_binary() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("input.png");
    let stage = directory.path().join("stage");
    let bytes = include_bytes!("../../../fixtures/test.png");
    std::fs::write(&input, bytes).unwrap();
    let prepared = prepare(&request("oxipng", Some(ImageKind::Png)), ImageKind::Png).unwrap();
    let pipeline = squo_runtime::ProcessingPipeline {
        transform: squo_core::TransformOptions {
            resize: squo_core::ResizeMode::Percentage { percent: 50 },
            ..Default::default()
        },
        reject_transparent_jpeg: true,
    };
    let spec = OptimizationSpec::process_pipeline(
        input,
        stage.clone(),
        prepared,
        Some(pipeline),
        squo_core::ProcessingControls {
            codec_timeout_ms: Some(2_000),
        },
    )
    .with_expected_content_hash(content_hash(bytes));
    let (success, events) = run(&serde_json::to_vec(&spec).unwrap());
    assert!(success, "{events:?}");
    assert_eq!(
        squo_core::validate_output_bytes(&std::fs::read(stage).unwrap(), ImageKind::Png).unwrap(),
        (16, 16)
    );
    assert!(matches!(&events[1], WorkerProcessEvent::Completed { .. }));
}

#[test]
fn incompatible_raster_pipeline_is_rejected_before_started_or_source_io() {
    let prepared = prepare(&request("original-jpeg", None), ImageKind::Jpeg).unwrap();
    let pipeline = squo_runtime::ProcessingPipeline {
        transform: Default::default(),
        reject_transparent_jpeg: true,
    };
    let spec = OptimizationSpec::process_pipeline(
        "missing.jpg".into(),
        "unused-stage".into(),
        prepared,
        Some(pipeline),
        Default::default(),
    );
    let (success, events) = run(&serde_json::to_vec(&spec).unwrap());
    assert!(!success);
    assert_eq!(events.len(), 1);
    assert!(
        matches!(&events[0], WorkerProcessEvent::Failed { error, .. } if error.code == ProcessingErrorCode::UnsupportedConversion && error.context.engine_id.as_deref() == Some("original-jpeg"))
    );
}

#[test]
fn transparent_jpeg_rejection_is_explicit_desktop_policy_not_a_core_default() {
    use image::ImageEncoder;
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("transparent.png");
    let stage = directory.path().join("stage");
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(&[20, 40, 60, 64], 1, 1, image::ExtendedColorType::Rgba8)
        .unwrap();
    std::fs::write(&input, &bytes).unwrap();
    let prepared = prepare(
        &request("image-jpeg", Some(ImageKind::Jpeg)),
        ImageKind::Png,
    )
    .unwrap();
    let pipeline = squo_runtime::ProcessingPipeline {
        transform: Default::default(),
        reject_transparent_jpeg: true,
    };
    let mut spec = OptimizationSpec::process_pipeline(
        input,
        stage.clone(),
        prepared,
        Some(pipeline),
        Default::default(),
    );
    let (success, events) = run(&serde_json::to_vec(&spec).unwrap());
    assert!(!success);
    assert!(
        matches!(events.last().unwrap(), WorkerProcessEvent::Failed { error, .. } if error.code == RuntimeErrorCode::PreservationFailed && error.context.engine_id.as_deref() == Some("image-jpeg"))
    );
    assert!(!stage.exists());
    let pipeline = spec.pipeline.as_mut().expect("pipeline expected");
    pipeline.reject_transparent_jpeg = false;
    let (success, events) = run(&serde_json::to_vec(&spec).unwrap());
    assert!(success, "{events:?}");
    squo_core::validate_output_bytes(&std::fs::read(stage).unwrap(), ImageKind::Jpeg).unwrap();
}

#[test]
fn workspace_lease_access_failures_remain_structured_and_prevent_execution() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("input.png");
    let stage = directory.path().join("output.png");
    std::fs::write(&input, include_bytes!("../../../fixtures/test.png")).unwrap();
    let lease = directory.path().join("missing-lease.lock");
    let prepared = prepare(&request("oxipng", None), ImageKind::Png).unwrap();
    let spec = OptimizationSpec::process(input, stage.clone(), prepared)
        .with_workspace_lease(lease.clone());
    let error = execute_spec(&spec).unwrap_err();
    assert_eq!(error.code, ProcessingErrorCode::Io);
    assert_eq!(error.context.path.as_ref(), Some(&lease));
    assert!(!stage.exists());
    std::fs::write(&lease, []).unwrap();
    execute_spec(&spec).unwrap();
    assert!(stage.exists());
}
