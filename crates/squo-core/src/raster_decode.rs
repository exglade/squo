use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageResult};

pub(crate) struct DecodedRaster {
    pub image: DynamicImage,
    pub icc: Option<Vec<u8>>,
    pub exif: Option<Vec<u8>>,
}

/// Normalize display orientation before any pixel-space operation. Metadata
/// selection must not change appearance, and retained EXIF must not rotate twice.
pub(crate) fn decode_oriented(
    mut decoder: impl ImageDecoder,
    keep_icc: bool,
    keep_exif: bool,
) -> ImageResult<DecodedRaster> {
    let orientation = decoder.orientation()?;
    let icc = if keep_icc {
        decoder.icc_profile()?
    } else {
        None
    };
    let mut exif = if keep_exif {
        decoder.exif_metadata()?
    } else {
        None
    };
    if let Some(exif) = &mut exif {
        let _ = Orientation::remove_from_exif_chunk(exif);
    }
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(DecodedRaster { image, icc, exif })
}
