#[cfg(windows)]
use crate::wic;
use crate::{ProcessingError, ProcessingErrorCode};
use image::ImageFormat;
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImageKind {
    Png,
    Jpeg,
    #[serde(rename = "webp")]
    WebP,
    Gif,
    Bmp,
    Tiff,
    #[serde(rename = "jpeg-xr")]
    JpegXr,
}

impl ImageKind {
    pub const fn all() -> &'static [Self] {
        &[
            Self::Png,
            Self::Jpeg,
            Self::WebP,
            Self::Gif,
            Self::Bmp,
            Self::Tiff,
            Self::JpegXr,
        ]
    }

    /// Whether this build can inspect and execute the format.
    pub const fn is_supported(self) -> bool {
        !matches!(self, Self::JpegXr) || cfg!(windows)
    }

    pub const fn capability_id(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::WebP => "webp",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
            Self::Tiff => "tiff",
            Self::JpegXr => "jpeg-xr",
        }
    }

    pub fn from_capability_id(id: &str) -> Option<Self> {
        Self::all()
            .iter()
            .copied()
            .find(|kind| kind.capability_id() == id)
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::WebP => "webp",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
            Self::Tiff => "tiff",
            Self::JpegXr => "jxr",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::WebP => "WebP",
            Self::Gif => "GIF",
            Self::Bmp => "BMP",
            Self::Tiff => "TIFF",
            Self::JpegXr => "JPEG XR",
        }
    }

    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "webp" => Some(Self::WebP),
            "gif" => Some(Self::Gif),
            "bmp" => Some(Self::Bmp),
            "tif" | "tiff" => Some(Self::Tiff),
            "jxr" | "wdp" | "hdp" => Some(Self::JpegXr),
            _ => None,
        }
    }

    pub fn from_magic(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Some(Self::Png);
        }

        if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            return Some(Self::Jpeg);
        }
        if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
            return Some(Self::WebP);
        }
        if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            return Some(Self::Gif);
        }
        if bytes.starts_with(b"BM") {
            return Some(Self::Bmp);
        }
        if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
            return Some(Self::Tiff);
        }
        if bytes.starts_with(b"II\xbc\x01") || bytes.starts_with(b"MM\x01\xbc") {
            return Some(Self::JpegXr);
        }

        None
    }
}

pub fn detect_path_kind(path: &Path) -> Option<ImageKind> {
    path.extension()
        .and_then(|extension| extension.to_str())
        .and_then(ImageKind::from_extension)
}

pub fn validate_bytes(bytes: &[u8], expected: ImageKind) -> Result<(u32, u32), ProcessingError> {
    let detected = ImageKind::from_magic(bytes).ok_or_else(|| {
        ProcessingError::new(
            ProcessingErrorCode::InvalidInput,
            "file content is not a supported image",
        )
    })?;
    if detected != expected {
        return Err(ProcessingError::new(
            ProcessingErrorCode::InvalidInput,
            format!(
                "file content is {} but {} was expected",
                detected.label(),
                expected.label()
            ),
        ));
    }
    dimensions(bytes, expected)
}

/// Publication validation decodes pixels as well as checking the header. Intake
/// can use `validate_bytes` when it only needs format and dimensions.
pub fn validate_output_bytes(
    bytes: &[u8],
    expected: ImageKind,
) -> Result<(u32, u32), ProcessingError> {
    let invalid_output = |mut error: ProcessingError| {
        error.code = ProcessingErrorCode::InvalidOutput;
        error
    };
    let dimensions = validate_bytes(bytes, expected).map_err(invalid_output)?;
    if let Some(format) = raster_format(expected) {
        image::ImageReader::with_format(Cursor::new(bytes), format)
            .decode()
            .map_err(|error| {
                ProcessingError::new(ProcessingErrorCode::InvalidOutput, error.to_string())
            })?;
    } else {
        #[cfg(windows)]
        wic::validate_pixels(bytes).map_err(invalid_output)?;
    }
    Ok(dimensions)
}

pub(crate) fn raster_format(kind: ImageKind) -> Option<ImageFormat> {
    match kind {
        ImageKind::Png => Some(ImageFormat::Png),
        ImageKind::Jpeg => Some(ImageFormat::Jpeg),
        ImageKind::WebP => Some(ImageFormat::WebP),
        ImageKind::Gif => Some(ImageFormat::Gif),
        ImageKind::Bmp => Some(ImageFormat::Bmp),
        ImageKind::Tiff => Some(ImageFormat::Tiff),
        ImageKind::JpegXr => None,
    }
}

pub(crate) fn dimensions(bytes: &[u8], kind: ImageKind) -> Result<(u32, u32), ProcessingError> {
    if kind == ImageKind::JpegXr {
        #[cfg(windows)]
        {
            return wic::dimensions(bytes).map_err(|mut error| {
                error.code = ProcessingErrorCode::InvalidInput;
                error
            });
        }
        #[cfg(not(windows))]
        {
            return Err(ProcessingError::new(
                ProcessingErrorCode::UnsupportedConversion,
                "JPEG XR requires Windows Imaging Component",
            ));
        }
    }

    let format = raster_format(kind).expect("JPEG XR handled above");
    image::ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|error| ProcessingError::new(ProcessingErrorCode::InvalidInput, error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_formats() {
        for (kind, extension, magic) in [
            (ImageKind::Png, "PNG", b"\x89PNG\r\n\x1a\nrest".as_slice()),
            (ImageKind::Jpeg, "jpeg", b"\xff\xd8\xff\xe0".as_slice()),
            (
                ImageKind::WebP,
                "webp",
                b"RIFF\x10\0\0\0WEBPrest".as_slice(),
            ),
            (ImageKind::Gif, "gif", b"GIF89arest".as_slice()),
            (ImageKind::Bmp, "bmp", b"BMrest".as_slice()),
            (ImageKind::Tiff, "TIFF", b"II*\0rest".as_slice()),
            (ImageKind::JpegXr, "wdp", b"II\xbc\x01rest".as_slice()),
        ] {
            assert_eq!(ImageKind::from_extension(extension), Some(kind));
            assert_eq!(ImageKind::from_magic(magic), Some(kind));
        }
        assert_eq!(ImageKind::from_magic(b"not an image"), None);
    }

    #[test]
    fn optional_validation_uses_shared_errors_and_checks_expected_format_and_pixels() {
        let png = include_bytes!("../../../fixtures/test.png");
        let error = validate_bytes(png, ImageKind::Jpeg).unwrap_err();
        assert_eq!(error.code, ProcessingErrorCode::InvalidInput);
        assert!(error.message.contains("PNG"));
        assert_eq!(validate_bytes(png, ImageKind::Png).unwrap(), (32, 32));
        assert_eq!(
            validate_output_bytes(png, ImageKind::Jpeg)
                .unwrap_err()
                .code,
            ProcessingErrorCode::InvalidOutput
        );

        let mut truncated = Vec::new();
        image::DynamicImage::new_rgb8(32, 32)
            .write_to(&mut Cursor::new(&mut truncated), image::ImageFormat::Bmp)
            .unwrap();
        truncated.truncate(truncated.len() - 30);
        assert_eq!(
            validate_bytes(&truncated, ImageKind::Bmp).unwrap(),
            (32, 32)
        );
        let error = validate_output_bytes(&truncated, ImageKind::Bmp).unwrap_err();
        assert_eq!(error.code, ProcessingErrorCode::InvalidOutput);
        assert_eq!(
            serde_json::from_str::<ProcessingError>(&serde_json::to_string(&error).unwrap())
                .unwrap(),
            error
        );
    }
}
