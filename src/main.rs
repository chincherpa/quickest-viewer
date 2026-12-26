#![windows_subsystem = "windows"]

mod tags;
mod settings;
mod settings_edit;
mod app_settings;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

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
use windows::core::PROPVARIANT;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const EXTS: &[&str] = &["jpg", "jpeg", "png"];
const WM_USER_LOAD_NEIGHBORS: u32 = WM_USER + 1;
const WM_USER_LOAD_THUMBS: u32 = WM_USER + 2;
const WM_USER_SCAN_ASPECTS: u32 = WM_USER + 3;
const GALLERY_ROW_H: f32 = 220.0;
const GALLERY_GAP: f32 = 2.0;
const GALLERY_ASPECT_CHUNK: usize = 40;
const GENERIC_READ: GENERIC_ACCESS_RIGHTS = GENERIC_ACCESS_RIGHTS(0x80000000);

/// Keyboard shortcuts consumed by the main window for global actions; a tag
/// can never be bound to one of these (validated in `settings_edit.rs`), and
/// the tree subclass always forwards them to the parent window.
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
}

/// Decode state of one gallery thumbnail slot. `Failed` is sticky so a
/// permanently undecodable file doesn't get re-queued every frame.
enum ThumbState {
    NotLoaded,
    Failed,
    Loaded(ID2D1Bitmap),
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
    rotations: HashMap<PathBuf, u8>,
    gallery_thumbs: Vec<ThumbState>,
    gallery_scan_idx: usize,
    /// Set right after a gallery click opens an image, so the trailing
    /// WM_LBUTTONDBLCLK of that same double-click is swallowed instead of
    /// being interpreted as a coverflow-side-panel hit.
    gallery_just_closed: bool,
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
            rotations: HashMap::new(),
            gallery_scan_idx: 0,
            gallery_just_closed: false,
        };
        a.scan_dir(path);
        Ok(a)
    }

    fn exif_orientation(frame: &IWICBitmapFrameDecode) -> u16 {
        let Ok(reader) = (unsafe { frame.GetMetadataQueryReader() }) else {
            return 1;
        };
        let mut value = PROPVARIANT::default();
        if unsafe { reader.GetMetadataByName(w!("/app1/ifd/{ushort=274}"), &mut value) }.is_err() {
            return 1;
        }
        u16::try_from(&value).unwrap_or(1)
    }

    fn bitmap_source(
        &self,
        frame: &IWICBitmapFrameDecode,
        manual_rotation: u8,
    ) -> Result<IWICBitmapSource> {
        let orientation_transform = match Self::exif_orientation(frame) {
            2 => WICBitmapTransformFlipHorizontal,
            3 => WICBitmapTransformRotate180,
            4 => WICBitmapTransformFlipVertical,
            5 => WICBitmapTransformOptions(WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0),
            6 => WICBitmapTransformRotate90,
            7 => WICBitmapTransformOptions(WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0),
            8 => WICBitmapTransformRotate270,
            _ => WICBitmapTransformRotate0,
        };
        let mut source: IWICBitmapSource = frame.cast()?;
        if orientation_transform != WICBitmapTransformRotate0 {
            let rotator = unsafe { self.wic.CreateBitmapFlipRotator()? };
            unsafe { rotator.Initialize(&source, orientation_transform)? };
            source = rotator.cast()?;
        }
        let manual_transform = match manual_rotation % 4 {
            1 => WICBitmapTransformRotate90,
            2 => WICBitmapTransformRotate180,
            3 => WICBitmapTransformRotate270,
            _ => WICBitmapTransformRotate0,
        };
        if manual_transform != WICBitmapTransformRotate0 {
            let rotator = unsafe { self.wic.CreateBitmapFlipRotator()? };
            unsafe { rotator.Initialize(&source, manual_transform)? };
            source = rotator.cast()?;
        }
        Ok(source)
    }

    fn rotate_current(&mut self, clockwise: bool) {
        if let Some(path) = self.files.get(self.idx).cloned() {
            let rotation = self.rotations.entry(path).or_insert(0);
            *rotation = if clockwise {
                (*rotation + 1) % 4
            } else {
                (*rotation + 3) % 4
            };
            self.fit = true;
            self.pan = (0.0, 0.0);
        }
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
        // Folder changed -> drop gallery caches; they are index-parallel to files.
        self.gallery_aspect.clear();
        self.gallery_thumbs.clear();
        self.gallery_scan_idx = 0;
        self.gallery_scroll = 0.0;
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
        let manual_rotation = self
            .files
            .get(self.idx)
            .and_then(|path| self.rotations.get(path))
            .copied()
            .unwrap_or(0);
        let src = self.bitmap_source(&frame, manual_rotation)?;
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

    fn load_neighbor(&self, idx: usize) -> Option<(ID2D1Bitmap, (f32, f32))> {
        let path = self.files.get(idx)?;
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
            )
        }
        .ok()?;
        let frame = unsafe { decoder.GetFrame(0) }.ok()?;
        let conv: IWICFormatConverter = unsafe { self.wic.CreateFormatConverter() }.ok()?;
        let src = self.bitmap_source(&frame, 0).ok()?;
        unsafe {
            conv.Initialize(
                &src,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )
            .ok()?;
        }
        let mut w = 0u32;
        let mut h = 0u32;
        unsafe {
            conv.GetSize(&mut w, &mut h).ok()?;
        }
        let target = self.target.as_ref()?;
        let conv_src: IWICBitmapSource = conv.cast().ok()?;
        let bmp = unsafe { target.CreateBitmapFromWicBitmap(&conv_src, None) }.ok()?;
        Some((bmp, (w as f32, h as f32)))
    }

    fn load_neighbors(&mut self) {
        self.prev_bitmap = None;
        self.next_bitmap = None;
        if !self.settings.coverflow_enabled {
            self.neighbors_dirty = false;
            return;
        }
        if self.target.is_none() {
            // Render target isn't ready yet (e.g. a resize raced this load);
            // stay dirty so a later reload attempt can actually succeed.
            return;
        }
        if self.idx > 0 {
            if let Some((bmp, dim)) = self.load_neighbor(self.idx - 1) {
                self.prev_bitmap = Some(bmp);
                self.prev_img = dim;
            }
        }
        if self.idx + 1 < self.files.len() {
            if let Some((bmp, dim)) = self.load_neighbor(self.idx + 1) {
                self.next_bitmap = Some(bmp);
                self.next_img = dim;
            }
        }
        self.neighbors_dirty = false;
    }

    /// Read width/height ratio from image header only (no pixel decode).
    fn image_aspect(&self, path: &std::path::Path) -> Option<f32> {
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
            )
        }
        .ok()?;
        let frame = unsafe { decoder.GetFrame(0) }.ok()?;
        let mut w = 0u32;
        let mut h = 0u32;
        let source = self.bitmap_source(&frame, 0).ok()?;
        unsafe { source.GetSize(&mut w, &mut h) }.ok()?;
        if h == 0 {
            return None;
        }
        Some(w as f32 / h as f32)
    }

    /// Seed `gallery_aspect` (and matching `gallery_thumbs` slots) with a
    /// placeholder aspect once per folder. Real aspects are filled in
    /// incrementally by `scan_aspects_chunk`, off the critical first-paint
    /// path, so opening the gallery never blocks on decoding every header
    /// synchronously.
    fn gallery_aspect_scan(&mut self) {
        if !self.gallery_aspect.is_empty() {
            return;
        }
        self.gallery_aspect = vec![1.0; self.files.len()];
        self.gallery_thumbs = (0..self.files.len()).map(|_| ThumbState::NotLoaded).collect();
        self.gallery_scan_idx = 0;
    }

    /// Decode headers for up to `GALLERY_ASPECT_CHUNK` files starting at
    /// `gallery_scan_idx`, refining the placeholder aspects, then reposts
    /// itself until the whole folder has been scanned. Bounded per message
    /// so the UI thread keeps servicing input/paint between chunks instead
    /// of blocking for the whole folder (see finding: gallery freeze on G).
    fn scan_aspects_chunk(&mut self, hwnd: HWND) {
        if self.gallery_scan_idx >= self.files.len() {
            return;
        }
        let end = (self.gallery_scan_idx + GALLERY_ASPECT_CHUNK).min(self.files.len());
        for i in self.gallery_scan_idx..end {
            if let Some(a) = self.image_aspect(&self.files[i]) {
                self.gallery_aspect[i] = a.clamp(0.3, 3.0);
            }
        }
        self.gallery_scan_idx = end;
        if self.gallery_scan_idx < self.files.len() {
            unsafe {
                let _ = PostMessageW(hwnd, WM_USER_SCAN_ASPECTS, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Decode a downscaled thumbnail (height ~= target_h) via a WIC scaler.
    fn load_thumb(&self, idx: usize, target_h: u32) -> Option<ID2D1Bitmap> {
        let path = self.files.get(idx)?;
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
            )
        }
        .ok()?;
        let frame = unsafe { decoder.GetFrame(0) }.ok()?;
        let source = self.bitmap_source(&frame, 0).ok()?;
        let mut sw = 0u32;
        let mut sh = 0u32;
        unsafe { source.GetSize(&mut sw, &mut sh) }.ok()?;
        if sw == 0 || sh == 0 {
            return None;
        }
        let th = target_h.max(1);
        let tw = (((sw as f32 / sh as f32) * th as f32).round() as u32).max(1);
        let scaler = unsafe { self.wic.CreateBitmapScaler() }.ok()?;
        let frame_src = source;
        unsafe {
            scaler.Initialize(&frame_src, tw, th, WICBitmapInterpolationModeFant)
        }
        .ok()?;
        let conv: IWICFormatConverter = unsafe { self.wic.CreateFormatConverter() }.ok()?;
        let scaler_src: IWICBitmapSource = scaler.cast().ok()?;
        unsafe {
            conv.Initialize(
                &scaler_src,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )
        }
        .ok()?;
        let target = self.target.as_ref()?;
        let conv_src: IWICBitmapSource = conv.cast().ok()?;
        let bmp = unsafe { target.CreateBitmapFromWicBitmap(&conv_src, None) }.ok()?;
        Some(bmp)
    }

    /// Decode thumbnails for currently-visible cells that aren't loaded yet.
    fn load_visible_thumbs(&mut self, hwnd: HWND) {
        if !self.gallery {
            return;
        }
        let mut full = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut full);
        }
        let fw = (full.right - full.left) as f32;
        let fh = (full.bottom - full.top) as f32;
        if fw <= 0.0 || fh <= 0.0 {
            return;
        }
        self.gallery_aspect_scan();
        let cells = gallery_layout(&self.gallery_aspect, fw, GALLERY_ROW_H, GALLERY_GAP);
        let scroll = self.gallery_scroll;
        let th = GALLERY_ROW_H.round() as u32;
        let to_load: Vec<usize> = cells
            .iter()
            .filter(|c| {
                let top = c.y - scroll;
                top + c.h >= 0.0
                    && top <= fh
                    && matches!(self.gallery_thumbs.get(c.idx), Some(ThumbState::NotLoaded))
            })
            .map(|c| c.idx)
            .collect();
        for idx in to_load {
            let state = match self.load_thumb(idx, th) {
                Some(bmp) => ThumbState::Loaded(bmp),
                None => ThumbState::Failed,
            };
            if let Some(slot) = self.gallery_thumbs.get_mut(idx) {
                *slot = state;
            }
        }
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
                match self.gallery_thumbs.get(c.idx) {
                    Some(ThumbState::Loaded(bmp)) => {
                        target.DrawBitmap(
                            bmp,
                            Some(&dest),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                    Some(ThumbState::Failed) => {
                        target.FillRectangle(&dest, &placeholder);
                    }
                    _ => {
                        target.FillRectangle(&dest, &placeholder);
                        need_thumbs = true;
                    }
                }
            }
            let r = target.EndDraw(None, None);
            if r.is_err() {
                // The old target's bitmaps (thumbs and coverflow neighbors)
                // are bound to it and become invalid once it's gone; drop
                // them all so the next paint doesn't draw wrong-domain
                // bitmaps and fail forever, and force that repaint now.
                self.target = None;
                for slot in &mut self.gallery_thumbs {
                    *slot = ThumbState::NotLoaded;
                }
                self.prev_bitmap = None;
                self.next_bitmap = None;
                let _ = InvalidateRect(hwnd, None, false);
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
        if !self.settings.coverflow_enabled {
            return Layout {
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

    fn image_rect(&self, hwnd: HWND) -> RECT {
        self.compute_layout(hwnd).main_rect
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
        let img_rc = self.image_rect(hwnd);
        let cw = (img_rc.right - img_rc.left) as u32;
        let ch = (img_rc.bottom - img_rc.top) as u32;
        if cw == 0 || ch == 0 {
            return Ok(());
        }
        self.ensure_target(hwnd, fw, fh)?;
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
            let clip_rc = if self.settings.coverflow_enabled {
                full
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
            let layout = self.compute_layout(hwnd);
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
                let rotation = self
                    .files
                    .get(self.idx)
                    .and_then(|path| self.rotations.get(path))
                    .copied()
                    .unwrap_or(0);
                let (iw, ih) = if rotation % 2 == 0 {
                    self.img
                } else {
                    (self.img.1, self.img.0)
                };
                let (cw_f, ch_f) = (cw as f32, ch as f32);
                let scale = if self.fit {
                    (cw_f / iw).min(ch_f / ih).min(1.0)
                } else {
                    self.zoom
                };
                let dw = self.img.0 * scale;
                let dh = self.img.1 * scale;
                let cx = cw_f * 0.5 + self.pan.0 + img_rc.left as f32;
                let cy = ch_f * 0.5 + self.pan.1 + img_rc.top as f32;
                let dx = cx - dw * 0.5;
                let dy = cy - dh * 0.5;
                let dest = D2D_RECT_F {
                    left: dx,
                    top: dy,
                    right: dx + dw,
                    bottom: dy + dh,
                };
                let transform = match rotation {
                    1 => Matrix3x2 {
                        M11: 0.0,
                        M12: -1.0,
                        M21: 1.0,
                        M22: 0.0,
                        M31: cx - cy,
                        M32: cx + cy,
                    },
                    2 => Matrix3x2 {
                        M11: -1.0,
                        M12: 0.0,
                        M21: 0.0,
                        M22: -1.0,
                        M31: cx * 2.0,
                        M32: cy * 2.0,
                    },
                    3 => Matrix3x2 {
                        M11: 0.0,
                        M12: 1.0,
                        M21: -1.0,
                        M22: 0.0,
                        M31: cx + cy,
                        M32: cy - cx,
                    },
                    _ => Matrix3x2::identity(),
                };
                target.SetTransform(&transform);
                target.DrawBitmap(
                    bmp,
                    Some(&dest),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
                target.SetTransform(&Matrix3x2::identity());
                let _ = self.draw_flyout(target, img_rc);
            }
            target.PopAxisAlignedClip();
            let r = target.EndDraw(None, None);
            if r.is_err() {
                self.target = None;
                self.bitmap = None;
                self.prev_bitmap = None;
                self.next_bitmap = None;
                self.neighbors_dirty = true;
                for slot in &mut self.gallery_thumbs {
                    *slot = ThumbState::NotLoaded;
                }
                // bitmap is now None, so the neighbors-dirty repost guard
                // below won't fire; force a repaint directly instead.
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        if self.neighbors_dirty && self.bitmap.is_some() {
            unsafe {
                let _ = PostMessageW(hwnd, WM_USER_LOAD_NEIGHBORS, WPARAM(0), LPARAM(0));
            }
        }
        Ok(())
    }

    /// Invalidate everything that's specific to the previously-current image:
    /// the main bitmap and both coverflow side previews. Every path that
    /// changes `self.idx` (or the file list) must go through this so no
    /// stale bitmap from the old image/folder survives on screen.
    fn on_image_changed(&mut self) {
        self.bitmap = None;
        self.prev_bitmap = None;
        self.next_bitmap = None;
        self.neighbors_dirty = true;
    }

    fn load_path(&mut self, path: &PathBuf) {
        self.scan_dir(path);
        self.on_image_changed();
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
        self.idx = i as usize;
        self.on_image_changed();
    }

    fn reset_fit(&mut self) {
        self.fit = true;
        self.pan = (0.0, 0.0);
    }

}

fn file_name_for_title(path: &Path) -> &OsStr {
    path.file_name().unwrap_or_default()
}

unsafe fn set_title_from_current(hwnd: HWND, app: &App) {
    if let Some(path) = app.files.get(app.idx) {
        let title: Vec<u16> = file_name_for_title(path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let _ = SetWindowTextW(hwnd, PCWSTR(title.as_ptr()));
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
            // Every letter key (reserved global action or tag shortcut) and
            // the navigation keys are the parent's to interpret; only
            // Enter/Space (tree expand/collapse) stay local.
            if key == VK_LEFT.0
                || key == VK_RIGHT.0
                || key == VK_ESCAPE.0
                || (b'A' as u16..=b'Z' as u16).contains(&key)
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
                        // The render target is being torn down: every D2D
                        // bitmap bound to it (main image, coverflow
                        // neighbors, gallery thumbs) is about to become
                        // wrong-domain and unusable. Drop them all so the
                        // next paint decodes fresh ones instead of failing.
                        app.target = None;
                        app.bitmap = None;
                        app.prev_bitmap = None;
                        app.next_bitmap = None;
                        app.neighbors_dirty = true;
                        for slot in &mut app.gallery_thumbs {
                            *slot = ThumbState::NotLoaded;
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
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        app.load_visible_thumbs(hwnd);
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            m if m == WM_USER_SCAN_ASPECTS => {
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        app.scan_aspects_chunk(hwnd);
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let key = wp.0 as u16;
                let mut redraw = false;
                let mut close = false;
                let mut open_settings = false;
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
                        } else if key == VK_ESCAPE.0 {
                            close = true;
                        } else if key == VK_LEFT.0 {
                            app.step(-1);
                            set_title_from_current(hwnd, app);
                            redraw = true;
                        } else if key == VK_RIGHT.0 {
                            app.step(1);
                            set_title_from_current(hwnd, app);
                            redraw = true;
                        } else if key == VK_R.0 {
                            let clockwise = GetKeyState(VK_SHIFT.0 as i32) >= 0;
                            app.rotate_current(clockwise);
                            redraw = true;
                        } else if key == VK_Q.0 || key == VK_F.0 {
                            // F was the fit key pre-rebind; kept as an alias
                            // of Q so old muscle memory still works.
                            app.reset_fit();
                            redraw = true;
                        } else if key == VK_B.0 {
                            app.toggle_tree(hwnd);
                            redraw = true;
                        } else if key == VK_S.0 {
                            open_settings = true;
                        } else if key == VK_C.0 {
                            app.settings.coverflow_enabled = !app.settings.coverflow_enabled;
                            if app.settings.coverflow_enabled {
                                // Side panels were cleared while disabled;
                                // reload them now instead of staying blank
                                // until the next navigation.
                                app.neighbors_dirty = true;
                            }
                            let _ = app.settings.save(&tags::exe_dir());
                            redraw = true;
                        } else if key == VK_G.0 {
                            app.gallery = true;
                            app.gallery_scroll = 0.0;
                            let was_scanned = !app.gallery_aspect.is_empty();
                            app.gallery_aspect_scan();
                            if !was_scanned {
                                let _ = PostMessageW(
                                    hwnd,
                                    WM_USER_SCAN_ASPECTS,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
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
                        if app.gallery {
                            // Wheel forward (positive) scrolls toward the top.
                            app.gallery_scroll -= delta * 100.0;
                            return;
                        }
                        let cur = if app.fit {
                            let rc = app.image_rect(hwnd);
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
                let mut handled = false;
                let mut redraw = false;
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        // Any fresh click starts a new gesture; only the
                        // branch below re-arms this for the click that's
                        // actually closing the gallery.
                        app.gallery_just_closed = false;
                        if app.gallery {
                            // Click a thumbnail -> open it and leave the gallery.
                            if let Some(idx) = app.gallery_hit(hwnd, x, y) {
                                app.idx = idx;
                                app.gallery = false;
                                app.gallery_just_closed = true;
                                app.on_image_changed();
                                app.fit = true;
                                app.pan = (0.0, 0.0);
                                set_title_from_current(hwnd, app);
                                redraw = true;
                            }
                            handled = true; // never start a pan-drag in gallery
                            return;
                        }
                        if app.settings.coverflow_enabled {
                            let layout = app.compute_layout(hwnd);
                            if pt_in_rect(x, y, &layout.prev_rect) && app.idx > 0 {
                                app.step(-1);
                                set_title_from_current(hwnd, app);
                                handled = true;
                                redraw = true;
                            } else if pt_in_rect(x, y, &layout.next_rect)
                                && app.idx + 1 < app.files.len()
                            {
                                app.step(1);
                                set_title_from_current(hwnd, app);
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
                let mut start_drag = false;
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        if app.gallery_just_closed {
                            // The first click of this double-click already
                            // opened an image and left gallery mode; the
                            // trailing DBLCLK isn't a real viewer gesture.
                            app.gallery_just_closed = false;
                            return;
                        }
                        if app.gallery {
                            return;
                        }
                        if app.settings.coverflow_enabled {
                            let layout = app.compute_layout(hwnd);
                            if pt_in_rect(x, y, &layout.prev_rect)
                                || pt_in_rect(x, y, &layout.next_rect)
                            {
                                app.settings.coverflow_enabled = false;
                                let _ = app.settings.save(&tags::exe_dir());
                                redraw = true;
                                return;
                            }
                        }
                        // Not a coverflow-panel hit: treat like
                        // WM_LBUTTONDOWN so a fast click-release-click-drag
                        // still starts panning (CS_DBLCLKS otherwise turns
                        // the second press into a DBLCLK with no drag state).
                        app.drag = Some((x, y, app.pan.0, app.pan.1));
                        start_drag = true;
                    }
                });
                if start_drag {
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
                                                        set_title_from_current(hwnd, app);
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
    use super::{file_name_for_title, gallery_layout, GalleryCell};
    use std::path::Path;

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

    #[test]
    fn title_uses_the_file_name_only() {
        assert_eq!(
            file_name_for_title(Path::new(r"C:\images\sunset.jpg")),
            "sunset.jpg"
        );
    }

    #[test]
    fn title_is_empty_when_path_has_no_file_name() {
        assert_eq!(file_name_for_title(Path::new("")), "");
    }
}
