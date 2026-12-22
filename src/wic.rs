//! Shared WIC decode helpers for the viewer, thumbnails and printing.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;

const GENERIC_READ: GENERIC_ACCESS_RIGHTS = GENERIC_ACCESS_RIGHTS(0x80000000);

/// Open an image and return its first frame; pixels are not decoded yet.
pub fn open(wic: &IWICImagingFactory, path: &Path) -> Result<IWICBitmapSource> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        wic.CreateDecoderFromFilename(
            PCWSTR(wide.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnLoad,
        )?
        .GetFrame(0)?
        .cast()
    }
}

/// Pixel size; an image with an empty dimension is an error.
pub fn size(src: &IWICBitmapSource) -> Result<(u32, u32)> {
    let (mut w, mut h) = (0u32, 0u32);
    unsafe { src.GetSize(&mut w, &mut h)? };
    if w == 0 || h == 0 {
        return Err(E_FAIL.into());
    }
    Ok((w, h))
}

pub fn scale(
    wic: &IWICImagingFactory,
    src: &IWICBitmapSource,
    w: u32,
    h: u32,
) -> Result<IWICBitmapSource> {
    unsafe {
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(src, w.max(1), h.max(1), WICBitmapInterpolationModeFant)?;
        scaler.cast()
    }
}

/// Convert to 32bpp premultiplied BGRA (what Direct2D wants).
pub fn to_pbgra(wic: &IWICImagingFactory, src: &IWICBitmapSource) -> Result<IWICBitmapSource> {
    unsafe {
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(
            src,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeMedianCut,
        )?;
        conv.cast()
    }
}
