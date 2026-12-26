#![windows_subsystem = "windows"]

mod tags;
mod settings;
mod settings_edit;
mod app_settings;
mod print;
mod wic;

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use windows::core::*;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const EXTS: &[&str] = &["jpg", "jpeg", "png"];
const WM_USER_LOAD_NEIGHBORS: u32 = WM_USER + 1;
const WM_USER_LOAD_THUMBS: u32 = WM_USER + 2;
const GALLERY_ROW_H: f32 = 220.0;
const GALLERY_GAP: f32 = 2.0;
/// Filmstrip at the bottom edge: total height and size of one cell.
const STRIP_H: i32 = 84;
const STRIP_CELL_W: f32 = 96.0;
const STRIP_CELL_H: f32 = 72.0;
const STRIP_GAP: f32 = 6.0;
const STRIP_TIMER: usize = 1;
/// Decode time per timer tick before input and painting get their turn again.
const STRIP_BUDGET: std::time::Duration = std::time::Duration::from_millis(30);
/// Strip thumbnails further than this from the current image are dropped.
const STRIP_KEEP: usize = 200;

/// Keyboard shortcuts consumed by the main window for global actions; a tag
/// cannot use these.
pub const RESERVED_SHORTCUTS: &[char] = &['Q', 'B', 'S', 'C', 'G', 'F', 'R'];

const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;

fn pt_in_rect(x: i32, y: i32, r: &RECT) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// One image placed in the justified gallery grid, in content coordinates
/// (y grows downward from 0; scrolling subtracts an offset at draw time).
struct GalleryCell {
    idx: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Lay out images in justified rows (Google-Photos style). Each row is scaled
/// so its images fill `client_w`; the final partial row keeps `target_h` and is
/// left-aligned. `aspects[i]` is width/height of image `i`. `gap` is the
/// horizontal space between images in a row.
fn gallery_layout(aspects: &[f32], client_w: f32, target_h: f32, gap: f32) -> Vec<GalleryCell> {
    let mut cells = Vec::with_capacity(aspects.len());
    let mut y = 0.0_f32;
    let mut i = 0usize;
    while i < aspects.len() {
        // Accumulate images into the current row until it overflows client_w.
        let mut sum_w = 0.0_f32; // summed scaled widths at target_h
        let mut end = i;
        while end < aspects.len() {
            sum_w += aspects[end] * target_h;
            let gaps = (end - i) as f32 * gap;
            end += 1;
            if sum_w + gaps >= client_w {
                break;
            }
        }
        let count = end - i;
        let total_gap = (count.saturating_sub(1)) as f32 * gap;
        let full = sum_w + total_gap >= client_w;
        // Justify full rows to client_w; leave the trailing partial row at 1.0.
        let scale = if full && sum_w > 0.0 {
            (client_w - total_gap) / sum_w
        } else {
            1.0
        };
        let row_h = target_h * scale;
        let mut x = 0.0_f32;
        for (j, &aspect) in (i..end).zip(&aspects[i..end]) {
            let w = aspect * target_h * scale;
            cells.push(GalleryCell { idx: j, x, y, w, h: row_h });
            x += w + gap;
        }
        y += row_h + gap;
        i = end;
    }
    cells
}

/// Visible filmstrip cells as `(image index, left edge)`. The current image is
/// always centred.
fn strip_layout(count: usize, idx: usize, client_w: f32) -> Vec<(usize, f32)> {
    let pitch = STRIP_CELL_W + STRIP_GAP;
    let origin = (client_w - STRIP_CELL_W) * 0.5;
    let side = (client_w.max(0.0) * 0.5 / pitch).ceil() as usize;
    (idx.saturating_sub(side)..count.min(idx + side + 1))
        .map(|i| (i, origin + (i as f32 - idx as f32) * pitch))
        .filter(|&(_, x)| x + STRIP_CELL_W > 0.0 && x < client_w)
        .collect()
}

/// New pan after zooming from `old` to `new` so that the image point under
/// `at` stays put. `at` and `pan` are relative to the centre of the image area.
fn zoom_pan(pan: (f32, f32), at: (f32, f32), old: f32, new: f32) -> (f32, f32) {
    let k = new / old;
    (at.0 - (at.0 - pan.0) * k, at.1 - (at.1 - pan.1) * k)
}

/// A lazily decoded thumbnail. `Failed` keeps broken files from being retried
/// on every repaint.
enum Thumb {
    Pending,
    Failed,
    Ready(ID2D1Bitmap),
}

impl Thumb {
    fn pending(n: usize) -> Vec<Thumb> {
        (0..n).map(|_| Thumb::Pending).collect()
    }
}

struct NodeData {
    path: PathBuf,
    is_dir: bool,
    populated: bool,
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn paths_eq(a: &std::path::Path, b: &std::path::Path) -> bool {
    let ca = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let cb = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    ca == cb
}

unsafe fn tv_insert(
    tree: HWND,
    parent: HTREEITEM,
    label: &str,
    data: NodeData,
    has_children: bool,
) -> HTREEITEM {
    let mut label_w = to_wide(label);
    let boxed = Box::into_raw(Box::new(data)) as isize;
    let item = TVITEMEXW {
        mask: TVIF_TEXT | TVIF_PARAM | TVIF_CHILDREN,
        pszText: PWSTR(label_w.as_mut_ptr()),
        cchTextMax: label_w.len() as i32,
        cChildren: TVITEMEXW_CHILDREN(if has_children { 1 } else { 0 }),
        lParam: LPARAM(boxed),
        ..Default::default()
    };
    let ins = TVINSERTSTRUCTW {
        hParent: parent,
        hInsertAfter: HTREEITEM(-1),
        Anonymous: TVINSERTSTRUCTW_0 { itemex: item },
    };
    let res = SendMessageW(
        tree,
        TVM_INSERTITEMW,
        WPARAM(0),
        LPARAM(&ins as *const _ as isize),
    );
    HTREEITEM(res.0)
}

unsafe fn tv_get_data<'a>(tree: HWND, item: HTREEITEM) -> Option<&'a mut NodeData> {
    let mut tvi = TVITEMW {
        mask: TVIF_PARAM,
        hItem: item,
        ..Default::default()
    };
    let ok = SendMessageW(
        tree,
        TVM_GETITEMW,
        WPARAM(0),
        LPARAM(&mut tvi as *mut _ as isize),
    );
    if ok.0 == 0 || tvi.lParam.0 == 0 {
        return None;
    }
    Some(&mut *(tvi.lParam.0 as *mut NodeData))
}

fn fixed_and_remote_drives() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root = format!("{}:\\", letter);
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let kind = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
        if kind == DRIVE_FIXED || kind == DRIVE_REMOTE {
            out.push(PathBuf::from(&root));
        }
    }
    out
}

#[derive(Clone, Copy)]
struct Layout {
    main_rect: RECT,
    prev_rect: RECT,
    next_rect: RECT,
    /// Empty while the filmstrip is hidden.
    strip_rect: RECT,
}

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
    tree_hwnd: Option<HWND>,
    tree_visible: bool,
    tag_store: tags::TagStore,
    settings: app_settings::AppSettings,
    prev_bitmap: Option<ID2D1Bitmap>,
    prev_img: (f32, f32),
    next_bitmap: Option<ID2D1Bitmap>,
    next_img: (f32, f32),
    neighbors_dirty: bool,
    dwrite: IDWriteFactory,
    text_format: IDWriteTextFormat,
    gallery: bool,
    gallery_scroll: f32,
    gallery_aspect: Vec<f32>,
    gallery_thumbs: Vec<Thumb>,
    strip_thumbs: Vec<Thumb>,
    /// The current file could not be decoded; don't retry on every paint.
    load_failed: bool,
    /// The window title still names the previous image.
    title_dirty: bool,
    /// The last click opened an image from the gallery; ignore the double-click
    /// that may follow, it was not aimed at the viewer.
    swallow_dblclk: bool,
    /// Manual rotation per file in quarter turns clockwise (session only).
    rotations: HashMap<PathBuf, u8>,
}

impl App {
    fn new(path: &PathBuf) -> Result<Self> {
        let d2d: ID2D1Factory =
            unsafe { D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let wic: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };
        let dwrite: IDWriteFactory = unsafe {
            DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)?
        };
        let text_format: IDWriteTextFormat = unsafe {
            dwrite.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                13.0,
                w!(""),
            )?
        };
        unsafe {
            text_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            text_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        let tag_store = tags::TagStore::load(&tags::exe_dir());
        let settings = app_settings::AppSettings::load(&tags::exe_dir());
        let mut a = App {
            d2d,
            wic,
            dwrite,
            text_format,
            target: None,
            bitmap: None,
            files: vec![],
            idx: 0,
            fit: true,
            zoom: 1.0,
            pan: (0.0, 0.0),
            drag: None,
            img: (0.0, 0.0),
            tree_hwnd: None,
            tree_visible: false,
            tag_store,
            settings,
            prev_bitmap: None,
            prev_img: (0.0, 0.0),
            next_bitmap: None,
            next_img: (0.0, 0.0),
            neighbors_dirty: true,
            gallery: false,
            gallery_scroll: 0.0,
            gallery_aspect: vec![],
            gallery_thumbs: vec![],
            strip_thumbs: vec![],
            load_failed: false,
            title_dirty: false,
            swallow_dblclk: false,
            rotations: HashMap::new(),
        };
        a.scan_dir(path);
        Ok(a)
    }

    fn create_tree(&mut self, parent: HWND) -> Result<()> {
        if self.tree_hwnd.is_some() {
            return Ok(());
        }
        let class = w!("SysTreeView32");
        let style = WS_CHILD
            | WS_VISIBLE
            | WINDOW_STYLE((TVS_HASBUTTONS | TVS_SHOWSELALWAYS) as u32);
        let hinst: HMODULE = unsafe { GetModuleHandleW(None)? };
        let tree = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                PCWSTR::null(),
                style,
                0,
                0,
                300,
                600,
                parent,
                None,
                hinst,
                None,
            )?
        };
        self.tree_hwnd = Some(tree);

        unsafe {
            let _ = SetWindowTheme(tree, w!("DarkMode_Explorer"), PCWSTR::null());
            // 0x00BBGGRR — bg #1e1e1e, text #d4d4d4
            SendMessageW(
                tree,
                TVM_SETBKCOLOR,
                WPARAM(0),
                LPARAM(0x001e1e1e),
            );
            SendMessageW(
                tree,
                TVM_SETTEXTCOLOR,
                WPARAM(0),
                LPARAM(0x00d4d4d4),
            );
            SendMessageW(
                tree,
                TVM_SETEXTENDEDSTYLE,
                WPARAM(TVS_EX_DOUBLEBUFFER as usize),
                LPARAM(TVS_EX_DOUBLEBUFFER as isize),
            );
        }

        for drive in fixed_and_remote_drives() {
            let label = drive.to_string_lossy().to_string();
            unsafe {
                let parent_item = tv_insert(
                    tree,
                    HTREEITEM(0),
                    &label,
                    NodeData {
                        path: drive.clone(),
                        is_dir: true,
                        populated: false,
                    },
                    true,
                );
                tv_insert(
                    tree,
                    parent_item,
                    "",
                    NodeData {
                        path: PathBuf::new(),
                        is_dir: false,
                        populated: true,
                    },
                    false,
                );
            }
        }
        unsafe {
            let _ = SetWindowSubclass(tree, Some(tree_subclass), 0, 0);
        }
        Ok(())
    }

    fn populate_node(&mut self, item: HTREEITEM) {
        let tree = match self.tree_hwnd {
            Some(t) => t,
            None => return,
        };
        let (path, already) = unsafe {
            match tv_get_data(tree, item) {
                Some(d) => (d.path.clone(), d.populated),
                None => return,
            }
        };
        if already {
            return;
        }

        let mut folders: Vec<PathBuf> = Vec::new();
        let mut files: Vec<PathBuf> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&path) {
            for entry in rd.flatten() {
                let p = entry.path();
                let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                if is_dir {
                    folders.push(p);
                } else if p
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| EXTS.iter().any(|x| x.eq_ignore_ascii_case(e)))
                    .unwrap_or(false)
                {
                    files.push(p);
                }
            }
        }
        folders.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
        files.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));

        unsafe {
            let mut child = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                WPARAM(TVGN_CHILD as usize),
                LPARAM(item.0),
            );
            while child.0 != 0 {
                let next = SendMessageW(
                    tree,
                    TVM_GETNEXTITEM,
                    WPARAM(TVGN_NEXT as usize),
                    LPARAM(child.0),
                );
                SendMessageW(tree, TVM_DELETEITEM, WPARAM(0), LPARAM(child.0));
                child = next;
            }
        }

        for folder in folders {
            let label = folder
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            unsafe {
                let h = tv_insert(
                    tree,
                    item,
                    &label,
                    NodeData {
                        path: folder.clone(),
                        is_dir: true,
                        populated: false,
                    },
                    true,
                );
                tv_insert(
                    tree,
                    h,
                    "",
                    NodeData {
                        path: PathBuf::new(),
                        is_dir: false,
                        populated: true,
                    },
                    false,
                );
            }
        }
        for file in files {
            let label = file
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            unsafe {
                tv_insert(
                    tree,
                    item,
                    &label,
                    NodeData {
                        path: file,
                        is_dir: false,
                        populated: true,
                    },
                    false,
                );
            }
        }

        unsafe {
            if let Some(d) = tv_get_data(tree, item) {
                d.populated = true;
            }
        }
    }

    fn scan_dir(&mut self, path: &PathBuf) {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty()) // bare "foo.jpg"
            .unwrap_or(std::path::Path::new("."));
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
        if files.is_empty() {
            files.push(path.clone());
        }
        if files != self.files {
            // Folder changed -> drop caches; they are index-parallel to files.
            self.gallery_aspect.clear();
            self.gallery_thumbs.clear();
            self.gallery_scroll = 0.0;
            self.strip_thumbs = Thumb::pending(files.len());
            self.files = files;
        }
    }

    /// Decode a file at full size into a bitmap for the current target.
    fn load_bitmap(&self, idx: usize) -> Result<(ID2D1Bitmap, (f32, f32))> {
        let path = self.files.get(idx).ok_or(E_INVALIDARG)?;
        let target = self.target.as_ref().ok_or(E_FAIL)?;
        let img = wic::Image::open(&self.wic, path)?;
        let (w, h) = img.size()?;
        let mut src = img.decode(&self.wic, None)?;
        let quarter = self.rotations.get(path).copied().unwrap_or(0) % 4;
        let (w, h) = if quarter == 0 {
            (w, h)
        } else {
            let transform = match quarter {
                1 => WICBitmapTransformRotate90,
                2 => WICBitmapTransformRotate180,
                _ => WICBitmapTransformRotate270,
            };
            let rotator = unsafe { self.wic.CreateBitmapFlipRotator()? };
            unsafe { rotator.Initialize(&src, transform)? };
            src = rotator.cast()?;
            if quarter % 2 == 1 { (h, w) } else { (w, h) }
        };
        let bmp = unsafe { target.CreateBitmapFromWicBitmap(&src, None)? };
        Ok((bmp, (w as f32, h as f32)))
    }

    /// Rotate the current image by a quarter turn (session only).
    fn rotate_current(&mut self, clockwise: bool) {
        let Some(path) = self.files.get(self.idx).cloned() else { return };
        let q = self.rotations.entry(path).or_insert(0);
        *q = if clockwise { (*q + 1) % 4 } else { (*q + 3) % 4 };
        self.bitmap = None;
        self.load_failed = false;
        self.neighbors_dirty = true;
        self.load_current();
    }

    fn load_current(&mut self) {
        match self.load_bitmap(self.idx) {
            Ok((bmp, dim)) => {
                self.bitmap = Some(bmp);
                self.img = dim;
            }
            Err(_) => {
                self.img = (0.0, 0.0);
                self.load_failed = true;
            }
        }
        self.reset_fit();
    }

    fn load_neighbors(&mut self) {
        if self.target.is_none() {
            return; // stays dirty; the next paint asks again
        }
        self.prev_bitmap = None;
        self.next_bitmap = None;
        if !self.settings.coverflow_enabled {
            self.neighbors_dirty = false;
            return;
        }
        if self.idx > 0 {
            if let Ok((bmp, dim)) = self.load_bitmap(self.idx - 1) {
                self.prev_bitmap = Some(bmp);
                self.prev_img = dim;
            }
        }
        if self.idx + 1 < self.files.len() {
            if let Ok((bmp, dim)) = self.load_bitmap(self.idx + 1) {
                self.next_bitmap = Some(bmp);
                self.next_img = dim;
            }
        }
        self.neighbors_dirty = false;
    }

    /// Read width/height ratio from image header only (no pixel decode).
    fn image_aspect(&self, path: &std::path::Path) -> Option<f32> {
        let (w, h) = wic::Image::open(&self.wic, path).ok()?.size().ok()?;
        Some(w as f32 / h as f32)
    }

    /// Fill `gallery_aspect` (and matching `gallery_thumbs` slots) once per
    /// folder. Aspect is clamped so a panorama can't dominate a row.
    fn gallery_aspect_scan(&mut self) {
        if !self.gallery_aspect.is_empty() {
            return;
        }
        let aspects: Vec<f32> = self
            .files
            .iter()
            .map(|p| self.image_aspect(p).unwrap_or(1.0).clamp(0.3, 3.0))
            .collect();
        self.gallery_thumbs = Thumb::pending(aspects.len());
        self.gallery_aspect = aspects;
    }

    /// Decode a thumbnail scaled to fit `max_w` x `max_h` via a WIC scaler.
    fn load_thumb(&self, idx: usize, max_w: f32, max_h: f32) -> Thumb {
        let load = || -> Result<ID2D1Bitmap> {
            let path = self.files.get(idx).ok_or(E_INVALIDARG)?;
            let target = self.target.as_ref().ok_or(E_FAIL)?;
            let img = wic::Image::open(&self.wic, path)?;
            let (w, h) = img.size()?;
            let k = (max_w / w as f32).min(max_h / h as f32);
            let tw = (w as f32 * k).round() as u32;
            let th = (h as f32 * k).round() as u32;
            let src = img.decode(&self.wic, Some((tw, th)))?;
            unsafe { target.CreateBitmapFromWicBitmap(&src, None) }
        };
        load().map_or(Thumb::Failed, Thumb::Ready)
    }

    /// Decode pending filmstrip thumbnails, nearest to the current image first,
    /// until the time budget is spent. Returns false once nothing is left.
    fn load_strip_thumbs(&mut self, hwnd: HWND) -> bool {
        let strip = self.compute_layout(hwnd).strip_rect;
        if self.gallery || self.target.is_none() || strip.right <= strip.left {
            return false;
        }
        let idx = self.idx;
        for (i, t) in self.strip_thumbs.iter_mut().enumerate() {
            if i.abs_diff(idx) > STRIP_KEEP && matches!(t, Thumb::Ready(_)) {
                *t = Thumb::Pending;
            }
        }
        let mut todo: Vec<usize> = strip_layout(self.files.len(), idx, strip.right as f32)
            .into_iter()
            .map(|(i, _)| i)
            .filter(|&i| matches!(self.strip_thumbs.get(i), Some(Thumb::Pending)))
            .collect();
        todo.sort_by_key(|i| i.abs_diff(idx));
        let start = std::time::Instant::now();
        for &i in &todo {
            self.strip_thumbs[i] = self.load_thumb(i, STRIP_CELL_W, STRIP_CELL_H);
            if start.elapsed() >= STRIP_BUDGET {
                break;
            }
        }
        !todo.is_empty()
    }

    /// Draw the filmstrip; returns true if visible thumbnails are still missing.
    fn draw_strip(&self, target: &ID2D1HwndRenderTarget, strip: RECT) -> Result<bool> {
        let mut missing = false;
        let top = strip.top as f32 + (STRIP_H as f32 - STRIP_CELL_H) * 0.5;
        let brush = |v: f32| unsafe {
            target.CreateSolidColorBrush(&D2D1_COLOR_F { r: v, g: v, b: v, a: 1.0 }, None)
        };
        let placeholder = brush(0.12)?;
        let border = brush(1.0)?;
        for (i, x) in strip_layout(self.files.len(), self.idx, strip.right as f32) {
            let current = i == self.idx;
            let mut dest = D2D_RECT_F {
                left: x,
                top,
                right: x + STRIP_CELL_W,
                bottom: top + STRIP_CELL_H,
            };
            if let Some(Thumb::Ready(bmp)) = self.strip_thumbs.get(i) {
                let size = unsafe { bmp.GetSize() };
                dest.left += (STRIP_CELL_W - size.width) * 0.5;
                dest.top += (STRIP_CELL_H - size.height) * 0.5;
                dest.right = dest.left + size.width;
                dest.bottom = dest.top + size.height;
                unsafe {
                    target.DrawBitmap(
                        bmp,
                        Some(&dest),
                        if current { 1.0 } else { 0.55 },
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
            } else {
                missing |= matches!(self.strip_thumbs.get(i), Some(Thumb::Pending));
                unsafe { target.FillRectangle(&dest, &placeholder) };
            }
            if current {
                unsafe { target.DrawRectangle(&dest, &border, 2.0, None) };
            }
        }
        Ok(missing)
    }

    /// Image index of the filmstrip cell at client position `x`.
    fn strip_hit(&self, strip: RECT, x: i32) -> Option<usize> {
        let x = x as f32;
        strip_layout(self.files.len(), self.idx, strip.right as f32)
            .into_iter()
            .find(|&(_, left)| x >= left && x < left + STRIP_CELL_W)
            .map(|(i, _)| i)
    }

    /// Drop the render target and every bitmap that belongs to it.
    fn discard_target(&mut self) {
        self.target = None;
        self.bitmap = None;
        self.prev_bitmap = None;
        self.next_bitmap = None;
        self.neighbors_dirty = true;
        self.load_failed = false;
        for t in self.gallery_thumbs.iter_mut().chain(&mut self.strip_thumbs) {
            *t = Thumb::Pending;
        }
    }

    /// Handle a failed `EndDraw`: rebuild everything on the next paint.
    fn draw_failed(&mut self, hwnd: HWND, e: &Error) {
        self.discard_target();
        if e.code() == D2DERR_RECREATE_TARGET {
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    /// Decode thumbnails for currently-visible cells that aren't loaded yet.
    /// Returns true if any slot changed and a repaint is needed.
    fn load_visible_thumbs(&mut self, hwnd: HWND) -> bool {
        if !self.gallery || self.target.is_none() {
            return false;
        }
        let mut full = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut full);
        }
        let fw = (full.right - full.left) as f32;
        let fh = (full.bottom - full.top) as f32;
        if fw <= 0.0 || fh <= 0.0 {
            return false;
        }
        self.gallery_aspect_scan();
        let cells = gallery_layout(&self.gallery_aspect, fw, GALLERY_ROW_H, GALLERY_GAP);
        let scroll = self.gallery_scroll;
        let to_load: Vec<usize> = cells
            .iter()
            .filter(|c| {
                let top = c.y - scroll;
                top + c.h >= 0.0
                    && top <= fh
                    && matches!(self.gallery_thumbs.get(c.idx), Some(Thumb::Pending))
            })
            .map(|c| c.idx)
            .collect();
        for &idx in &to_load {
            self.gallery_thumbs[idx] = self.load_thumb(idx, f32::INFINITY, GALLERY_ROW_H);
        }
        !to_load.is_empty()
    }

    fn draw_gallery(&mut self, hwnd: HWND) -> Result<()> {
        let mut full = RECT::default();
        unsafe {
            GetClientRect(hwnd, &mut full)?;
        }
        let fw = (full.right - full.left) as u32;
        let fh = (full.bottom - full.top) as u32;
        if fw == 0 || fh == 0 {
            return Ok(());
        }
        self.ensure_target(hwnd, fw, fh)?;
        self.gallery_aspect_scan();
        let client_w = fw as f32;
        let client_h = fh as f32;
        let cells = gallery_layout(&self.gallery_aspect, client_w, GALLERY_ROW_H, GALLERY_GAP);
        let content_h = cells.last().map(|c| c.y + c.h).unwrap_or(0.0);
        let max_scroll = (content_h - client_h).max(0.0);
        self.gallery_scroll = self.gallery_scroll.clamp(0.0, max_scroll);
        let scroll = self.gallery_scroll;
        let target = self.target.as_ref().unwrap().clone();
        let mut need_thumbs = false;
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&D2D1_COLOR_F {
                r: 0.05,
                g: 0.05,
                b: 0.05,
                a: 1.0,
            }));
            let placeholder = target.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.12,
                    g: 0.12,
                    b: 0.12,
                    a: 1.0,
                },
                None,
            )?;
            for c in &cells {
                let top = c.y - scroll;
                let bottom = top + c.h;
                if bottom < 0.0 || top > client_h {
                    continue;
                }
                let dest = D2D_RECT_F {
                    left: c.x,
                    top,
                    right: c.x + c.w,
                    bottom,
                };
                if let Some(Thumb::Ready(bmp)) = self.gallery_thumbs.get(c.idx) {
                    target.DrawBitmap(
                        bmp,
                        Some(&dest),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                } else {
                    target.FillRectangle(&dest, &placeholder);
                    need_thumbs |=
                        matches!(self.gallery_thumbs.get(c.idx), Some(Thumb::Pending));
                }
            }
            if let Err(e) = target.EndDraw(None, None) {
                self.draw_failed(hwnd, &e);
                return Ok(());
            }
        }
        if need_thumbs {
            unsafe {
                let _ = PostMessageW(hwnd, WM_USER_LOAD_THUMBS, WPARAM(0), LPARAM(0));
            }
        }
        Ok(())
    }

    /// Hit-test a click at (x, y) against the gallery grid; returns the image
    /// index under the cursor, if any.
    fn gallery_hit(&self, hwnd: HWND, x: i32, y: i32) -> Option<usize> {
        let mut full = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut full);
        }
        let fw = (full.right - full.left) as f32;
        if fw <= 0.0 {
            return None;
        }
        let cells = gallery_layout(&self.gallery_aspect, fw, GALLERY_ROW_H, GALLERY_GAP);
        let scroll = self.gallery_scroll;
        let xf = x as f32;
        let yf = y as f32;
        cells
            .iter()
            .find(|c| {
                let top = c.y - scroll;
                xf >= c.x && xf < c.x + c.w && yf >= top && yf < top + c.h
            })
            .map(|c| c.idx)
    }

    fn draw_side_preview(
        &self,
        target: &ID2D1HwndRenderTarget,
        bmp: &ID2D1Bitmap,
        img_dim: (f32, f32),
        rect: RECT,
        is_left: bool,
    ) {
        let rw = (rect.right - rect.left) as f32;
        let rh = (rect.bottom - rect.top) as f32;
        if rw <= 0.0 || rh <= 0.0 {
            return;
        }
        let (iw, ih) = img_dim;
        if iw <= 0.0 || ih <= 0.0 {
            return;
        }
        let scale = (rw / iw).min(rh / ih).min(1.0) * 0.85;
        let dw = iw * scale;
        let dh = ih * scale;
        let cx = rect.left as f32 + rw * 0.5;
        let cy = rect.top as f32 + rh * 0.5;
        let dest = D2D_RECT_F {
            left: cx - dw * 0.5,
            top: cy - dh * 0.5,
            right: cx + dw * 0.5,
            bottom: cy + dh * 0.5,
        };
        let angle_rad = (if is_left { 6.0f32 } else { -6.0f32 }).to_radians();
        let t = angle_rad.tan();
        let skew = Matrix3x2 {
            M11: 1.0,
            M12: t,
            M21: 0.0,
            M22: 1.0,
            M31: 0.0,
            M32: -cx * t,
        };
        let identity = Matrix3x2 {
            M11: 1.0,
            M12: 0.0,
            M21: 0.0,
            M22: 1.0,
            M31: 0.0,
            M32: 0.0,
        };
        unsafe {
            target.SetTransform(&skew);
            target.DrawBitmap(
                bmp,
                Some(&dest),
                0.65,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
            target.SetTransform(&identity);
        }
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

    fn compute_layout(&self, hwnd: HWND) -> Layout {
        let mut full = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut full);
        }
        let mut strip_rect = RECT::default();
        if self.files.len() > 1 && full.bottom - full.top >= STRIP_H * 3 {
            strip_rect = RECT { top: full.bottom - STRIP_H, ..full };
            full.bottom = strip_rect.top;
        }
        if !self.settings.coverflow_enabled {
            return Layout {
                strip_rect,
                main_rect: full,
                prev_rect: RECT::default(),
                next_rect: RECT::default(),
            };
        }
        let w = full.right - full.left;
        let prev_w = (w as f32 * 0.20) as i32;
        let next_w = (w as f32 * 0.20) as i32;
        let main_left = full.left + prev_w;
        let main_right = full.right - next_w;
        Layout {
            strip_rect,
            main_rect: RECT {
                left: main_left,
                top: full.top,
                right: main_right,
                bottom: full.bottom,
            },
            prev_rect: RECT {
                left: full.left,
                top: full.top,
                right: main_left,
                bottom: full.bottom,
            },
            next_rect: RECT {
                left: main_right,
                top: full.top,
                right: full.right,
                bottom: full.bottom,
            },
        }
    }

    fn draw_tag_dots(
        &self,
        target: &ID2D1HwndRenderTarget,
        rect: RECT,
        image_path: &std::path::Path,
    ) -> Result<()> {
        let tags = self.tag_store.tags_for(image_path);
        if tags.is_empty() {
            return Ok(());
        }
        let radius = 5.0_f32;
        let gap = 4.0_f32;
        let margin = 6.0_f32;
        let cx = rect.right as f32 - margin - radius;
        let mut cy = rect.top as f32 + margin + radius;
        unsafe {
            for tag in tags {
                let r = ((tag.color >> 16) & 0xFF) as f32 / 255.0;
                let g = ((tag.color >> 8) & 0xFF) as f32 / 255.0;
                let b = (tag.color & 0xFF) as f32 / 255.0;
                let brush = target.CreateSolidColorBrush(
                    &D2D1_COLOR_F { r, g, b, a: 1.0 },
                    None,
                )?;
                let ellipse = D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: radius,
                    radiusY: radius,
                };
                target.FillEllipse(&ellipse, &brush);
                cy += radius * 2.0 + gap;
                if cy + radius > rect.bottom as f32 - margin {
                    break;
                }
            }
        }
        Ok(())
    }

    fn draw_flyout(
        &self,
        target: &ID2D1HwndRenderTarget,
        img_rc: RECT,
    ) -> Result<()> {
        let path = match self.files.get(self.idx) {
            Some(p) => p.clone(),
            None => return Ok(()),
        };
        let pills = self.tag_store.tags_for(&path);
        if pills.is_empty() {
            return Ok(());
        }

        let pad_x = 8.0_f32;
        let pad_y = 4.0_f32;
        let pill_h = 24.0_f32;
        let gap = 6.0_f32;
        let outer_pad = 8.0_f32;

        let mut widths: Vec<f32> = Vec::with_capacity(pills.len());
        for tag in &pills {
            let w_chars: Vec<u16> = tag.name.encode_utf16().collect();
            let layout = unsafe {
                self.dwrite.CreateTextLayout(
                    &w_chars,
                    &self.text_format,
                    1000.0,
                    pill_h,
                )?
            };
            let mut metrics = DWRITE_TEXT_METRICS::default();
            unsafe { layout.GetMetrics(&mut metrics)? };
            widths.push(metrics.width.ceil() + pad_x * 2.0);
        }
        let total_w: f32 = widths.iter().sum::<f32>() + gap * (widths.len() as f32 - 1.0).max(0.0);
        let bg_w = total_w + outer_pad * 2.0;
        let bg_h = pill_h + outer_pad * 2.0;

        let cx = (img_rc.left + img_rc.right) as f32 * 0.5;
        let bg_left = (cx - bg_w * 0.5).max(img_rc.left as f32 + 4.0);
        let bg_top = img_rc.top as f32 + 10.0;
        let bg_right = (bg_left + bg_w).min(img_rc.right as f32 - 4.0);
        let bg_bottom = bg_top + bg_h;

        unsafe {
            let bg_brush = target.CreateSolidColorBrush(
                &D2D1_COLOR_F { r: 0.078, g: 0.078, b: 0.078, a: 0.85 },
                None,
            )?;
            let bg_rect = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bg_left,
                    top: bg_top,
                    right: bg_right,
                    bottom: bg_bottom,
                },
                radiusX: 8.0,
                radiusY: 8.0,
            };
            target.FillRoundedRectangle(&bg_rect, &bg_brush);

            let text_brush = target.CreateSolidColorBrush(
                &D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
                None,
            )?;

            let mut x = bg_left + outer_pad;
            let pill_top = bg_top + outer_pad;
            for (tag, &w) in pills.iter().zip(widths.iter()) {
                let r = ((tag.color >> 16) & 0xFF) as f32 / 255.0;
                let g = ((tag.color >> 8) & 0xFF) as f32 / 255.0;
                let b = (tag.color & 0xFF) as f32 / 255.0;
                let pill_brush = target.CreateSolidColorBrush(
                    &D2D1_COLOR_F { r, g, b, a: 1.0 },
                    None,
                )?;
                let pill_rect = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x,
                        top: pill_top,
                        right: x + w,
                        bottom: pill_top + pill_h,
                    },
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                target.FillRoundedRectangle(&pill_rect, &pill_brush);

                let w_chars: Vec<u16> = tag.name.encode_utf16().collect();
                let layout_rect = D2D_RECT_F {
                    left: x + pad_x,
                    top: pill_top + pad_y,
                    right: x + w - pad_x,
                    bottom: pill_top + pill_h - pad_y,
                };
                target.DrawText(
                    &w_chars,
                    &self.text_format,
                    &layout_rect,
                    &text_brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                x += w + gap;
            }
        }
        Ok(())
    }

    fn render(&mut self, hwnd: HWND) -> Result<()> {
        if self.gallery {
            return self.draw_gallery(hwnd);
        }
        let mut full = RECT::default();
        unsafe {
            GetClientRect(hwnd, &mut full)?;
        }
        let fw = (full.right - full.left) as u32;
        let fh = (full.bottom - full.top) as u32;
        if fw == 0 || fh == 0 {
            return Ok(());
        }
        let layout = self.compute_layout(hwnd);
        let img_rc = layout.main_rect;
        let cw = (img_rc.right - img_rc.left) as u32;
        let ch = (img_rc.bottom - img_rc.top) as u32;
        if cw == 0 || ch == 0 {
            return Ok(());
        }
        self.ensure_target(hwnd, fw, fh)?;
        if self.bitmap.is_none() && !self.load_failed {
            self.load_current();
        }
        let target = self.target.as_ref().unwrap();
        let mut strip_missing = false;
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            }));
            let clip_rc = if self.settings.coverflow_enabled {
                RECT { bottom: img_rc.bottom, ..full }
            } else {
                img_rc
            };
            let clip = D2D_RECT_F {
                left: clip_rc.left as f32,
                top: clip_rc.top as f32,
                right: clip_rc.right as f32,
                bottom: clip_rc.bottom as f32,
            };
            target.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
            if self.settings.coverflow_enabled {
                if let Some(prev) = &self.prev_bitmap {
                    self.draw_side_preview(target, prev, self.prev_img, layout.prev_rect, true);
                    if self.idx > 0 {
                        if let Some(p) = self.files.get(self.idx - 1) {
                            let p = p.clone();
                            let _ = self.draw_tag_dots(target, layout.prev_rect, &p);
                        }
                    }
                }
                if let Some(next) = &self.next_bitmap {
                    self.draw_side_preview(target, next, self.next_img, layout.next_rect, false);
                    if let Some(p) = self.files.get(self.idx + 1) {
                        let p = p.clone();
                        let _ = self.draw_tag_dots(target, layout.next_rect, &p);
                    }
                }
            }
            if let Some(bmp) = &self.bitmap {
                let (iw, ih) = self.img;
                let (cw_f, ch_f) = (cw as f32, ch as f32);
                let scale = self.current_scale(img_rc);
                let dw = iw * scale;
                let dh = ih * scale;
                let dx = (cw_f - dw) * 0.5 + self.pan.0 + img_rc.left as f32;
                let dy = (ch_f - dh) * 0.5 + self.pan.1 + img_rc.top as f32;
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
                let _ = self.draw_flyout(target, img_rc);
            }
            target.PopAxisAlignedClip();
            if layout.strip_rect.right > layout.strip_rect.left {
                strip_missing = self.draw_strip(target, layout.strip_rect).unwrap_or(false);
            }
            if let Err(e) = target.EndDraw(None, None) {
                self.draw_failed(hwnd, &e);
                return Ok(());
            }
        }
        // The image is on screen now; everything else is loaded afterwards.
        if std::mem::take(&mut self.title_dirty) {
            if let Some(name) = self.files.get(self.idx).and_then(|p| p.file_name()) {
                let title: Vec<u16> = name.encode_wide().chain(std::iter::once(0)).collect();
                unsafe {
                    let _ = SetWindowTextW(hwnd, PCWSTR(title.as_ptr()));
                }
            }
        }
        if self.neighbors_dirty {
            unsafe {
                let _ = PostMessageW(hwnd, WM_USER_LOAD_NEIGHBORS, WPARAM(0), LPARAM(0));
            }
        } else if strip_missing {
            // A timer rather than a posted message: WM_TIMER ranks below input
            // and WM_PAINT, so browsing never waits for thumbnails.
            unsafe {
                SetTimer(hwnd, STRIP_TIMER, USER_TIMER_MINIMUM, None);
            }
        }
        Ok(())
    }

    /// Effective scale of the main image inside `rc`.
    fn current_scale(&self, rc: RECT) -> f32 {
        if !self.fit {
            return self.zoom;
        }
        let w = (rc.right - rc.left) as f32;
        let h = (rc.bottom - rc.top) as f32;
        (w / self.img.0).min(h / self.img.1).min(1.0)
    }

    /// Zoom by `factor`, keeping the image point under client position (x, y)
    /// fixed. Outside the image area the zoom is centred.
    fn zoom_at(&mut self, hwnd: HWND, x: i32, y: i32, factor: f32) {
        let rc = self.compute_layout(hwnd).main_rect;
        if self.bitmap.is_none() || rc.right <= rc.left || rc.bottom <= rc.top {
            return;
        }
        let old = self.current_scale(rc);
        let new = (old * factor).clamp(0.05_f32.min(old), 32.0);
        let at = if pt_in_rect(x, y, &rc) {
            (
                x as f32 - (rc.left + rc.right) as f32 * 0.5,
                y as f32 - (rc.top + rc.bottom) as f32 * 0.5,
            )
        } else {
            (0.0, 0.0)
        };
        self.pan = zoom_pan(self.pan, at, old, new);
        self.zoom = new;
        self.fit = false;
        // A running drag would otherwise jump back to its old pan origin.
        if self.drag.is_some() {
            self.drag = Some((x, y, self.pan.0, self.pan.1));
        }
    }

    fn load_path(&mut self, path: &PathBuf) {
        self.scan_dir(path);
        self.go_to(self.idx);
    }

    fn expand_to_path(&mut self, target: &PathBuf) {
        let tree = match self.tree_hwnd {
            Some(t) => t,
            None => return,
        };
        let canon = std::fs::canonicalize(target).unwrap_or_else(|_| target.clone());
        let mut components: Vec<PathBuf> = Vec::new();
        {
            let mut cur = canon.clone();
            loop {
                components.push(cur.clone());
                match cur.parent() {
                    Some(p) if p != cur.as_path() => cur = p.to_path_buf(),
                    _ => break,
                }
            }
        }
        components.reverse();

        let drive_root = match components.first().cloned() {
            Some(d) => d,
            None => return,
        };

        let mut current = unsafe {
            SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                WPARAM(TVGN_ROOT as usize),
                LPARAM(0),
            )
        };
        let mut handle = HTREEITEM(0);
        let mut found_root = false;
        while current.0 != 0 {
            let h = HTREEITEM(current.0);
            let path_match = unsafe {
                tv_get_data(tree, h)
                    .map(|d| paths_eq(&d.path, &drive_root))
                    .unwrap_or(false)
            };
            if path_match {
                handle = h;
                found_root = true;
                break;
            }
            current = unsafe {
                SendMessageW(
                    tree,
                    TVM_GETNEXTITEM,
                    WPARAM(TVGN_NEXT as usize),
                    LPARAM(current.0),
                )
            };
        }
        if !found_root {
            return;
        }

        for comp in components.iter().skip(1) {
            self.populate_node(handle);
            unsafe {
                SendMessageW(
                    tree,
                    TVM_EXPAND,
                    WPARAM(TVE_EXPAND.0 as usize),
                    LPARAM(handle.0),
                );
            }

            let mut next_h: Option<HTREEITEM> = None;
            let mut child = unsafe {
                SendMessageW(
                    tree,
                    TVM_GETNEXTITEM,
                    WPARAM(TVGN_CHILD as usize),
                    LPARAM(handle.0),
                )
            };
            while child.0 != 0 {
                let h = HTREEITEM(child.0);
                let m = unsafe {
                    tv_get_data(tree, h)
                        .map(|d| paths_eq(&d.path, comp))
                        .unwrap_or(false)
                };
                if m {
                    next_h = Some(h);
                    break;
                }
                child = unsafe {
                    SendMessageW(
                        tree,
                        TVM_GETNEXTITEM,
                        WPARAM(TVGN_NEXT as usize),
                        LPARAM(child.0),
                    )
                };
            }
            match next_h {
                Some(h) => handle = h,
                None => break,
            }
        }

        unsafe {
            SendMessageW(
                tree,
                TVM_SELECTITEM,
                WPARAM(TVGN_CARET as usize),
                LPARAM(handle.0),
            );
            SendMessageW(
                tree,
                TVM_ENSUREVISIBLE,
                WPARAM(0),
                LPARAM(handle.0),
            );
        }
    }

    fn toggle_tree(&mut self, parent: HWND) {
        if self.tree_hwnd.is_none() {
            if self.create_tree(parent).is_err() {
                return;
            }
            self.tree_visible = true;
        } else {
            self.tree_visible = !self.tree_visible;
            if let Some(t) = self.tree_hwnd {
                unsafe {
                    let _ = ShowWindow(
                        t,
                        if self.tree_visible { SW_SHOW } else { SW_HIDE },
                    );
                }
            }
        }
        if self.tree_visible {
            let cur = self.files.get(self.idx).cloned();
            if let Some(p) = cur {
                self.expand_to_path(&p);
            }
            if let Some(t) = self.tree_hwnd {
                unsafe {
                    let _ = SetFocus(t);
                }
            }
        }
    }

    fn step(&mut self, dir: i32) {
        if self.files.is_empty() {
            return;
        }
        let n = self.files.len() as i32;
        let i = (self.idx as i32 + dir).rem_euclid(n);
        self.go_to(i as usize);
    }

    /// Make `idx` the current image and drop everything tied to the old one.
    fn go_to(&mut self, idx: usize) {
        self.idx = idx;
        self.title_dirty = true;
        self.bitmap = None;
        self.load_failed = false;
        self.prev_bitmap = None;
        self.next_bitmap = None;
        self.neighbors_dirty = true;
        self.reset_fit();
    }

    fn reset_fit(&mut self) {
        self.fit = true;
        self.pan = (0.0, 0.0);
    }

}

thread_local! {
    static APP: RefCell<Option<App>> = RefCell::new(None);
}

extern "system" fn tree_subclass(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _ref_data: usize,
) -> LRESULT {
    unsafe {
        if msg == WM_CHAR {
            // Swallow typeahead-search chars; WM_KEYDOWN already routed to parent.
            return LRESULT(0);
        }
        if msg == WM_KEYDOWN {
            let key = wp.0 as u16;
            let parent = GetParent(hwnd).unwrap_or(HWND(std::ptr::null_mut()));
            if key == VK_LEFT.0 || key == VK_RIGHT.0 || key == VK_ESCAPE.0 || key == VK_B.0 {
                SendMessageW(parent, WM_KEYDOWN, wp, lp);
                return LRESULT(0);
            }
            if (b'A' as u16..=b'Z' as u16).contains(&key)
                && key != VK_Q.0 && key != VK_B.0 && key != VK_C.0
            {
                SendMessageW(parent, WM_KEYDOWN, wp, lp);
                return LRESULT(0);
            }
            if key == VK_RETURN.0 || key == VK_SPACE.0 {
                let sel = SendMessageW(
                    hwnd,
                    TVM_GETNEXTITEM,
                    WPARAM(TVGN_CARET as usize),
                    LPARAM(0),
                );
                if sel.0 != 0 {
                    let h = HTREEITEM(sel.0);
                    let is_dir = tv_get_data(hwnd, h).map(|d| d.is_dir).unwrap_or(false);
                    if is_dir {
                        SendMessageW(
                            hwnd,
                            TVM_EXPAND,
                            WPARAM(TVE_TOGGLE.0 as usize),
                            LPARAM(sel.0),
                        );
                    }
                }
                return LRESULT(0);
            }
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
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
                        if let Some(t) = app.tree_hwnd {
                            let _ = SetWindowPos(
                                t,
                                None,
                                0,
                                0,
                                300,
                                h as i32,
                                SWP_NOZORDER,
                            );
                        }
                        // Resizing keeps all bitmaps valid. 0x0 = minimized.
                        if let (Some(t), true) = (&app.target, w > 0 && h > 0) {
                            if t.Resize(&D2D_SIZE_U { width: w, height: h }).is_err() {
                                app.discard_target();
                            }
                        }
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            m if m == WM_USER_LOAD_NEIGHBORS => {
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        app.load_neighbors();
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            m if m == WM_USER_LOAD_THUMBS => {
                let changed = APP.with(|a| {
                    a.borrow_mut()
                        .as_mut()
                        .is_some_and(|app| app.load_visible_thumbs(hwnd))
                });
                if changed {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == STRIP_TIMER => {
                // One batch per tick; the repaint re-arms the timer if needed.
                let _ = KillTimer(hwnd, STRIP_TIMER);
                let changed = APP.with(|a| {
                    a.borrow_mut()
                        .as_mut()
                        .is_some_and(|app| app.load_strip_thumbs(hwnd))
                });
                if changed {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let key = wp.0 as u16;
                let mut redraw = false;
                let mut close = false;
                let mut open_settings = false;
                let mut print = None;
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        if app.gallery {
                            // Gallery mode owns the keyboard: G/Esc close it,
                            // arrows/page keys scroll. (Clamp happens on draw.)
                            if key == VK_G.0 || key == VK_ESCAPE.0 {
                                app.gallery = false;
                            } else if key == VK_UP.0 {
                                app.gallery_scroll -= 80.0;
                            } else if key == VK_DOWN.0 {
                                app.gallery_scroll += 80.0;
                            } else if key == VK_PRIOR.0 {
                                app.gallery_scroll -= 600.0;
                            } else if key == VK_NEXT.0 {
                                app.gallery_scroll += 600.0;
                            }
                            redraw = true;
                        } else if ctrl && key == VK_P.0 {
                            print = app.files.get(app.idx).cloned().map(|p| (app.wic.clone(), p));
                        } else if key == VK_ESCAPE.0 {
                            close = true;
                        } else if key == VK_LEFT.0 {
                            app.step(-1);
                            redraw = true;
                        } else if key == VK_RIGHT.0 {
                            app.step(1);
                            redraw = true;
                        } else if key == VK_R.0 {
                            app.rotate_current(GetKeyState(VK_SHIFT.0 as i32) >= 0);
                            redraw = true;
                        } else if key == VK_Q.0 {
                            app.reset_fit();
                            redraw = true;
                        } else if key == VK_B.0 {
                            app.toggle_tree(hwnd);
                            redraw = true;
                        } else if key == VK_S.0 {
                            open_settings = true;
                        } else if key == VK_C.0 {
                            app.settings.coverflow_enabled = !app.settings.coverflow_enabled;
                            app.neighbors_dirty = true;
                            let _ = app.settings.save(&tags::exe_dir());
                            redraw = true;
                        } else if key == VK_G.0 {
                            app.gallery = true;
                            app.gallery_scroll = 0.0;
                            app.gallery_aspect_scan();
                            redraw = true;
                        } else if (b'A' as u16..=b'Z' as u16).contains(&key) {
                            let ch = (key as u8) as char;
                            if !RESERVED_SHORTCUTS.contains(&ch) {
                                let tag_name = app
                                    .tag_store
                                    .def_by_shortcut(ch)
                                    .map(|d| d.name.clone());
                                if let Some(name) = tag_name {
                                    if let Some(p) = app.files.get(app.idx).cloned() {
                                        app.tag_store.toggle(&p, &name);
                                        let _ = app
                                            .tag_store
                                            .save_assignments(&tags::exe_dir());
                                        redraw = true;
                                    }
                                }
                            }
                        }
                    }
                });
                if open_settings {
                    // Run modal outside the APP borrow so nested message-pump
                    // re-entries (WM_PAINT/WM_SIZE) can re-borrow APP without panic.
                    let current = APP.with(|a| {
                        a.borrow().as_ref().map(|app| app.tag_store.defs.clone())
                    });
                    if let Some(current) = current {
                        if let Some(new_defs) = settings::show(hwnd, &current) {
                            APP.with(|a| {
                                if let Some(app) = a.borrow_mut().as_mut() {
                                    app.tag_store.defs = new_defs;
                                    let _ = app.tag_store.save_defs(&tags::exe_dir());
                                }
                            });
                        }
                        redraw = true;
                    }
                }
                if let Some((wic, path)) = print {
                    // Modal as well, so also outside the APP borrow.
                    if let Err(e) = print::print_image(hwnd, &wic, &path) {
                        let text = to_wide(&format!("Drucken fehlgeschlagen:\n{e}"));
                        MessageBoxW(
                            hwnd,
                            PCWSTR(text.as_ptr()),
                            w!("qv"),
                            MB_OK | MB_ICONWARNING,
                        );
                    }
                }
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
                // Wheel messages carry screen coordinates.
                let mut pt = POINT {
                    x: (lp.0 & 0xFFFF) as i16 as i32,
                    y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
                };
                let _ = ScreenToClient(hwnd, &mut pt);
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        if app.gallery {
                            // Wheel forward (positive) scrolls toward the top.
                            app.gallery_scroll -= delta * 100.0;
                            return;
                        }
                        app.zoom_at(hwnd, pt.x, pt.y, 1.15_f32.powf(delta));
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut handled = false;
                let mut redraw = false;
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        app.swallow_dblclk = false;
                        if app.gallery {
                            // Click a thumbnail -> open it and leave the gallery.
                            if let Some(idx) = app.gallery_hit(hwnd, x, y) {
                                app.gallery = false;
                                app.swallow_dblclk = true;
                                app.go_to(idx);
                                redraw = true;
                            }
                            handled = true; // never start a pan-drag in gallery
                            return;
                        }
                        let layout = app.compute_layout(hwnd);
                        if pt_in_rect(x, y, &layout.strip_rect) {
                            if let Some(idx) = app.strip_hit(layout.strip_rect, x) {
                                if idx != app.idx {
                                    app.go_to(idx);
                                    redraw = true;
                                }
                            }
                            handled = true;
                        } else if app.settings.coverflow_enabled {
                            if pt_in_rect(x, y, &layout.prev_rect) && app.idx > 0 {
                                app.step(-1);
                                handled = true;
                                redraw = true;
                            } else if pt_in_rect(x, y, &layout.next_rect)
                                && app.idx + 1 < app.files.len()
                            {
                                app.step(1);
                                handled = true;
                                redraw = true;
                            }
                        }
                        if !handled {
                            app.drag = Some((x, y, app.pan.0, app.pan.1));
                        }
                    }
                });
                if !handled {
                    SetCapture(hwnd);
                }
                if redraw {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut redraw = false;
                let mut drag = false;
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        if app.gallery || std::mem::take(&mut app.swallow_dblclk) {
                            return;
                        }
                        let layout = app.compute_layout(hwnd);
                        if pt_in_rect(x, y, &layout.main_rect) {
                            // Second press of a quick click-then-drag.
                            app.drag = Some((x, y, app.pan.0, app.pan.1));
                            drag = true;
                        } else if app.settings.coverflow_enabled {
                            if pt_in_rect(x, y, &layout.prev_rect)
                                || pt_in_rect(x, y, &layout.next_rect)
                            {
                                app.settings.coverflow_enabled = false;
                                let _ = app.settings.save(&tags::exe_dir());
                                redraw = true;
                            }
                        }
                    }
                });
                if drag {
                    SetCapture(hwnd);
                }
                if redraw {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut redraw = false;
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        if let Some((sx, sy, px, py)) = app.drag {
                            // Leaving fit mode must not change the visible scale.
                            let rc = app.compute_layout(hwnd).main_rect;
                            if app.bitmap.is_some() {
                                app.zoom = app.current_scale(rc);
                            }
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
            WM_NOTIFY => {
                let nmhdr = &*(lp.0 as *const NMHDR);
                // TVN_DELETEITEM frees the lParam Box — must always run, even
                // when APP is already borrowed (no APP access needed).
                if nmhdr.code == TVN_DELETEITEMW {
                    let nm = &*(lp.0 as *const NMTREEVIEWW);
                    if nm.itemOld.lParam.0 != 0 {
                        let _ = Box::from_raw(nm.itemOld.lParam.0 as *mut NodeData);
                    }
                    return LRESULT(0);
                }
                let tree_opt = APP.with(|a| {
                    a.try_borrow()
                        .ok()
                        .and_then(|b| b.as_ref().and_then(|app| app.tree_hwnd))
                });
                let mut redraw = false;
                if let Some(tree) = tree_opt {
                    if nmhdr.hwndFrom == tree {
                        match nmhdr.code {
                            TVN_ITEMEXPANDINGW => {
                                let nm = &*(lp.0 as *const NMTREEVIEWW);
                                if nm.action == NM_TREEVIEW_ACTION(TVE_EXPAND.0) {
                                    let item = nm.itemNew.hItem;
                                    APP.with(|a| {
                                        if let Ok(mut b) = a.try_borrow_mut() {
                                            if let Some(app) = b.as_mut() {
                                                app.populate_node(item);
                                            }
                                        }
                                    });
                                }
                            }
                            TVN_SELCHANGEDW => {
                                let nm = &*(lp.0 as *const NMTREEVIEWW);
                                let item = nm.itemNew.hItem;
                                let payload =
                                    tv_get_data(tree, item).map(|d| (d.path.clone(), d.is_dir));
                                if let Some((p, false)) = payload {
                                    let is_img = p
                                        .extension()
                                        .and_then(|e| e.to_str())
                                        .map(|e| EXTS.iter().any(|x| x.eq_ignore_ascii_case(e)))
                                        .unwrap_or(false);
                                    if is_img {
                                        APP.with(|a| {
                                            if let Ok(mut b) = a.try_borrow_mut() {
                                                if let Some(app) = b.as_mut() {
                                                    let same = app
                                                        .files
                                                        .get(app.idx)
                                                        .map(|c| paths_eq(c, &p))
                                                        .unwrap_or(false);
                                                    if !same {
                                                        app.load_path(&p);
                                                        redraw = true;
                                                    }
                                                }
                                            }
                                        });
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if redraw {
                    let _ = InvalidateRect(hwnd, None, false);
                }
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

    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TREEVIEW_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }

    let app = App::new(&path)?;
    APP.with(|a| *a.borrow_mut() = Some(app));

    unsafe {
        let hinst: HMODULE = GetModuleHandleW(None)?;
        let class_name = w!("qvWindow");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hIcon: LoadIconW(hinst, PCWSTR(1 as *const u16))?,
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
            WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN,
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

#[cfg(test)]
mod gallery_tests {
    use super::{gallery_layout, GalleryCell};

    fn cell(c: &GalleryCell) -> (usize, f32, f32, f32, f32) {
        (c.idx, c.x, c.y, c.w, c.h)
    }

    #[test]
    fn single_partial_row_keeps_target_height() {
        // One image, row not full -> left-aligned at target height, no justify.
        let cells = gallery_layout(&[1.5], 1000.0, 200.0, 0.0);
        assert_eq!(cells.len(), 1);
        assert_eq!(cell(&cells[0]), (0, 0.0, 0.0, 300.0, 200.0));
    }

    #[test]
    fn full_row_is_justified_to_client_width() {
        // Two images at aspect 2.0 -> 200px each at target 100. Sum 400 >= 300
        // closes the row; scale 0.75 -> height 75, width 150 each.
        let cells = gallery_layout(&[2.0, 2.0], 300.0, 100.0, 0.0);
        assert_eq!(cells.len(), 2);
        assert_eq!(cell(&cells[0]), (0, 0.0, 0.0, 150.0, 75.0));
        assert_eq!(cell(&cells[1]), (1, 150.0, 0.0, 150.0, 75.0));
    }

    #[test]
    fn overflow_wraps_to_next_row() {
        // Third image starts a new (partial) row below the justified first row.
        let cells = gallery_layout(&[2.0, 2.0, 2.0], 300.0, 100.0, 0.0);
        assert_eq!(cells.len(), 3);
        assert_eq!(cell(&cells[0]), (0, 0.0, 0.0, 150.0, 75.0));
        assert_eq!(cell(&cells[1]), (1, 150.0, 0.0, 150.0, 75.0));
        // Row 1 height 75 -> row 2 starts at y=75, full target height.
        assert_eq!(cell(&cells[2]), (2, 0.0, 75.0, 200.0, 100.0));
    }

    #[test]
    fn empty_input_yields_no_cells() {
        let cells = gallery_layout(&[], 1000.0, 200.0, 4.0);
        assert!(cells.is_empty());
    }
}

#[cfg(test)]
mod viewer_tests {
    use super::{strip_layout, zoom_pan, STRIP_CELL_W, STRIP_GAP};

    #[test]
    fn strip_centres_current_and_stays_in_range() {
        let cells = strip_layout(100, 50, 1000.0);
        let cur = cells.iter().find(|c| c.0 == 50).unwrap();
        assert_eq!(cur.1 + STRIP_CELL_W * 0.5, 500.0);
        for pair in cells.windows(2) {
            assert_eq!(pair[1].0, pair[0].0 + 1);
            assert_eq!(pair[1].1 - pair[0].1, STRIP_CELL_W + STRIP_GAP);
        }
        // Covers the full width: no further cell would fit on either side.
        assert!(cells[0].1 <= STRIP_GAP);
        assert!(cells.last().unwrap().1 + STRIP_CELL_W + STRIP_GAP >= 1000.0);
    }

    #[test]
    fn strip_handles_folder_ends() {
        assert_eq!(strip_layout(3, 0, 1000.0).iter().map(|c| c.0).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(strip_layout(3, 2, 1000.0).iter().map(|c| c.0).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(strip_layout(0, 0, 1000.0).is_empty());
    }

    #[test]
    fn zoom_keeps_point_under_cursor() {
        let (pan, at, old, new) = ((10.0, -20.0), (100.0, 50.0), 0.5, 2.0);
        let p = zoom_pan(pan, at, old, new);
        // Same image coordinate under the cursor before and after.
        assert_eq!((at.0 - pan.0) / old, (at.0 - p.0) / new);
        assert_eq!((at.1 - pan.1) / old, (at.1 - p.1) / new);
        assert_eq!(zoom_pan((0.0, 0.0), (0.0, 0.0), 1.0, 3.0), (0.0, 0.0));
    }
}
