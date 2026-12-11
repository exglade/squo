use image::codecs::{gif::GifEncoder, jpeg::JpegEncoder, png::PngEncoder};
use image::{DynamicImage, ImageEncoder, Rgb, RgbImage, Rgba, RgbaImage};
use serde_json::Value;
use squo_core::*;

fn request(format: Option<ImageKind>, engine: Option<&str>) -> ProcessingRequest {
    ProcessingRequest {
        output_format: format,
        configuration: ProcessingConfiguration {
            engine_id: engine.map(str::to_owned),
            engine_schema_version: engine.map(|_| 1),
            ..ProcessingConfiguration::default()
        },
    }
}

fn png() -> &'static [u8] {
    include_bytes!("../../../fixtures/test.png")
}

fn jpeg(quality: u8) -> Vec<u8> {
    let image = RgbImage::from_fn(32, 32, |x, y| {
        Rgb([(x * 71 + y * 37) as u8, (y * 41) as u8, (x * 29) as u8])
    });
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality)
        .encode_image(&image)
        .unwrap();
    bytes
}

#[test]
fn version_one_defaults_are_fixed_and_have_registered_schemas() {
    for &format in ImageKind::all() {
        let baseline = core_default_configuration(1, format).unwrap();
        let expected = match format {
            ImageKind::Png => "oxipng",
            ImageKind::Jpeg => "original-jpeg",
            ImageKind::WebP => "original-webp",
            ImageKind::Gif => "original-gif",
            ImageKind::Bmp => "original-bmp",
            ImageKind::Tiff => "original-tiff",
            ImageKind::JpegXr => "original-jpeg-xr",
        };
        assert_eq!(baseline.engine_id.as_deref(), Some(expected));
        assert_eq!(baseline.engine_schema_version, Some(1));
        assert_eq!(
            baseline.metadata_policy,
            Some(MetadataPolicy::PreserveSupported)
        );
        if format == ImageKind::Png {
            assert_eq!(
                baseline.options,
                EngineOptions::from([
                    ("effort".into(), 2.into()),
                    ("interlace".into(), false.into())
                ])
            );
        } else {
            assert!(baseline.options.is_empty());
        }
        let resolved = prepare(&request(None, None), format);
        if format.is_supported() {
            assert_eq!(resolved.unwrap().configuration().engine_id(), expected);
        } else {
            assert_eq!(
                resolved.unwrap_err().code,
                ProcessingErrorCode::UnavailableEngine
            );
        }
    }
    let oxipng = engine_schemas()
        .into_iter()
        .find(|engine| engine.capability.id == "oxipng")
        .unwrap();
    assert_eq!(
        oxipng
            .capability
            .options
            .iter()
            .find(|option| option.id == "effort")
            .unwrap()
            .default_value,
        3.into()
    );
}

#[test]
fn caller_values_override_baseline_and_baseline_overrides_engine_defaults() {
    let baseline = prepare(&request(None, None), ImageKind::Png).unwrap();
    assert_eq!(baseline.configuration().options()["effort"], 2.into());
    let mut supplied = request(None, None);
    supplied
        .configuration
        .options
        .insert("effort".into(), 0.into());
    supplied
        .configuration
        .options
        .insert("interlace".into(), true.into());
    let prepared = prepare(&supplied, ImageKind::Png).unwrap();
    assert_eq!(prepared.configuration().options()["effort"], 0.into());
    assert_eq!(prepared.configuration().options()["interlace"], true.into());
    supplied
        .configuration
        .options
        .insert("interlace".into(), false.into());
    assert_eq!(
        prepare(&supplied, ImageKind::Png)
            .unwrap()
            .configuration()
            .options()["interlace"],
        false.into()
    );
}

#[test]
fn changing_engine_excludes_unrelated_baseline_options_and_uses_selected_defaults() {
    let png_encoder = prepare(
        &request(Some(ImageKind::Png), Some("image-png")),
        ImageKind::Jpeg,
    )
    .unwrap();
    assert!(png_encoder.configuration().options().is_empty());
    assert_eq!(
        png_encoder.configuration().metadata_policy(),
        MetadataPolicy::PreserveSupported
    );
    let jpeg_encoder = prepare(
        &request(Some(ImageKind::Jpeg), Some("image-jpeg")),
        ImageKind::Png,
    )
    .unwrap();
    assert_eq!(jpeg_encoder.configuration().options()["quality"], 84.into());
}

#[test]
fn identity_versions_and_options_fail_without_fallback() {
    let mut supplied = request(None, Some("oxipng"));
    supplied.configuration.engine_schema_version = None;
    assert_eq!(
        prepare(&supplied, ImageKind::Png).unwrap_err().code,
        ProcessingErrorCode::InvalidConfiguration
    );
    supplied.configuration.engine_id = None;
    supplied.configuration.engine_schema_version = Some(1);
    assert_eq!(
        prepare(&supplied, ImageKind::Png).unwrap_err().code,
        ProcessingErrorCode::InvalidConfiguration
    );
    supplied.configuration.engine_id = Some("oxipng".into());
    supplied.configuration.engine_schema_version = Some(2);
    let error = prepare(&supplied, ImageKind::Png).unwrap_err();
    assert_eq!(
        error.code,
        ProcessingErrorCode::UnsupportedEngineSchemaVersion
    );
    assert_eq!(error.context.engine_id.as_deref(), Some("oxipng"));
    assert_eq!(error.context.engine_schema_version, Some(2));
    supplied.configuration.schema_version = 2;
    assert_eq!(
        prepare(&supplied, ImageKind::Png).unwrap_err().code,
        ProcessingErrorCode::UnsupportedConfigurationVersion
    );
    let mut unknown = request(None, Some("image-png"));
    unknown
        .configuration
        .options
        .insert("effort".into(), 2.into());
    let error = prepare(&unknown, ImageKind::Png).unwrap_err();
    assert_eq!(error.code, ProcessingErrorCode::UnknownOption);
    assert_eq!(error.context.option.as_deref(), Some("effort"));
    unknown = request(None, Some("oxipng"));
    unknown
        .configuration
        .options
        .insert("effort".into(), 7.into());
    assert_eq!(
        prepare(&unknown, ImageKind::Png).unwrap_err().code,
        ProcessingErrorCode::InvalidOption
    );
}

#[test]
fn toml_json_and_prepared_snapshots_share_canonical_names_and_values() {
    let source = "outputFormat = 'webp'\n[configuration]\nschemaVersion = 1\nengineId = 'image-webp'\nengineSchemaVersion = 1\nmetadataPolicy = 'removeAncillary'\n";
    let parsed = ProcessingRequest::from_toml(source).unwrap();
    assert_eq!(
        ProcessingRequest::from_toml(&parsed.to_toml().unwrap()).unwrap(),
        parsed
    );
    let serialized = serde_json::to_value(&parsed).unwrap();
    assert_eq!(serialized["outputFormat"], "webp");
    assert_eq!(
        serialized["configuration"]["metadataPolicy"],
        "removeAncillary"
    );
    let prepared = prepare(&parsed, ImageKind::Png).unwrap();
    let restored: PreparedProcessing =
        serde_json::from_value(serde_json::to_value(&prepared).unwrap()).unwrap();
    assert_eq!(restored, prepared);
    let default = prepare(&request(None, None), ImageKind::Png).unwrap();
    let serialized = serde_json::to_value(default).unwrap();
    assert!(serialized.get("outputFormat").is_none());
    assert_eq!(
        serialized["configuration"]["metadataPolicy"],
        "preserveSupported"
    );
    let engines = serde_json::to_value(engine_schemas()).unwrap();
    assert!(engines
        .as_array()
        .unwrap()
        .iter()
        .all(|engine| { engine["capability"]["metadataPolicies"][0] == "preserveSupported" }));
}

#[test]
fn deserialized_prepared_jobs_cannot_refill_missing_options_or_bypass_validation() {
    let prepared = prepare(&request(None, None), ImageKind::Png).unwrap();
    let mut value = serde_json::to_value(prepared).unwrap();
    value["configuration"]["options"]
        .as_object_mut()
        .unwrap()
        .remove("effort");
    let incomplete: PreparedProcessing = serde_json::from_value(value).unwrap();
    assert_eq!(
        process_prepared(png(), &incomplete).unwrap_err().code,
        ProcessingErrorCode::MissingOption
    );
}

#[test]
fn an_omitted_target_uses_actual_bytes_without_reinterpreting_queued_settings() {
    let prepared = prepare(&request(None, None), ImageKind::Png).unwrap();
    assert_eq!(
        process_prepared(png(), &prepared).unwrap().output_format,
        ImageKind::Png
    );
    assert_eq!(
        process_prepared(&jpeg(50), &prepared).unwrap_err().code,
        ProcessingErrorCode::UnsupportedOutputFormat
    );
    let explicit = prepare(&request(Some(ImageKind::Png), None), ImageKind::Png).unwrap();
    assert_eq!(
        process_prepared(&jpeg(50), &explicit)
            .unwrap()
            .output_format,
        ImageKind::Png
    );
}

#[test]
fn bytes_and_file_wrapper_return_outputs_without_diagnostics_or_publication() {
    let supplied = request(None, None);
    let output = process(png(), &supplied).unwrap();
    assert_eq!(output.output_format, ImageKind::Png);
    assert!(output.diagnostics.is_none());
    assert_eq!(
        image::load_from_memory(&output.output_bytes)
            .unwrap()
            .to_rgba8(),
        image::load_from_memory(png()).unwrap().to_rgba8()
    );
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("misleading.jpg");
    std::fs::write(&path, png()).unwrap();
    assert_eq!(
        process_file(&path, &supplied).unwrap().output_format,
        ImageKind::Png
    );
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    let failure = process_file(directory.path().join("missing.png"), &supplied).unwrap_err();
    assert_eq!(failure.code, ProcessingErrorCode::Io);
    let restored: ProcessingError =
        serde_json::from_value(serde_json::to_value(&failure).unwrap()).unwrap();
    assert_eq!(failure, restored);
}

#[test]
fn identical_and_larger_candidates_are_returned() {
    let input = jpeg(10);
    assert_eq!(
        process(&input, &request(None, None)).unwrap().output_bytes,
        input
    );
    let bmp = process(&input, &request(Some(ImageKind::Bmp), Some("image-bmp"))).unwrap();
    assert!(bmp.output_bytes.len() > input.len());
    image::load_from_memory(&bmp.output_bytes).unwrap();
    let mut supplied = request(None, Some("image-jpeg"));
    supplied
        .configuration
        .options
        .insert("quality".into(), 100.into());
    let recoded = process(&input, &supplied).unwrap();
    assert!(recoded.output_bytes.len() > input.len());
    image::load_from_memory(&recoded.output_bytes).unwrap();
}

#[test]
fn property_loss_does_not_independently_reject_conversion() {
    let transparent = RgbaImage::from_pixel(8, 8, Rgba([20, 40, 60, 80]));
    let mut input = Vec::new();
    DynamicImage::ImageRgba8(transparent)
        .write_with_encoder(PngEncoder::new(&mut input))
        .unwrap();
    let output = process(&input, &request(Some(ImageKind::Jpeg), Some("image-jpeg"))).unwrap();
    assert_eq!(output.output_format, ImageKind::Jpeg);
    assert_eq!(
        image::load_from_memory(&output.output_bytes)
            .unwrap()
            .width(),
        8
    );
    let mut animation = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut animation);
        for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            encoder
                .encode_frame(image::Frame::new(RgbaImage::from_pixel(8, 8, Rgba(color))))
                .unwrap();
        }
    }
    let output = process(
        &animation,
        &request(Some(ImageKind::Png), Some("image-png")),
    )
    .unwrap();
    image::load_from_memory(&output.output_bytes).unwrap();
}

#[test]
fn metadata_policy_is_executed_by_the_selected_adapter() {
    let payload = b"Squo processing metadata test";
    let mut source = jpeg(70);
    let mut segment = vec![0xff, 0xfe];
    segment.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    segment.extend_from_slice(payload);
    source.splice(2..2, segment);
    let mut supplied = request(None, Some("image-jpeg"));
    let preserved = process(&source, &supplied).unwrap();
    assert!(preserved
        .output_bytes
        .windows(payload.len())
        .any(|bytes| bytes == payload));
    supplied.configuration.metadata_policy = Some(MetadataPolicy::RemoveAncillary);
    let stripped = process(&source, &supplied).unwrap();
    assert!(!stripped
        .output_bytes
        .windows(payload.len())
        .any(|bytes| bytes == payload));
    image::load_from_memory(&stripped.output_bytes).unwrap();

    let mut png_metadata = Vec::new();
    let mut encoder = PngEncoder::new(&mut png_metadata);
    encoder.set_exif_metadata(payload.to_vec()).unwrap();
    RgbImage::from_pixel(8, 8, Rgb([1, 2, 3]))
        .write_with_encoder(encoder)
        .unwrap();
    let mut supplied = request(None, None);
    supplied.configuration.metadata_policy = Some(MetadataPolicy::RemoveAncillary);
    let stripped = process(&png_metadata, &supplied).unwrap();
    assert!(!stripped
        .output_bytes
        .windows(payload.len())
        .any(|bytes| bytes == payload));
}

#[test]
fn schema_cases_match_runtime_preparation() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("schema-cases.json")).unwrap();
    let schema = processing_request_schema();
    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft4)
        .build(&schema)
        .unwrap();
    for case in cases {
        assert_eq!(
            validator.is_valid(&case["request"]),
            case["accepted"].as_bool().unwrap(),
            "editor schema: {}",
            case["name"]
        );
        let accepted = serde_json::from_value::<ProcessingRequest>(case["request"].clone())
            .map(|request| prepare(&request, ImageKind::Png).is_ok())
            .unwrap_or(false);
        assert_eq!(
            accepted,
            case["accepted"].as_bool().unwrap(),
            "{}",
            case["name"]
        );
    }
}

#[test]
fn shipped_editor_schema_matches_the_core_generator() {
    let shipped: Value =
        serde_json::from_str(include_str!("../schemas/processing-request.schema.json")).unwrap();
    assert_eq!(
        shipped,
        processing_request_schema(),
        "regenerate the editor schema after changing core definitions"
    );
}

#[test]
fn malformed_sources_and_incompatible_identity_adapters_have_structured_errors() {
    assert_eq!(
        prepare(
            &request(Some(ImageKind::Jpeg), Some("original-jpeg")),
            ImageKind::Png
        )
        .unwrap_err()
        .code,
        ProcessingErrorCode::UnsupportedConversion
    );
    assert_eq!(
        process(b"not an image", &request(None, None))
            .unwrap_err()
            .code,
        ProcessingErrorCode::InvalidInput
    );
    let error = process(
        png(),
        &request(Some(ImageKind::Jpeg), Some("original-jpeg")),
    )
    .unwrap_err();
    assert_eq!(error.code, ProcessingErrorCode::UnsupportedConversion);
    assert_eq!(error.context.engine_id.as_deref(), Some("original-jpeg"));
}

#[test]
fn registered_adapters_conform_to_the_shared_processing_contract() {
    for schema in engine_schemas() {
        let engine = &schema.capability;
        let format = ImageKind::from_capability_id(&engine.output_format).unwrap();
        let request = request(Some(format), Some(&engine.id));
        let technical = serde_json::to_value(engine).unwrap();
        assert!(technical.get("label").is_none());
        for option in technical["options"].as_array().unwrap() {
            assert!(option.get("label").is_none());
            assert!(option.get("help").is_none());
        }
        if !schema.available {
            assert_eq!(
                prepare(&request, format).unwrap_err().code,
                ProcessingErrorCode::UnavailableEngine
            );
            continue;
        }
        // Original JPEG XR requires an existing JPEG XR container; its platform
        // validation is covered by the WIC and malformed-input tests.
        if format == ImageKind::JpegXr {
            continue;
        }
        // Exercise every advertised input route. Do not infer input preparation
        // from an adapter name or assume that all encoders consume PNG pixels.
        for source in capabilities().input_formats {
            if !source
                .output_formats
                .iter()
                .any(|output| output.engine_ids.contains(&engine.id))
            {
                continue;
            }
            let source_format = ImageKind::from_capability_id(&source.id).unwrap();
            if source_format == ImageKind::JpegXr {
                continue; // No portable encoder fixture for this container.
            }
            let mut input = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(32, 32)
                .write_to(
                    &mut input,
                    image::ImageFormat::from_extension(source_format.extension()).unwrap(),
                )
                .unwrap();
            let input = input.into_inner();
            let prepared = prepare(&request, source_format).unwrap();
            let result = process_prepared(&input, &prepared).unwrap();
            assert_eq!(
                result.output_format, format,
                "{} from {}",
                engine.id, source.id
            );
            assert_eq!(
                validate_output_bytes(&result.output_bytes, format).unwrap(),
                (32, 32),
                "{} from {}",
                engine.id,
                source.id
            );
            if validate_transformed_processing(&prepared).is_ok() {
                let pixels = transform_input(
                    &input,
                    &TransformOptions {
                        resize: ResizeMode::Fit {
                            max_width: 8,
                            max_height: 8,
                        },
                        ..Default::default()
                    },
                )
                .unwrap();
                let result =
                    process_transformed(&pixels, &prepared, &ProcessingControls::default())
                        .unwrap();
                assert_eq!(
                    validate_output_bytes(&result.output_bytes, format).unwrap(),
                    (8, 8),
                    "{}",
                    engine.id
                );
            }
        }
    }
}

#[test]
fn oxipng_honors_requested_settings_even_without_size_savings() {
    let mut input = Vec::new();
    RgbImage::from_pixel(1, 1, Rgb([20, 40, 60]))
        .write_with_encoder(PngEncoder::new(&mut input))
        .unwrap();
    let mut supplied = request(None, None);
    supplied
        .configuration
        .options
        .insert("effort".into(), 0.into());
    let original = process(&input, &supplied).unwrap().output_bytes;
    assert_eq!(original[28], 0, "PNG IHDR interlace flag");
    supplied
        .configuration
        .options
        .insert("interlace".into(), true.into());
    let candidate = process(&original, &supplied).unwrap().output_bytes;
    assert_eq!(
        candidate[28], 1,
        "native size fallback must not undo requested interlace"
    );
    assert!(candidate.len() >= original.len());
    assert_eq!(
        image::load_from_memory(&candidate).unwrap().to_rgba8(),
        image::load_from_memory(&original).unwrap().to_rgba8()
    );
}

#[test]
fn raster_tool_composes_with_the_selected_encoder_and_shared_options() {
    let options = TransformOptions {
        resize: ResizeMode::Fit {
            max_width: 7,
            max_height: 5,
        },
        ..Default::default()
    };
    let transformed = transform_input(png(), &options).unwrap();
    let mut supplied = request(Some(ImageKind::Png), Some("oxipng"));
    supplied
        .configuration
        .options
        .insert("interlace".into(), true.into());
    let prepared = prepare(&supplied, ImageKind::Png).unwrap();
    let result = process_transformed(
        &transformed,
        &prepared,
        &ProcessingControls {
            codec_timeout_ms: Some(2_000),
        },
    )
    .unwrap();
    assert_eq!(
        result.output_bytes[28], 1,
        "selected encoder options apply after resize"
    );
    assert_eq!(
        validate_output_bytes(&result.output_bytes, ImageKind::Png).unwrap(),
        (5, 5)
    );
    assert!(result.diagnostics.is_none());
    let invalid = prepare(
        &request(Some(ImageKind::Jpeg), Some("original-jpeg")),
        ImageKind::Jpeg,
    )
    .unwrap();
    assert_eq!(
        validate_transformed_processing(&invalid).unwrap_err().code,
        ProcessingErrorCode::UnsupportedConversion
    );
}

#[test]
fn raster_tool_fit_preserves_aspect_ratio_and_never_upscales() {
    let mut input = Vec::new();
    RgbImage::from_pixel(400, 200, Rgb([10, 20, 30]))
        .write_with_encoder(PngEncoder::new(&mut input))
        .unwrap();
    let prepared = prepare(&request(None, Some("image-png")), ImageKind::Png).unwrap();
    for (bound, expected_dimensions) in [(100, (100, 50)), (800, (400, 200))] {
        let raster = transform_input(
            &input,
            &TransformOptions {
                resize: ResizeMode::Fit {
                    max_width: bound,
                    max_height: bound,
                },
                ..Default::default()
            },
        )
        .unwrap();
        let output =
            process_transformed(&raster, &prepared, &ProcessingControls::default()).unwrap();
        assert_eq!(
            validate_output_bytes(&output.output_bytes, ImageKind::Png).unwrap(),
            expected_dimensions
        );
    }
}

#[test]
fn raster_tool_percentage_keeps_tiny_images_nonempty_and_previews_use_shared_errors() {
    let mut input = Vec::new();
    RgbImage::from_pixel(8, 8, Rgb([10, 20, 30]))
        .write_with_encoder(PngEncoder::new(&mut input))
        .unwrap();
    let prepared = prepare(&request(None, Some("image-png")), ImageKind::Png).unwrap();
    let raster = transform_input(
        &input,
        &TransformOptions {
            resize: ResizeMode::Percentage { percent: 1 },
            ..Default::default()
        },
    )
    .unwrap();
    let output = process_transformed(&raster, &prepared, &ProcessingControls::default()).unwrap();
    assert_eq!(
        validate_output_bytes(&output.output_bytes, ImageKind::Png).unwrap(),
        (1, 1)
    );
    let preview = render_preview_png(&input, ImageKind::Png, 4, 4).unwrap();
    assert_eq!(
        validate_output_bytes(&preview, ImageKind::Png).unwrap(),
        (4, 4)
    );
    let error = render_preview_png(b"broken", ImageKind::Png, 4, 4).unwrap_err();
    assert_eq!(error.code, ProcessingErrorCode::InvalidInput);
    assert_eq!(
        serde_json::from_value::<ProcessingError>(serde_json::to_value(&error).unwrap()).unwrap(),
        error
    );
}

#[test]
fn raster_tool_keeps_color_profile_independently_from_personal_metadata() {
    use image::ImageDecoder;
    let icc = b"Squo fixture ICC";
    let exif = b"Squo fixture EXIF";
    let mut bytes = Vec::new();
    let mut encoder = PngEncoder::new(&mut bytes);
    encoder.set_icc_profile(icc.to_vec()).unwrap();
    encoder.set_exif_metadata(exif.to_vec()).unwrap();
    RgbImage::from_pixel(8, 8, Rgb([10, 20, 30]))
        .write_with_encoder(encoder)
        .unwrap();
    let prepared = prepare(&request(None, Some("image-png")), ImageKind::Png).unwrap();
    for (remove_personal_metadata, keep_color_profile) in [(true, true), (false, false)] {
        let transformed = transform_input(
            &bytes,
            &TransformOptions {
                resize: ResizeMode::Percentage { percent: 50 },
                remove_personal_metadata,
                keep_color_profile,
            },
        )
        .unwrap();
        let result =
            process_transformed(&transformed, &prepared, &ProcessingControls::default()).unwrap();
        let mut decoder = image::ImageReader::with_format(
            std::io::Cursor::new(result.output_bytes),
            image::ImageFormat::Png,
        )
        .into_decoder()
        .unwrap();
        assert_eq!(
            decoder.icc_profile().unwrap().as_deref(),
            keep_color_profile.then_some(icc.as_slice())
        );
        assert_eq!(
            decoder.exif_metadata().unwrap().as_deref(),
            (!remove_personal_metadata).then_some(exif.as_slice())
        );
        assert_eq!(decoder.dimensions(), (4, 4));
    }
}

#[test]
fn resize_wire_shape_is_canonical_and_rejects_obsolete_snapshots() {
    let expected = ResizeMode::Fit {
        max_width: 32,
        max_height: 16,
    };
    assert_eq!(
        serde_json::from_value::<ResizeMode>(
            serde_json::json!({"mode":"fit","maxWidth":32,"maxHeight":16})
        )
        .unwrap(),
        expected
    );
    assert!(serde_json::from_value::<ResizeMode>(
        serde_json::json!({"mode":"fit","max_width":32,"max_height":16})
    )
    .is_err());
    assert_eq!(
        serde_json::to_value(expected).unwrap(),
        serde_json::json!({"mode":"fit","maxWidth":32,"maxHeight":16})
    );
    assert!(serde_json::from_value::<TransformOptions>(
        serde_json::json!({"resize":{"mode":"original"},"unknown":true})
    )
    .is_err());
    assert!(validate_transform_options(&TransformOptions {
        resize: ResizeMode::Percentage { percent: 0 },
        ..Default::default()
    })
    .is_err());
}
