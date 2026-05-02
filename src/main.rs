#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const EXTS: &[&str] = &["jpg", "jpeg", "png"];
const GENERIC_READ: GENERIC_ACCESS_RIGHTS = GENERIC_ACCESS_RIGHTS(0x80000000);

struct App {
    d2d: ID2D1Factory,
    wic: IWICImagingFactory,
    target: Option<ID2D1HwndRenderTarget>,
    bitmap: Option<ID2D1Bitmap>,
    files: Vec<PathBuf>,
    idx: usize,
    fit: bool,
    zoom: f32,
    pan: (f32, f32),
    drag: Option<(i32, i32, f32, f32)>,
    img: (f32, f32),
}

impl App {
    fn new(path: &PathBuf) -> Result<Self> {
        let d2d: ID2D1Factory =
            unsafe { D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let wic: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };
        let mut a = App {
            d2d,
            wic,
            target: None,
            bitmap: None,
            files: vec![],
            idx: 0,
            fit: true,
            zoom: 1.0,
            pan: (0.0, 0.0),
            drag: None,
            img: (0.0, 0.0),
        };
        a.scan_dir(path);
        Ok(a)
    }

    fn scan_dir(&mut self, path: &PathBuf) {
        let parent = path.parent().unwrap_or(std::path::Path::new("."));
        let mut files: Vec<PathBuf> = std::fs::read_dir(parent)
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| {
                        p.extension()
                            .and_then(|e| e.to_str())
                            .map(|e| EXTS.iter().any(|x| x.eq_ignore_ascii_case(e)))
                            .unwrap_or(false)
                    })
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        self.idx = files
            .iter()
            .position(|p| std::fs::canonicalize(p).map(|c| c == canon).unwrap_or(false))
            .unwrap_or(0);
        self.files = files;
        if self.files.is_empty() {
            self.files.push(path.clone());
        }
    }

    fn load_current(&mut self) -> Result<()> {
        let path = &self.files[self.idx];
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let decoder = unsafe {
            self.wic.CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )?
        };
        let frame = unsafe { decoder.GetFrame(0)? };
        let conv: IWICFormatConverter = unsafe { self.wic.CreateFormatConverter()? };
        let src: IWICBitmapSource = frame.cast()?;
        unsafe {
            conv.Initialize(
                &src,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )?;
        }
        let mut w = 0u32;
        let mut h = 0u32;
        unsafe {
            conv.GetSize(&mut w, &mut h)?;
        }
        self.img = (w as f32, h as f32);
        if let Some(target) = &self.target {
            let conv_src: IWICBitmapSource = conv.cast()?;
            let bmp = unsafe { target.CreateBitmapFromWicBitmap(&conv_src, None)? };
            self.bitmap = Some(bmp);
        }
        self.fit = true;
        self.pan = (0.0, 0.0);
        Ok(())
    }

    fn ensure_target(&mut self, hwnd: HWND, w: u32, h: u32) -> Result<()> {
        if self.target.is_some() {
            return Ok(());
        }
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 0.0,
            dpiY: 0.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: w,
                height: h,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let target = unsafe { self.d2d.CreateHwndRenderTarget(&rt_props, &hwnd_props)? };
        self.target = Some(target);
        Ok(())
    }

    fn render(&mut self, hwnd: HWND) -> Result<()> {
        let mut rc = RECT::default();
        unsafe {
            GetClientRect(hwnd, &mut rc)?;
        }
        let cw = (rc.right - rc.left) as u32;
        let ch = (rc.bottom - rc.top) as u32;
        if cw == 0 || ch == 0 {
            return Ok(());
        }
        self.ensure_target(hwnd, cw, ch)?;
        if self.bitmap.is_none() {
            self.load_current()?;
        }
        let target = self.target.as_ref().unwrap();
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            }));
            if let Some(bmp) = &self.bitmap {
                let (iw, ih) = self.img;
                let (cw_f, ch_f) = (cw as f32, ch as f32);
                let scale = if self.fit {
                    (cw_f / iw).min(ch_f / ih).min(1.0)
                } else {
                    self.zoom
                };
                let dw = iw * scale;
                let dh = ih * scale;
                let dx = (cw_f - dw) * 0.5 + self.pan.0;
                let dy = (ch_f - dh) * 0.5 + self.pan.1;
                let dest = D2D_RECT_F {
                    left: dx,
                    top: dy,
                    right: dx + dw,
                    bottom: dy + dh,
                };
                target.DrawBitmap(
                    bmp,
                    Some(&dest),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
            let r = target.EndDraw(None, None);
            if r.is_err() {
                self.target = None;
                self.bitmap = None;
            }
        }
        Ok(())
    }

    fn step(&mut self, dir: i32) {
        if self.files.is_empty() {
            return;
        }
        let n = self.files.len() as i32;
        let i = (self.idx as i32 + dir).rem_euclid(n);
        self.idx = i as usize;
        self.bitmap = None;
    }

    fn reset_fit(&mut self) {
        self.fit = true;
        self.pan = (0.0, 0.0);
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = RefCell::new(None);
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        let _ = app.render(hwnd);
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_SIZE => {
                let w = (lp.0 & 0xFFFF) as u32;
                let h = ((lp.0 >> 16) & 0xFFFF) as u32;
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        if let Some(t) = &app.target {
                            let _ = t.Resize(&D2D_SIZE_U {
                                width: w,
                                height: h,
                            });
                        }
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_KEYDOWN => {
                let key = wp.0 as u16;
                let mut redraw = false;
                let mut close = false;
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        if key == VK_ESCAPE.0 {
                            close = true;
                        } else if key == VK_LEFT.0 {
                            app.step(-1);
                            redraw = true;
                        } else if key == VK_RIGHT.0 {
                            app.step(1);
                            redraw = true;
                        } else if key == VK_F.0 {
                            app.reset_fit();
                            redraw = true;
                        }
                    }
                });
                if close {
                    let _ = DestroyWindow(hwnd);
                }
                if redraw {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as i16) as f32 / 120.0;
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        let cur = if app.fit {
                            let mut rc = RECT::default();
                            let _ = GetClientRect(hwnd, &mut rc);
                            let cw = (rc.right - rc.left) as f32;
                            let ch = (rc.bottom - rc.top) as f32;
                            (cw / app.img.0).min(ch / app.img.1).min(1.0)
                        } else {
                            app.zoom
                        };
                        let factor = 1.15_f32.powf(delta);
                        app.zoom = (cur * factor).clamp(0.05, 32.0);
                        app.fit = false;
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        app.drag = Some((x, y, app.pan.0, app.pan.1));
                    }
                });
                SetCapture(hwnd);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut redraw = false;
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        if let Some((sx, sy, px, py)) = app.drag {
                            app.pan = (px + (x - sx) as f32, py + (y - sy) as f32);
                            app.fit = false;
                            redraw = true;
                        }
                    }
                });
                if redraw {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        app.drag = None;
                    }
                });
                let _ = ReleaseCapture();
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        unsafe {
            MessageBoxW(None, w!("Usage: qv <image>"), w!("qv"), MB_OK);
        }
        return Ok(());
    }
    let path = PathBuf::from(&args[1]);
    if !path.exists() {
        unsafe {
            MessageBoxW(None, w!("File not found"), w!("qv"), MB_OK);
        }
        return Ok(());
    }

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let app = App::new(&path)?;
    APP.with(|a| *a.borrow_mut() = Some(app));

    unsafe {
        let hinst: HMODULE = GetModuleHandleW(None)?;
        let class_name = w!("qvWindow");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let title: Vec<u16> = path
            .file_name()
            .unwrap_or_default()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1024,
            768,
            None,
            None,
            hinst,
            None,
        )?;

        let _ = UpdateWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    Ok(())
}
