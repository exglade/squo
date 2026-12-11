use crate::{ProcessingError, ProcessingErrorCode};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmapFrameDecode,
    IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};

pub(crate) fn dimensions(bytes: &[u8]) -> Result<(u32, u32), ProcessingError> {
    with_frame(bytes, |_, frame| {
        let mut width = 0;
        let mut height = 0;
        unsafe { frame.GetSize(&mut width, &mut height) }.map_err(wic_error)?;
        Ok((width, height))
    })
}

pub(crate) fn validate_pixels(bytes: &[u8]) -> Result<(), ProcessingError> {
    with_frame(bytes, |factory, frame| {
        let mut width = 0;
        let mut height = 0;
        unsafe { frame.GetSize(&mut width, &mut height) }.map_err(wic_error)?;
        let invalid_size = || {
            ProcessingError::new(
                ProcessingErrorCode::InvalidOutput,
                "Image dimensions exceed the pixel validation limits",
            )
        };
        let stride = width.checked_mul(4).ok_or_else(invalid_size)?;
        let rect_width = i32::try_from(width).map_err(|_| invalid_size())?;
        let rows = i32::try_from(height).map_err(|_| invalid_size())?;
        let mut row = Vec::new();
        row.try_reserve_exact(stride as usize)
            .map_err(|_| invalid_size())?;
        row.resize(stride as usize, 0);
        let converter = unsafe { factory.CreateFormatConverter() }.map_err(wic_error)?;
        unsafe {
            converter.Initialize(
                frame,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
        }
        .map_err(wic_error)?;
        for y in 0..rows {
            let rect = WICRect {
                X: 0,
                Y: y,
                Width: rect_width,
                Height: 1,
            };
            unsafe { converter.CopyPixels(&rect, stride, &mut row) }.map_err(wic_error)?;
        }
        Ok(())
    })
}

fn with_frame<T>(
    bytes: &[u8],
    inspect: impl FnOnce(&IWICImagingFactory, &IWICBitmapFrameDecode) -> Result<T, ProcessingError>,
) -> Result<T, ProcessingError> {
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| {
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                    .map_err(wic_error)?;
            let stream = factory.CreateStream().map_err(wic_error)?;
            stream.InitializeFromMemory(bytes).map_err(wic_error)?;
            let decoder = factory
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
                .map_err(wic_error)?;
            let frame = decoder.GetFrame(0).map_err(wic_error)?;
            inspect(&factory, &frame)
        })();
        if initialized {
            CoUninitialize();
        }
        result
    }
}

fn wic_error(error: windows::core::Error) -> ProcessingError {
    ProcessingError::new(ProcessingErrorCode::DecodeFailed, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_xr_executes_the_advertised_original_byte_contract() {
        use crate::{ImageKind, ProcessingConfiguration, ProcessingRequest};
        use windows::Win32::Graphics::Imaging::{
            GUID_ContainerFormatWmp, GUID_WICPixelFormat24bppBGR, WICBitmapEncoderNoCache,
        };
        struct ComInitialization;
        impl Drop for ComInitialization {
            fn drop(&mut self) {
                unsafe {
                    CoUninitialize();
                }
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sample.jxr");
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let _com = ComInitialization;
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
            let stream = factory.CreateStream().unwrap();
            stream
                .InitializeFromFilename(&windows::core::HSTRING::from(path.as_os_str()), 0x40000000)
                .unwrap();
            let encoder = factory
                .CreateEncoder(&GUID_ContainerFormatWmp, std::ptr::null())
                .unwrap();
            encoder
                .Initialize(&stream, WICBitmapEncoderNoCache)
                .unwrap();
            let mut frame = None;
            let mut options = None;
            encoder.CreateNewFrame(&mut frame, &mut options).unwrap();
            let frame = frame.unwrap();
            frame.Initialize(options.as_ref()).unwrap();
            frame.SetSize(16, 8).unwrap();
            let mut format = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut format).unwrap();
            assert_eq!(format, GUID_WICPixelFormat24bppBGR);
            let pixels: Vec<u8> = (0..16 * 8)
                .flat_map(|index| [(index * 13) as u8, (index * 7) as u8, (index * 3) as u8])
                .collect();
            frame.WritePixels(8, 16 * 3, &pixels).unwrap();
            frame.Commit().unwrap();
            encoder.Commit().unwrap();
        }
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(crate::detect_format(&bytes).unwrap(), ImageKind::JpegXr);
        assert_eq!(
            crate::validate_bytes(&bytes, ImageKind::JpegXr).unwrap(),
            (16, 8)
        );
        assert_eq!(
            crate::validate_output_bytes(&bytes, ImageKind::JpegXr).unwrap(),
            (16, 8)
        );
        let result = crate::process(
            &bytes,
            &ProcessingRequest {
                output_format: None,
                configuration: ProcessingConfiguration::default(),
            },
        )
        .unwrap();
        assert_eq!(result.output_format, ImageKind::JpegXr);
        assert_eq!(result.output_bytes, bytes);
    }

    #[test]
    fn pixel_validation_accepts_valid_images_and_rejects_truncated_images() {
        let mut bytes = Vec::new();
        image::DynamicImage::new_rgb8(32, 32)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Bmp,
            )
            .unwrap();
        validate_pixels(&bytes).unwrap();
        bytes.truncate(bytes.len() - 30);
        assert_eq!(
            crate::validate_bytes(&bytes, crate::ImageKind::Bmp).unwrap(),
            (32, 32)
        );
        assert!(validate_pixels(&bytes).is_err());
    }
}
