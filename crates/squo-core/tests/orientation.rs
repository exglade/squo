use image::codecs::{jpeg::JpegEncoder, png::PngEncoder};
use image::metadata::Orientation;
use image::{ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Rgb, RgbImage};
use squo_core::*;
use std::io::Cursor;

const ICC: &[u8] = b"Squo orientation fixture profile";
const COMMENT: &[u8] = b"Squo JPEG comment";

fn exif(orientation: u8, big_endian: bool) -> Vec<u8> {
    if big_endian {
        let mut bytes = b"MM\x00\x2a\x00\x00\x00\x08\x00\x02\x01\x12\x00\x03\x00\x00\x00\x01\x00\x01\x00\x00\x01\x0e\x00\x02\x00\x00\x00\x04Squo\x00\x00\x00\x00".to_vec();
        bytes[19] = orientation;
        bytes
    } else {
        let mut bytes = b"II\x2a\x00\x08\x00\x00\x00\x02\x00\x12\x01\x03\x00\x01\x00\x00\x00\x01\x00\x00\x00\x0e\x01\x02\x00\x04\x00\x00\x00Squo\x00\x00\x00\x00".to_vec();
        bytes[18] = orientation;
        bytes
    }
}

fn jpeg(orientation: u8, big_endian: bool, padded: bool) -> Vec<u8> {
    let image = RgbImage::from_fn(80, 40, |x, y| match (x < 40, y < 20) {
        (true, true) => Rgb([240, 20, 30]),
        (false, true) => Rgb([20, 240, 30]),
        (true, false) => Rgb([20, 30, 240]),
        (false, false) => Rgb([240, 230, 20]),
    });
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 100);
    encoder
        .set_exif_metadata(exif(orientation, big_endian))
        .unwrap();
    encoder.set_icc_profile(ICC.to_vec()).unwrap();
    encoder.encode_image(&image).unwrap();
    let mut comment = vec![0xff, 0xfe];
    comment.extend_from_slice(&((COMMENT.len() + 2) as u16).to_be_bytes());
    comment.extend_from_slice(COMMENT);
    bytes.splice(2..2, comment);
    if padded {
        // Legal marker fill bytes before COM, APP1/EXIF, and APP2/ICC.
        let mut cursor = 2;
        while bytes[cursor] == 0xff && bytes[cursor + 1] != 0xda {
            let marker = bytes[cursor + 1];
            let length = u16::from_be_bytes([bytes[cursor + 2], bytes[cursor + 3]]) as usize;
            if matches!(marker, 0xfe | 0xe1 | 0xe2) {
                bytes.insert(cursor, 0xff);
                cursor += 1;
            }
            cursor += length + 2;
        }
    }
    bytes
}

fn request(format: ImageKind, engine: &str, metadata: MetadataPolicy) -> ProcessingRequest {
    ProcessingRequest {
        output_format: Some(format),
        configuration: ProcessingConfiguration {
            engine_id: Some(engine.into()),
            engine_schema_version: Some(1),
            metadata_policy: Some(metadata),
            ..Default::default()
        },
    }
}

fn corners(image: &RgbImage) -> [Rgb<u8>; 4] {
    [
        (2, 2),
        (image.width() - 3, 2),
        (2, image.height() - 3),
        (image.width() - 3, image.height() - 3),
    ]
    .map(|(x, y)| *image.get_pixel(x, y))
}

fn assert_displayed_pixels(source: &[u8], output: &[u8], orientation: u8) {
    let source = image::load_from_memory(source).unwrap().to_rgb8();
    let output = image::load_from_memory(output).unwrap().to_rgb8();
    let expected_dimensions = if orientation >= 5 { (40, 80) } else { (80, 40) };
    assert_eq!(output.dimensions(), expected_dimensions);
    let order = match orientation {
        1 => [0, 1, 2, 3],
        2 => [1, 0, 3, 2],
        3 => [3, 2, 1, 0],
        4 => [2, 3, 0, 1],
        5 => [0, 2, 1, 3],
        6 => [2, 0, 3, 1],
        7 => [3, 1, 2, 0],
        8 => [1, 3, 0, 2],
        _ => unreachable!(),
    };
    let original = corners(&source);
    assert_eq!(corners(&output), order.map(|index| original[index]));
}

#[test]
fn previews_apply_rotations_and_mirrors_before_fitting() {
    for orientation in 1..=8 {
        let source = jpeg(orientation, false, false);
        let preview = render_preview_png(&source, ImageKind::Jpeg, 100, 100).unwrap();
        assert_displayed_pixels(&source, &preview, orientation);
    }
    let preview = render_preview_png(&jpeg(6, true, false), ImageKind::Jpeg, 20, 80).unwrap();
    assert_eq!(
        validate_output_bytes(&preview, ImageKind::Png).unwrap(),
        (20, 40)
    );
}

#[test]
fn transforms_preserve_display_orientation_independently_of_metadata_selection() {
    let prepared = prepare(
        &request(
            ImageKind::Png,
            "image-png",
            MetadataPolicy::PreserveSupported,
        ),
        ImageKind::Jpeg,
    )
    .unwrap();
    for big_endian in [false, true] {
        for orientation in 1..=8 {
            let source = jpeg(orientation, big_endian, false);
            for remove_personal_metadata in [false, true] {
                let transformed = transform_input(
                    &source,
                    &TransformOptions {
                        remove_personal_metadata,
                        ..Default::default()
                    },
                )
                .unwrap();
                let result =
                    process_transformed(&transformed, &prepared, &ProcessingControls::default())
                        .unwrap();
                assert_displayed_pixels(&source, &result.output_bytes, orientation);
                let mut decoder =
                    ImageReader::with_format(Cursor::new(&result.output_bytes), ImageFormat::Png)
                        .into_decoder()
                        .unwrap();
                assert_eq!(decoder.orientation().unwrap(), Orientation::NoTransforms);
                assert_eq!(decoder.icc_profile().unwrap().as_deref(), Some(ICC));
                let expected_exif = (!remove_personal_metadata).then(|| exif(1, big_endian));
                assert_eq!(decoder.exif_metadata().unwrap(), expected_exif);
            }
        }
    }
    let transformed = transform_input(
        &jpeg(6, false, false),
        &TransformOptions {
            resize: ResizeMode::Fit {
                max_width: 20,
                max_height: 80,
            },
            ..Default::default()
        },
    )
    .unwrap();
    let result =
        process_transformed(&transformed, &prepared, &ProcessingControls::default()).unwrap();
    assert_eq!(
        validate_output_bytes(&result.output_bytes, ImageKind::Png).unwrap(),
        (20, 40)
    );
}

#[test]
fn raster_encoders_normalize_orientation_even_when_output_cannot_retain_exif() {
    let source = jpeg(6, false, false);
    for (format, engine) in [
        (ImageKind::Png, "image-png"),
        (ImageKind::Png, "oxipng"),
        (ImageKind::Jpeg, "image-jpeg"),
        (ImageKind::WebP, "image-webp"),
        (ImageKind::Gif, "image-gif"),
        (ImageKind::Bmp, "image-bmp"),
    ] {
        for metadata in [
            MetadataPolicy::PreserveSupported,
            MetadataPolicy::RemoveAncillary,
        ] {
            let result = process(&source, &request(format, engine, metadata)).unwrap();
            assert_eq!(
                validate_output_bytes(&result.output_bytes, format).unwrap(),
                (40, 80),
                "{engine}: {metadata:?}"
            );
            let mut decoder = ImageReader::new(Cursor::new(&result.output_bytes))
                .with_guessed_format()
                .unwrap()
                .into_decoder()
                .unwrap();
            assert_eq!(decoder.orientation().unwrap(), Orientation::NoTransforms);
            if format == ImageKind::Png {
                assert_displayed_pixels(&source, &result.output_bytes, 6);
            }
        }
    }
}

#[test]
fn padded_jpeg_markers_retain_exif_icc_and_comments_without_double_rotation() {
    for big_endian in [false, true] {
        let source = jpeg(6, big_endian, true);
        let mut decoder = ImageReader::with_format(Cursor::new(&source), ImageFormat::Jpeg)
            .into_decoder()
            .unwrap();
        assert_eq!(decoder.orientation().unwrap(), Orientation::Rotate90);
        let result = process(
            &source,
            &request(
                ImageKind::Jpeg,
                "image-jpeg",
                MetadataPolicy::PreserveSupported,
            ),
        )
        .unwrap();
        let mut decoder =
            ImageReader::with_format(Cursor::new(&result.output_bytes), ImageFormat::Jpeg)
                .into_decoder()
                .unwrap();
        assert_eq!(decoder.dimensions(), (40, 80));
        assert_eq!(decoder.orientation().unwrap(), Orientation::NoTransforms);
        assert_eq!(decoder.exif_metadata().unwrap(), Some(exif(1, big_endian)));
        assert_eq!(decoder.icc_profile().unwrap().as_deref(), Some(ICC));
        assert!(result
            .output_bytes
            .windows(COMMENT.len())
            .any(|bytes| bytes == COMMENT));
    }
}

fn png_chunk(output: &mut Vec<u8>, name: &[u8; 4], payload: &[u8]) {
    output.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    output.extend_from_slice(name);
    output.extend_from_slice(payload);
    let mut checksum = crc32fast::Hasher::new();
    checksum.update(name);
    checksum.update(payload);
    output.extend_from_slice(&checksum.finalize().to_be_bytes());
}

fn idat(png: &[u8]) -> Vec<u8> {
    let mut cursor = 8;
    let mut data = Vec::new();
    while cursor + 12 <= png.len() {
        let length = u32::from_be_bytes(png[cursor..cursor + 4].try_into().unwrap()) as usize;
        if &png[cursor + 4..cursor + 8] == b"IDAT" {
            data.extend_from_slice(&png[cursor + 8..cursor + 8 + length]);
        }
        cursor += length + 12;
    }
    data
}

#[test]
fn native_png_stripping_retains_only_orientation_without_flattening_animation() {
    use image::codecs::png::PngDecoder;
    use image::AnimationDecoder;
    let supplied = request(ImageKind::Png, "oxipng", MetadataPolicy::RemoveAncillary);
    let mut base = Vec::new();
    let image = image::load_from_memory(&jpeg(1, false, false))
        .unwrap()
        .to_rgb8();
    image
        .write_with_encoder(PngEncoder::new(&mut base))
        .unwrap();
    for orientation in 1..=8 {
        let mut input = base[..33].to_vec();
        png_chunk(&mut input, b"eXIf", &exif(orientation, false));
        input.extend_from_slice(&base[33..]);
        let result = process(&input, &supplied).unwrap();
        let mut decoder = PngDecoder::new(Cursor::new(&result.output_bytes)).unwrap();
        assert_eq!(decoder.orientation().unwrap().to_exif(), orientation);
        assert_eq!(decoder.dimensions(), (80, 40));
        let retained = decoder.exif_metadata().unwrap();
        if orientation == 1 {
            assert!(retained.is_none());
        } else {
            let retained = retained.unwrap();
            assert_eq!(retained.len(), 26, "only one orientation entry may remain");
            assert!(!retained.windows(4).any(|bytes| bytes == b"Squo"));
        }
        assert_eq!(
            image::load_from_memory(&result.output_bytes)
                .unwrap()
                .to_rgb8(),
            image
        );
    }
    let mut second = Vec::new();
    RgbImage::from_pixel(80, 40, Rgb([40, 60, 80]))
        .write_with_encoder(PngEncoder::new(&mut second))
        .unwrap();
    let mut animated = base[..33].to_vec();
    png_chunk(&mut animated, b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]);
    png_chunk(&mut animated, b"eXIf", &exif(6, false));
    let frame_control = |sequence: u32| {
        let mut data = sequence.to_be_bytes().to_vec();
        data.extend_from_slice(&80u32.to_be_bytes());
        data.extend_from_slice(&40u32.to_be_bytes());
        data.extend_from_slice(&[0; 8]);
        data.extend_from_slice(&[0, 1, 0, 10, 0, 0]);
        data
    };
    png_chunk(&mut animated, b"fcTL", &frame_control(0));
    png_chunk(&mut animated, b"IDAT", &idat(&base));
    png_chunk(&mut animated, b"fcTL", &frame_control(1));
    png_chunk(
        &mut animated,
        b"fdAT",
        &[2u32.to_be_bytes().as_slice(), &idat(&second)].concat(),
    );
    png_chunk(&mut animated, b"IEND", &[]);
    let expected = PngDecoder::new(Cursor::new(&animated))
        .unwrap()
        .apng()
        .unwrap()
        .into_frames()
        .collect_frames()
        .unwrap();
    assert_eq!(expected.len(), 2);
    let result = process(&animated, &supplied).unwrap();
    let mut decoder = PngDecoder::new(Cursor::new(&result.output_bytes)).unwrap();
    assert_eq!(decoder.orientation().unwrap(), Orientation::Rotate90);
    let actual = decoder
        .apng()
        .unwrap()
        .into_frames()
        .collect_frames()
        .unwrap();
    assert_eq!(actual.len(), 2);
    for (actual, expected) in actual.iter().zip(&expected) {
        assert_eq!(actual.buffer(), expected.buffer());
        assert_eq!(actual.delay(), expected.delay());
    }
}
