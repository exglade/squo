use crate::{ProcessingError, ProcessingErrorCode};
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ResizeMode {
    #[default]
    Original,
    Percentage {
        percent: u32,
    },
    Fit {
        max_width: u32,
        max_height: u32,
    },
}

impl ResizeMode {
    pub(crate) fn validate(self) -> Result<(), ProcessingError> {
        let valid = match self {
            Self::Original => true,
            Self::Percentage { percent } => (1..=100).contains(&percent),
            Self::Fit {
                max_width,
                max_height,
            } => max_width > 0 && max_height > 0,
        };
        if valid {
            Ok(())
        } else {
            Err(ProcessingError::new(
                ProcessingErrorCode::InvalidConfiguration,
                "Resize settings are outside the supported range",
            ))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct TransformOptions {
    pub resize: ResizeMode,
    pub remove_personal_metadata: bool,
    pub keep_color_profile: bool,
}

impl Default for TransformOptions {
    fn default() -> Self {
        Self {
            resize: ResizeMode::Original,
            remove_personal_metadata: false,
            keep_color_profile: true,
        }
    }
}

pub(crate) fn resize_image(
    image: DynamicImage,
    resize: ResizeMode,
) -> Result<DynamicImage, ProcessingError> {
    resize.validate()?;
    let (width, height) = image.dimensions();
    let (target_width, target_height) = match resize {
        ResizeMode::Original => (width, height),
        ResizeMode::Percentage { percent } => (
            (u64::from(width) * u64::from(percent) / 100).max(1) as u32,
            (u64::from(height) * u64::from(percent) / 100).max(1) as u32,
        ),
        ResizeMode::Fit {
            max_width,
            max_height,
        } => {
            if width <= max_width && height <= max_height {
                (width, height)
            } else {
                let scale =
                    (max_width as f64 / width as f64).min(max_height as f64 / height as f64);
                (
                    (width as f64 * scale).round().max(1.0) as u32,
                    (height as f64 * scale).round().max(1.0) as u32,
                )
            }
        }
    };
    if (target_width, target_height) == (width, height) {
        Ok(image)
    } else {
        Ok(image.resize_exact(target_width, target_height, FilterType::Lanczos3))
    }
}
