//! Shared WIC decode helpers for the viewer, thumbnails and printing.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;

const GENERIC_READ: GENERIC_ACCESS_RIGHTS = GENERIC_ACCESS_RIGHTS(0x80000000);

/// An opened image file. Sizes are as displayed, i.e. after applying the EXIF
/// orientation; pixels are only decoded by `decode`.
pub struct Image {
    frame: IWICBitmapSource,
    /// EXIF orientation, 1-8.
    orientation: u16,
}

impl Image {
    pub fn open(wic: &IWICImagingFactory, path: &Path) -> Result<Self> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let frame = wic
                .CreateDecoderFromFilename(
                    PCWSTR(wide.as_ptr()),
                    None,
                    GENERIC_READ,
                    WICDecodeMetadataCacheOnLoad,
                )?
                .GetFrame(0)?;
            let orientation = exif_orientation(&frame);
            Ok(Image { frame: frame.cast()?, orientation })
        }
    }

    /// Displayed size; an image with an empty dimension is an error.
    pub fn size(&self) -> Result<(u32, u32)> {
        let (mut w, mut h) = (0u32, 0u32);
        unsafe { self.frame.GetSize(&mut w, &mut h)? };
        if w == 0 || h == 0 {
            return Err(E_FAIL.into());
        }
        Ok(self.swap(w, h))
    }

    /// Upright 32bpp premultiplied BGRA (what Direct2D wants), optionally
    /// scaled to the given displayed size.
    pub fn decode(
        &self,
        wic: &IWICImagingFactory,
        size: Option<(u32, u32)>,
    ) -> Result<IWICBitmapSource> {
        unsafe {
            let mut src = self.frame.clone();
            if let Some((w, h)) = size {
                let (w, h) = self.swap(w.max(1), h.max(1));
                let scaler = wic.CreateBitmapScaler()?;
                scaler.Initialize(&src, w, h, WICBitmapInterpolationModeFant)?;
                src = scaler.cast()?;
            }
            let conv = wic.CreateFormatConverter()?;
            conv.Initialize(
                &src,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )?;
            if self.orientation == 1 {
                return conv.cast(); // stays lazy, no extra copy
            }
            let (mut w, mut h) = (0u32, 0u32);
            conv.GetSize(&mut w, &mut h)?;
            let mut stored = vec![0u8; w as usize * h as usize * 4];
            conv.CopyPixels(std::ptr::null(), w * 4, &mut stored)?;
            let upright = orient(&stored, w as usize, h as usize, self.orientation);
            let (w, h) = self.swap(w, h);
            wic.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppPBGRA, w * 4, &upright)?
                .cast()
        }
    }

    /// Convert between stored and displayed dimensions.
    fn swap(&self, w: u32, h: u32) -> (u32, u32) {
        if self.orientation >= 5 { (h, w) } else { (w, h) }
    }
}

/// EXIF orientation tag (1-8); 1 (upright) if missing or invalid.
unsafe fn exif_orientation(frame: &IWICBitmapFrameDecode) -> u16 {
    let read = || -> Result<u16> {
        let mut value = PROPVARIANT::default();
        frame
            .GetMetadataQueryReader()?
            .GetMetadataByName(w!("/app1/ifd/{ushort=274}"), &mut value)?;
        u16::try_from(&value)
    };
    read().ok().filter(|o| (1..=8).contains(o)).unwrap_or(1)
}

/// Reorder stored 32bpp pixels (`w` x `h`) so that the image is upright.
/// Orientations 5-8 swap width and height.
fn orient(src: &[u8], w: usize, h: usize, orientation: u16) -> Vec<u8> {
    let (dw, dh) = if orientation >= 5 { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(src.len());
    for y in 0..dh {
        for x in 0..dw {
            let (sx, sy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                8 => (w - 1 - y, x),
                _ => (x, y),
            };
            out.extend_from_slice(&src[(sy * w + sx) * 4..][..4]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orients_all_exif_values() {
        // Stored 3x2:  1 2 3
        //              4 5 6
        let src: Vec<u8> = (1..=6u8).flat_map(|v| [v; 4]).collect();
        let run = |o| orient(&src, 3, 2, o).chunks(4).map(|p| p[0]).collect::<Vec<_>>();
        assert_eq!(run(1), [1, 2, 3, 4, 5, 6]);
        assert_eq!(run(2), [3, 2, 1, 6, 5, 4]);
        assert_eq!(run(3), [6, 5, 4, 3, 2, 1]);
        assert_eq!(run(4), [4, 5, 6, 1, 2, 3]);
        // Now 2 wide, 3 high.
        assert_eq!(run(5), [1, 4, 2, 5, 3, 6]);
        assert_eq!(run(6), [4, 1, 5, 2, 6, 3]);
        assert_eq!(run(7), [6, 3, 5, 2, 4, 1]);
        assert_eq!(run(8), [3, 6, 2, 5, 1, 4]);
    }
}
