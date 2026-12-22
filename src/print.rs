//! Print one image: system print dialog, then fit-to-page on a single page.

use std::path::Path;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Storage::Xps::*;
use windows::Win32::UI::Controls::Dialogs::*;

use crate::wic;

/// Shows the print dialog and prints `path`. `Ok(())` also covers "cancelled".
/// Runs a modal message loop: the caller must not hold the APP borrow.
pub fn print_image(owner: HWND, factory: &IWICImagingFactory, path: &Path) -> Result<()> {
    unsafe {
        let mut pd = PRINTDLGW {
            lStructSize: std::mem::size_of::<PRINTDLGW>() as u32,
            hwndOwner: owner,
            Flags: PD_RETURNDC
                | PD_NOPAGENUMS
                | PD_NOSELECTION
                | PD_USEDEVMODECOPIESANDCOLLATE,
            nCopies: 1,
            ..Default::default()
        };
        let ok = PrintDlgW(&mut pd).as_bool();
        // The dialog hands over ownership of both memory blocks.
        for h in [pd.hDevMode, pd.hDevNames] {
            if !h.0.is_null() {
                let _ = GlobalFree(h);
            }
        }
        if !ok {
            let code = CommDlgExtendedError();
            // 0 = cancelled; the dialog itself already reports a missing printer.
            if code.0 == 0 || code == PDERR_NODEFAULTPRN {
                return Ok(());
            }
            return Err(Error::new(E_FAIL, format!("PrintDlg: 0x{:04X}", code.0)));
        }
        let hdc = pd.hDC;
        let result = print_to_dc(hdc, factory, path);
        let _ = DeleteDC(hdc);
        result
    }
}

unsafe fn print_to_dc(hdc: HDC, factory: &IWICImagingFactory, path: &Path) -> Result<()> {
    let page = (GetDeviceCaps(hdc, HORZRES), GetDeviceCaps(hdc, VERTRES));
    let dpi = (GetDeviceCaps(hdc, LOGPIXELSX), GetDeviceCaps(hdc, LOGPIXELSY));

    // Decode before StartDoc so a broken file never produces an empty job.
    let src = wic::open(factory, path)?;
    let (iw, ih) = wic::size(&src)?;
    let rotate = (iw > ih) != (page.0 > page.1) && iw != ih;
    let (rw, rh) = if rotate { (ih, iw) } else { (iw, ih) };
    let dest = fit_page((rw, rh), page, dpi);

    // No point in spooling more pixels than the printer can put on the page.
    let (tw, th) = if rotate { (dest.3, dest.2) } else { (dest.2, dest.3) };
    let (pw, ph) = (iw.min(tw as u32).max(1), ih.min(th as u32).max(1));
    let src = if (pw, ph) == (iw, ih) {
        src
    } else {
        wic::scale(factory, &src, pw, ph)?
    };
    let src = wic::to_pbgra(factory, &src)?;
    let mut pixels = vec![0u8; pw as usize * ph as usize * 4];
    src.CopyPixels(std::ptr::null(), pw * 4, &mut pixels)?;
    let (dib, dw, dh) = to_dib(&pixels, pw as usize, ph as usize, rotate);

    let name: Vec<u16> = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let doc = DOCINFOW {
        cbSize: std::mem::size_of::<DOCINFOW>() as i32,
        lpszDocName: PCWSTR(name.as_ptr()),
        ..Default::default()
    };
    if StartDocW(hdc, &doc) <= 0 {
        let e = GetLastError();
        // "Print to PDF" asks for a file name here; cancelling is no error.
        return if e == ERROR_CANCELLED { Ok(()) } else { Err(gdi_error("StartDoc")) };
    }
    if StartPage(hdc) <= 0 {
        AbortDoc(hdc);
        return Err(gdi_error("StartPage"));
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: dw as i32,
            biHeight: dh as i32, // positive: bottom-up, understood by every driver
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    SetStretchBltMode(hdc, HALFTONE);
    let lines = StretchDIBits(
        hdc,
        dest.0,
        dest.1,
        dest.2,
        dest.3,
        0,
        0,
        dw as i32,
        dh as i32,
        Some(dib.as_ptr() as *const _),
        &bmi,
        DIB_RGB_COLORS,
        SRCCOPY,
    );
    if lines <= 0 {
        AbortDoc(hdc);
        return Err(gdi_error("StretchDIBits"));
    }
    if EndPage(hdc) <= 0 {
        AbortDoc(hdc);
        return Err(gdi_error("EndPage"));
    }
    if EndDoc(hdc) <= 0 {
        return Err(gdi_error("EndDoc"));
    }
    Ok(())
}

fn gdi_error(what: &str) -> Error {
    Error::new(E_FAIL, format!("{what} failed"))
}

/// Largest centred `(x, y, w, h)` on the page that keeps the image's aspect
/// ratio, honouring printers with different horizontal and vertical DPI.
fn fit_page(img: (u32, u32), page: (i32, i32), dpi: (i32, i32)) -> (i32, i32, i32, i32) {
    let (dx, dy) = (dpi.0.max(1) as f64, dpi.1.max(1) as f64);
    let (iw, ih) = (img.0 as f64, img.1 as f64);
    let scale = (page.0 as f64 / dx / iw).min(page.1 as f64 / dy / ih);
    let w = ((iw * scale * dx).round() as i32).max(1);
    let h = ((ih * scale * dy).round() as i32).max(1);
    ((page.0 - w) / 2, (page.1 - h) / 2, w, h)
}

/// Turn top-down premultiplied BGRA into a bottom-up 32bpp DIB: flattened onto
/// white paper and optionally rotated 90° clockwise. Returns (bits, w, h).
fn to_dib(src: &[u8], w: usize, h: usize, rotate: bool) -> (Vec<u8>, usize, usize) {
    let (dw, dh) = if rotate { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(src.len());
    for y in (0..dh).rev() {
        for x in 0..dw {
            let (sx, sy) = if rotate { (y, h - 1 - x) } else { (x, y) };
            let p = &src[(sy * w + sx) * 4..][..4];
            let white = 255 - p[3];
            out.extend_from_slice(&[
                p[0].saturating_add(white),
                p[1].saturating_add(white),
                p[2].saturating_add(white),
                0,
            ]);
        }
    }
    (out, dw, dh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_and_centres_on_page() {
        assert_eq!(fit_page((100, 100), (1000, 2000), (300, 300)), (0, 500, 1000, 1000));
        assert_eq!(fit_page((4000, 1000), (1000, 2000), (300, 300)), (0, 875, 1000, 250));
    }

    #[test]
    fn fit_respects_non_square_dpi() {
        // Twice as many dots vertically: a square image needs twice the rows.
        assert_eq!(fit_page((10, 10), (600, 2400), (300, 600)), (0, 600, 600, 1200));
    }

    #[test]
    fn dib_is_bottom_up_and_flattened_on_white() {
        // 1x2: opaque (1,2,3) above fully transparent.
        let (bits, w, h) = to_dib(&[1, 2, 3, 255, 0, 0, 0, 0], 1, 2, false);
        assert_eq!((w, h), (1, 2));
        assert_eq!(bits, [255, 255, 255, 0, 1, 2, 3, 0]);
    }

    #[test]
    fn dib_rotates_clockwise() {
        // Row [A B]; clockwise puts A on top, so bottom-up storage is B, A.
        let (bits, w, h) = to_dib(&[1, 1, 1, 255, 2, 2, 2, 255], 2, 1, true);
        assert_eq!((w, h), (1, 2));
        assert_eq!(bits, [2, 2, 2, 0, 1, 1, 1, 0]);
        // Column A over B; clockwise gives the row [B A].
        let (bits, w, h) = to_dib(&[1, 1, 1, 255, 2, 2, 2, 255], 1, 2, true);
        assert_eq!((w, h), (2, 1));
        assert_eq!(bits, [2, 2, 2, 0, 1, 1, 1, 0]);
    }
}
