# Tag Feature Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add per-image tagging with named, color-coded labels triggered by single-key shortcuts, a Win32 settings dialog, and a Direct2D flyout overlay showing assigned tags.

**Architecture:** New `src/tags.rs` module owns all tag data and file I/O (`tags.json` for definitions, `tags.txt` for assignments). `src/main.rs` integrates the module via the `App` struct: loads on startup, renders flyout pills with Direct2D + DirectWrite, routes tag-shortcut keys, and shows a programmatic Win32 modal dialog for tag management.

**Tech Stack:** Rust 2021, `windows = 0.58` (Win32 + Direct2D + DirectWrite), `serde` + `serde_json` (new) for JSON I/O.

**Note on testing:** This project has no automated test suite. Verification steps below use `cargo build` for compile checks and manual smoke tests for behavior. After every code task, run `cargo build` and confirm zero errors before committing.

---

## Task 1: Add dependencies and Win32 features

**Files:**
- Modify: `Cargo.toml`

- [ ] **Step 1: Edit Cargo.toml**

Add `serde` + `serde_json` to dependencies. Add `Win32_Graphics_DirectWrite` and `Win32_UI_Controls_Dialogs` to the windows feature list.

```toml
[package]
name = "qv"
version = "0.1.0"
edition = "2021"

[[bin]]
name = "qv"
path = "src/main.rs"

[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
strip = true
panic = "abort"

[dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"

[dependencies.windows]
version = "0.58"
features = [
    "Win32_Foundation",
    "Win32_Graphics_Gdi",
    "Win32_Graphics_Direct2D",
    "Win32_Graphics_Direct2D_Common",
    "Win32_Graphics_DirectWrite",
    "Win32_Graphics_Imaging",
    "Win32_Graphics_Dxgi_Common",
    "Win32_Storage_FileSystem",
    "Win32_System_Com",
    "Win32_System_LibraryLoader",
    "Win32_UI_Controls",
    "Win32_UI_Controls_Dialogs",
    "Win32_UI_Shell",
    "Win32_UI_WindowsAndMessaging",
    "Win32_UI_Input_KeyboardAndMouse",
]
```

- [ ] **Step 2: Verify build**

Run: `cargo build`
Expected: success (downloads serde + serde_json, compiles existing code unchanged).

- [ ] **Step 3: Commit**

```powershell
git add Cargo.toml Cargo.lock
git commit -m "deps: add serde + DirectWrite for tag feature"
```

---

## Task 2: Create `tags.rs` — data types and JSON load/save

**Files:**
- Create: `src/tags.rs`

- [ ] **Step 1: Write the file**

Create `src/tags.rs` with the data model. Use `#[serde(rename_all = "camelCase")]` not needed — keys are already lowercase. Color is parsed from `#RRGGBB`.

```rust
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug)]
pub struct TagDef {
    pub name: String,
    pub shortcut: char, // uppercase A-Z
    pub color: u32,     // 0x00RRGGBB
}

#[derive(Serialize, Deserialize)]
struct TagDefRaw {
    name: String,
    shortcut: String,
    color: String,
}

#[derive(Serialize, Deserialize)]
struct TagFile {
    tags: Vec<TagDefRaw>,
}

pub struct TagStore {
    pub defs: Vec<TagDef>,
    pub assignments: HashMap<PathBuf, Vec<String>>,
}

fn parse_color(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}

fn format_color(c: u32) -> String {
    format!("#{:06X}", c & 0xFFFFFF)
}

fn canon_key(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

impl TagStore {
    pub fn load(exe_dir: &Path) -> Self {
        let defs = Self::load_defs(exe_dir);
        let assignments = Self::load_assignments(exe_dir);
        TagStore { defs, assignments }
    }

    fn load_defs(exe_dir: &Path) -> Vec<TagDef> {
        let path = exe_dir.join("tags.json");
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => return Vec::new(),
        };
        let parsed: TagFile = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => return Vec::new(),
        };
        parsed
            .tags
            .into_iter()
            .filter_map(|r| {
                let sc = r.shortcut.chars().next()?.to_ascii_uppercase();
                if !sc.is_ascii_alphabetic() {
                    return None;
                }
                let color = parse_color(&r.color)?;
                Some(TagDef {
                    name: r.name,
                    shortcut: sc,
                    color,
                })
            })
            .collect()
    }

    fn load_assignments(exe_dir: &Path) -> HashMap<PathBuf, Vec<String>> {
        let path = exe_dir.join("tags.txt");
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => return HashMap::new(),
        };
        let mut out = HashMap::new();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            let (p, tags) = match line.split_once('|') {
                Some(x) => x,
                None => continue,
            };
            let tag_list: Vec<String> = tags
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if tag_list.is_empty() {
                continue;
            }
            out.insert(canon_key(Path::new(p)), tag_list);
        }
        out
    }

    pub fn save_defs(&self, exe_dir: &Path) -> io::Result<()> {
        let raw = TagFile {
            tags: self
                .defs
                .iter()
                .map(|d| TagDefRaw {
                    name: d.name.clone(),
                    shortcut: d.shortcut.to_string(),
                    color: format_color(d.color),
                })
                .collect(),
        };
        let json = serde_json::to_string_pretty(&raw)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        atomic_write(&exe_dir.join("tags.json"), json.as_bytes())
    }

    pub fn save_assignments(&self, exe_dir: &Path) -> io::Result<()> {
        let mut lines: Vec<String> = self
            .assignments
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(p, v)| format!("{}|{}", p.display(), v.join(",")))
            .collect();
        lines.sort();
        let body = lines.join("\r\n");
        atomic_write(&exe_dir.join("tags.txt"), body.as_bytes())
    }

    pub fn toggle(&mut self, image: &Path, tag_name: &str) {
        let key = canon_key(image);
        let entry = self.assignments.entry(key).or_default();
        if let Some(pos) = entry.iter().position(|t| t == tag_name) {
            entry.remove(pos);
        } else {
            entry.push(tag_name.to_string());
        }
    }

    pub fn tags_for(&self, image: &Path) -> Vec<&TagDef> {
        let key = canon_key(image);
        let names = match self.assignments.get(&key) {
            Some(v) => v,
            None => return Vec::new(),
        };
        names
            .iter()
            .filter_map(|n| self.defs.iter().find(|d| &d.name == n))
            .collect()
    }

    pub fn def_by_shortcut(&self, key: char) -> Option<&TagDef> {
        let up = key.to_ascii_uppercase();
        self.defs.iter().find(|d| d.shortcut == up)
    }
}

fn atomic_write(target: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = target.with_extension(
        target
            .extension()
            .map(|e| format!("{}.tmp", e.to_string_lossy()))
            .unwrap_or_else(|| "tmp".to_string()),
    );
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    if target.exists() {
        let _ = fs::remove_file(target);
    }
    fs::rename(&tmp, target)
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}
```

- [ ] **Step 2: Add module declaration**

Edit `src/main.rs` line 1 area — add `mod tags;` near the top (after the `#![windows_subsystem]` line, before `use` statements).

```rust
#![windows_subsystem = "windows"]

mod tags;

use std::cell::RefCell;
```

- [ ] **Step 3: Verify build**

Run: `cargo build`
Expected: success, no warnings about unused module (it's wired via `mod`).

- [ ] **Step 4: Commit**

```powershell
git add src/tags.rs src/main.rs
git commit -m "feat: tag store module with JSON + text persistence"
```

---

## Task 3: Load tags into App on startup

**Files:**
- Modify: `src/main.rs` — `App` struct, `App::new`

- [ ] **Step 1: Add field to App struct**

Find `struct App {` (around line 111). Add `tag_store: tags::TagStore,` as the last field.

```rust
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
}
```

- [ ] **Step 2: Initialize in App::new**

In `App::new`, build the store before constructing `a`. Replace the existing `App { ... }` literal:

```rust
    fn new(path: &PathBuf) -> Result<Self> {
        let d2d: ID2D1Factory =
            unsafe { D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let wic: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };
        let tag_store = tags::TagStore::load(&tags::exe_dir());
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
            tree_hwnd: None,
            tree_visible: false,
            tag_store,
        };
        a.scan_dir(path);
        Ok(a)
    }
```

- [ ] **Step 3: Verify build**

Run: `cargo build`
Expected: success.

- [ ] **Step 4: Commit**

```powershell
git add src/main.rs
git commit -m "feat: load tag store on app startup"
```

---

## Task 4: DirectWrite factory + text format on App

**Files:**
- Modify: `src/main.rs` — imports, `App` struct, `App::new`

- [ ] **Step 1: Add import**

In the `use windows::Win32::...` block, add:

```rust
use windows::Win32::Graphics::DirectWrite::*;
```

- [ ] **Step 2: Add fields to App**

Append to `App` struct:

```rust
    dwrite: IDWriteFactory,
    text_format: IDWriteTextFormat,
```

- [ ] **Step 3: Initialize in App::new**

Insert after the `wic` line, before `let tag_store`:

```rust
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
```

Add the matching fields when building `a`:

```rust
        let mut a = App {
            d2d,
            wic,
            dwrite,
            text_format,
            target: None,
            ...
```

- [ ] **Step 4: Verify build**

Run: `cargo build`
Expected: success.

- [ ] **Step 5: Commit**

```powershell
git add src/main.rs
git commit -m "feat: DirectWrite factory and text format for flyout"
```

---

## Task 5: Render tag flyout

**Files:**
- Modify: `src/main.rs` — `App::render`

- [ ] **Step 1: Add helper `draw_flyout`**

Add this method on `App` immediately above `fn render`:

```rust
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

        // Measure each pill width via DirectWrite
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
```

- [ ] **Step 2: Call from render**

In `App::render`, immediately after the `target.DrawBitmap(...)` block but **before** `target.PopAxisAlignedClip();`, add:

```rust
                let _ = self.draw_flyout(target, img_rc);
```

(Place inside the `if let Some(bmp) = &self.bitmap { ... }` block, after the `DrawBitmap` call. The clip is still active so the flyout stays inside the image area.)

- [ ] **Step 3: Verify build**

Run: `cargo build`
Expected: success.

- [ ] **Step 4: Manual smoke test**

Pre-create a `tags.json` next to the built exe (`target/debug/`) with one tag, and a `tags.txt` referencing the absolute path of an image you'll open. Example:

`target/debug/tags.json`:
```json
{ "tags": [ { "name": "favorit", "shortcut": "K", "color": "#E74C3C" } ] }
```

`target/debug/tags.txt`:
```
C:\fotos\test.jpg|favorit
```

Run: `cargo run -- C:\fotos\test.jpg`
Expected: red "favorit" pill at top-center over the image. Open another image with no tag entry → no flyout.

- [ ] **Step 5: Commit**

```powershell
git add src/main.rs
git commit -m "feat: render tag flyout pills over image"
```

---

## Task 6: Wire tag-shortcut keypresses to toggle assignments

**Files:**
- Modify: `src/main.rs` — `wndproc` WM_KEYDOWN, `tree_subclass` WM_KEYDOWN

- [ ] **Step 1: Extend `wndproc` WM_KEYDOWN**

Find the `WM_KEYDOWN` arm (around line 784). After the `VK_B` branch, add a fallthrough that converts the key to A–Z and toggles the matching tag.

Replace the inner block:

```rust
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
                        } else if key == VK_B.0 {
                            app.toggle_tree(hwnd);
                            redraw = true;
                        } else if (b'A' as u16..=b'Z' as u16).contains(&key) {
                            // Skip already-handled letters
                            if key != VK_F.0 && key != VK_B.0 && key != VK_S.0 {
                                let ch = (key as u8) as char;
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
                if close {
                    let _ = DestroyWindow(hwnd);
                }
                if redraw {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
```

- [ ] **Step 2: Extend `tree_subclass` WM_KEYDOWN**

Find the `tree_subclass` block routing keys to parent (around line 717). Add letter forwarding so tag shortcuts pressed while the tree has focus reach the parent.

Replace the conditional:

```rust
            if key == VK_LEFT.0 || key == VK_RIGHT.0 || key == VK_ESCAPE.0 || key == VK_B.0 {
                SendMessageW(parent, WM_KEYDOWN, wp, lp);
                return LRESULT(0);
            }
            // Tag shortcuts (A-Z minus reserved) and S (settings) — forward to parent.
            if (b'A' as u16..=b'Z' as u16).contains(&key)
                && key != VK_F.0 && key != VK_B.0
            {
                SendMessageW(parent, WM_KEYDOWN, wp, lp);
                return LRESULT(0);
            }
```

(Note: `F` stays consumed by the tree because it would interfere if we forwarded it; `B` is already forwarded above.)

- [ ] **Step 3: Verify build**

Run: `cargo build`
Expected: success.

- [ ] **Step 4: Manual smoke test**

With `tags.json` containing a tag with shortcut `K` (red, name `favorit`), run on an untagged image:

- Press `K` → red pill appears at top.
- Press `K` again → pill disappears.
- Switch to next image with `→` → no flyout (different image).
- Switch back with `←` → flyout returns.
- Open `target/debug/tags.txt` → assignment line written/removed correctly.

- [ ] **Step 5: Commit**

```powershell
git add src/main.rs
git commit -m "feat: toggle tag assignments via shortcut keys"
```

---

## Task 7: Settings dialog — main window with ListView and buttons

**Files:**
- Modify: `src/main.rs` — new `settings.rs`-equivalent code lives in `main.rs` (or split if preferred)

- [ ] **Step 1: Add settings module**

Create `src/settings.rs` to keep dialog code separate from viewer code. Add `mod settings;` after `mod tags;` in `main.rs`.

`src/settings.rs`:

```rust
use std::cell::RefCell;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::tags::{self, TagDef};

const ID_LIST: i32 = 1001;
const ID_ADD: i32 = 1002;
const ID_EDIT: i32 = 1003;
const ID_DEL: i32 = 1004;
const ID_OK: i32 = 1005;
const ID_CANCEL: i32 = 1006;

thread_local! {
    static EDITED: RefCell<Option<Vec<TagDef>>> = RefCell::new(None);
    static SAVED: RefCell<bool> = RefCell::new(false);
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn show(parent: HWND, current: &[TagDef]) -> Option<Vec<TagDef>> {
    EDITED.with(|e| *e.borrow_mut() = Some(current.to_vec()));
    SAVED.with(|s| *s.borrow_mut() = false);

    unsafe {
        let hinst: HMODULE = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return None,
        };
        let class_name = w!("qvSettingsWnd");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(settings_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 as usize + 1) as *mut _),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc); // ignore "already registered"

        let _ = EnableWindow(parent, false);

        let hwnd = match CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class_name,
            w!("Tags"),
            WS_CAPTION | WS_SYSMENU | WS_VISIBLE | WS_POPUP,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            520,
            360,
            parent,
            None,
            hinst,
            None,
        ) {
            Ok(h) => h,
            Err(_) => {
                let _ = EnableWindow(parent, true);
                return None;
            }
        };

        let mut msg = MSG::default();
        while IsWindow(hwnd).as_bool() && GetMessageW(&mut msg, None, 0, 0).into() {
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        let _ = EnableWindow(parent, true);
        let _ = SetForegroundWindow(parent);
    }

    let saved = SAVED.with(|s| *s.borrow());
    if saved {
        EDITED.with(|e| e.borrow_mut().take())
    } else {
        EDITED.with(|e| {
            e.borrow_mut().take();
        });
        None
    }
}

unsafe fn create_controls(hwnd: HWND, hinst: HMODULE) {
    let list_class = w!("SysListView32");
    let btn_class = w!("BUTTON");

    CreateWindowExW(
        WS_EX_CLIENTEDGE,
        list_class,
        PCWSTR::null(),
        WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | WINDOW_STYLE((LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS) as u32),
        10,
        10,
        380,
        310,
        hwnd,
        HMENU(ID_LIST as isize as *mut _),
        hinst,
        None,
    )
    .ok();

    let btn = |label: PCWSTR, id: i32, y: i32| {
        let _ = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            btn_class,
            label,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            400,
            y,
            100,
            28,
            hwnd,
            HMENU(id as isize as *mut _),
            hinst,
            None,
        );
    };
    btn(w!("Add"), ID_ADD, 10);
    btn(w!("Edit"), ID_EDIT, 44);
    btn(w!("Delete"), ID_DEL, 78);
    btn(w!("OK"), ID_OK, 260);
    btn(w!("Cancel"), ID_CANCEL, 294);

    // Configure ListView columns + extended style
    let list = GetDlgItem(hwnd, ID_LIST).unwrap_or_default();
    SendMessageW(
        list,
        LVM_SETEXTENDEDLISTVIEWSTYLE,
        WPARAM(0),
        LPARAM((LVS_EX_FULLROWSELECT | LVS_EX_GRIDLINES) as isize),
    );

    let add_col = |idx: i32, label: &str, w: i32| {
        let mut text = to_wide(label);
        let col = LVCOLUMNW {
            mask: LVCF_TEXT | LVCF_WIDTH | LVCF_SUBITEM,
            cx: w,
            pszText: PWSTR(text.as_mut_ptr()),
            iSubItem: idx,
            ..Default::default()
        };
        SendMessageW(
            list,
            LVM_INSERTCOLUMNW,
            WPARAM(idx as usize),
            LPARAM(&col as *const _ as isize),
        );
    };
    add_col(0, "Name", 200);
    add_col(1, "Shortcut", 80);
    add_col(2, "Color", 80);

    refresh_list(hwnd);
}

unsafe fn refresh_list(hwnd: HWND) {
    let list = match GetDlgItem(hwnd, ID_LIST) {
        Ok(h) => h,
        Err(_) => return,
    };
    SendMessageW(list, LVM_DELETEALLITEMS, WPARAM(0), LPARAM(0));
    EDITED.with(|e| {
        if let Some(defs) = e.borrow().as_ref() {
            for (i, d) in defs.iter().enumerate() {
                let mut name = to_wide(&d.name);
                let item = LVITEMW {
                    mask: LVIF_TEXT,
                    iItem: i as i32,
                    iSubItem: 0,
                    pszText: PWSTR(name.as_mut_ptr()),
                    ..Default::default()
                };
                SendMessageW(
                    list,
                    LVM_INSERTITEMW,
                    WPARAM(0),
                    LPARAM(&item as *const _ as isize),
                );
                let mut sc = to_wide(&d.shortcut.to_string());
                let sub1 = LVITEMW {
                    mask: LVIF_TEXT,
                    iItem: i as i32,
                    iSubItem: 1,
                    pszText: PWSTR(sc.as_mut_ptr()),
                    ..Default::default()
                };
                SendMessageW(
                    list,
                    LVM_SETITEMW,
                    WPARAM(0),
                    LPARAM(&sub1 as *const _ as isize),
                );
                let color_str = format!("#{:06X}", d.color & 0xFFFFFF);
                let mut col = to_wide(&color_str);
                let sub2 = LVITEMW {
                    mask: LVIF_TEXT,
                    iItem: i as i32,
                    iSubItem: 2,
                    pszText: PWSTR(col.as_mut_ptr()),
                    ..Default::default()
                };
                SendMessageW(
                    list,
                    LVM_SETITEMW,
                    WPARAM(0),
                    LPARAM(&sub2 as *const _ as isize),
                );
            }
        }
    });
}

unsafe fn selected_index(hwnd: HWND) -> Option<usize> {
    let list = GetDlgItem(hwnd, ID_LIST).ok()?;
    let res = SendMessageW(
        list,
        LVM_GETNEXTITEM,
        WPARAM(usize::MAX),
        LPARAM(LVNI_SELECTED as isize),
    );
    if res.0 < 0 {
        None
    } else {
        Some(res.0 as usize)
    }
}

extern "system" fn settings_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                let hinst: HMODULE = GetModuleHandleW(None).unwrap_or_default();
                create_controls(hwnd, hinst);
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wp.0 & 0xFFFF) as i32;
                match id {
                    ID_ADD => {
                        if let Some(new_def) = crate::settings_edit::show(hwnd, None) {
                            EDITED.with(|e| {
                                if let Some(defs) = e.borrow_mut().as_mut() {
                                    defs.push(new_def);
                                }
                            });
                            refresh_list(hwnd);
                        }
                    }
                    ID_EDIT => {
                        if let Some(idx) = selected_index(hwnd) {
                            let cur = EDITED.with(|e| {
                                e.borrow()
                                    .as_ref()
                                    .and_then(|v| v.get(idx).cloned())
                            });
                            if let Some(c) = cur {
                                if let Some(updated) =
                                    crate::settings_edit::show(hwnd, Some(c))
                                {
                                    EDITED.with(|e| {
                                        if let Some(defs) = e.borrow_mut().as_mut() {
                                            defs[idx] = updated;
                                        }
                                    });
                                    refresh_list(hwnd);
                                }
                            }
                        }
                    }
                    ID_DEL => {
                        if let Some(idx) = selected_index(hwnd) {
                            EDITED.with(|e| {
                                if let Some(defs) = e.borrow_mut().as_mut() {
                                    if idx < defs.len() {
                                        defs.remove(idx);
                                    }
                                }
                            });
                            refresh_list(hwnd);
                        }
                    }
                    ID_OK => {
                        SAVED.with(|s| *s.borrow_mut() = true);
                        let _ = DestroyWindow(hwnd);
                    }
                    ID_CANCEL => {
                        SAVED.with(|s| *s.borrow_mut() = false);
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                }
                LRESULT(0)
            }
            WM_NOTIFY => {
                let nmhdr = &*(lp.0 as *const NMHDR);
                if nmhdr.idFrom == ID_LIST as usize && nmhdr.code == NM_DBLCLK {
                    PostMessageW(
                        hwnd,
                        WM_COMMAND,
                        WPARAM(ID_EDIT as usize),
                        LPARAM(0),
                    )
                    .ok();
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                SAVED.with(|s| *s.borrow_mut() = false);
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => LRESULT(0),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
```

Add to `main.rs` (after `mod tags;`):

```rust
mod tags;
mod settings;
mod settings_edit;
```

(`settings_edit` is created in Task 8.)

- [ ] **Step 2: Stub `settings_edit` so the build links**

Create `src/settings_edit.rs` with a placeholder that always returns `None`:

```rust
use windows::Win32::Foundation::HWND;

use crate::tags::TagDef;

pub fn show(_parent: HWND, _current: Option<TagDef>) -> Option<TagDef> {
    None
}
```

This lets Task 7 build before Task 8 fills the body in.

- [ ] **Step 3: Verify build**

Run: `cargo build`
Expected: success.

- [ ] **Step 4: Commit**

```powershell
git add src/main.rs src/settings.rs src/settings_edit.rs
git commit -m "feat: settings dialog skeleton with listview"
```

---

## Task 8: Settings sub-dialog — add/edit single tag

**Files:**
- Modify: `src/settings_edit.rs`

- [ ] **Step 1: Replace stub with real implementation**

Replace the contents of `src/settings_edit.rs`:

```rust
use std::cell::RefCell;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::tags::TagDef;

const ID_NAME: i32 = 2001;
const ID_SHORTCUT: i32 = 2002;
const ID_COLOR_BTN: i32 = 2003;
const ID_OK: i32 = 2004;
const ID_CANCEL: i32 = 2005;

const RESERVED: &[char] = &['F', 'B', 'S'];

thread_local! {
    static CURRENT: RefCell<Option<TagDef>> = RefCell::new(None);
    static RESULT: RefCell<Option<TagDef>> = RefCell::new(None);
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn show(parent: HWND, current: Option<TagDef>) -> Option<TagDef> {
    let initial = current.unwrap_or(TagDef {
        name: String::new(),
        shortcut: 'A',
        color: 0xCCCCCC,
    });
    CURRENT.with(|c| *c.borrow_mut() = Some(initial));
    RESULT.with(|r| *r.borrow_mut() = None);

    unsafe {
        let hinst: HMODULE = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return None,
        };
        let class_name = w!("qvTagEditWnd");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(edit_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 as usize + 1) as *mut _),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let _ = EnableWindow(parent, false);

        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class_name,
            w!("Tag"),
            WS_CAPTION | WS_SYSMENU | WS_VISIBLE | WS_POPUP,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            360,
            220,
            parent,
            None,
            hinst,
            None,
        )
        .ok();

        if let Some(hwnd) = hwnd {
            let mut msg = MSG::default();
            while IsWindow(hwnd).as_bool() && GetMessageW(&mut msg, None, 0, 0).into() {
                if !IsDialogMessageW(hwnd, &msg).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        let _ = EnableWindow(parent, true);
        let _ = SetForegroundWindow(parent);
    }

    RESULT.with(|r| r.borrow_mut().take())
}

unsafe fn create_controls(hwnd: HWND, hinst: HMODULE) {
    let edit_class = w!("EDIT");
    let static_class = w!("STATIC");
    let btn_class = w!("BUTTON");

    let label = |text: PCWSTR, x: i32, y: i32| {
        let _ = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            static_class,
            text,
            WS_CHILD | WS_VISIBLE,
            x,
            y,
            80,
            20,
            hwnd,
            HMENU(std::ptr::null_mut()),
            hinst,
            None,
        );
    };
    label(w!("Name:"), 10, 14);
    label(w!("Shortcut:"), 10, 50);
    label(w!("Color:"), 10, 86);

    let _ = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        edit_class,
        PCWSTR::null(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        100,
        10,
        220,
        24,
        hwnd,
        HMENU(ID_NAME as isize as *mut _),
        hinst,
        None,
    );
    let _ = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        edit_class,
        PCWSTR::null(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_UPPERCASE as u32),
        100,
        46,
        40,
        24,
        hwnd,
        HMENU(ID_SHORTCUT as isize as *mut _),
        hinst,
        None,
    );
    let _ = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        btn_class,
        w!("Choose..."),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        100,
        82,
        100,
        28,
        hwnd,
        HMENU(ID_COLOR_BTN as isize as *mut _),
        hinst,
        None,
    );
    let _ = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        btn_class,
        w!("OK"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        140,
        140,
        90,
        28,
        hwnd,
        HMENU(ID_OK as isize as *mut _),
        hinst,
        None,
    );
    let _ = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        btn_class,
        w!("Cancel"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        240,
        140,
        90,
        28,
        hwnd,
        HMENU(ID_CANCEL as isize as *mut _),
        hinst,
        None,
    );

    // Populate fields from CURRENT
    CURRENT.with(|c| {
        if let Some(def) = c.borrow().as_ref() {
            let name_w = to_wide(&def.name);
            SetWindowTextW(GetDlgItem(hwnd, ID_NAME).unwrap_or_default(), PCWSTR(name_w.as_ptr())).ok();
            let sc = to_wide(&def.shortcut.to_string());
            SetWindowTextW(GetDlgItem(hwnd, ID_SHORTCUT).unwrap_or_default(), PCWSTR(sc.as_ptr())).ok();
        }
    });
}

unsafe fn read_text(hwnd: HWND, id: i32) -> String {
    let h = match GetDlgItem(hwnd, id) {
        Ok(h) => h,
        Err(_) => return String::new(),
    };
    let len = GetWindowTextLengthW(h);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let read = GetWindowTextW(h, &mut buf);
    String::from_utf16_lossy(&buf[..read as usize])
}

fn validate(name: &str, shortcut: &str) -> std::result::Result<char, &'static str> {
    if name.trim().is_empty() {
        return Err("Name darf nicht leer sein.");
    }
    let mut chars = shortcut.chars();
    let first = chars.next().ok_or("Shortcut fehlt.")?;
    if chars.next().is_some() {
        return Err("Shortcut: nur ein Buchstabe.");
    }
    let up = first.to_ascii_uppercase();
    if !up.is_ascii_alphabetic() {
        return Err("Shortcut: A-Z.");
    }
    if RESERVED.contains(&up) {
        return Err("Shortcut reserviert (F/B/S).");
    }
    Ok(up)
}

unsafe fn pick_color(hwnd: HWND) {
    let mut current_color: u32 = CURRENT.with(|c| {
        c.borrow()
            .as_ref()
            .map(|d| d.color)
            .unwrap_or(0xCCCCCC)
    });
    // ChooseColor uses 0x00BBGGRR; convert from 0x00RRGGBB
    let bgr = ((current_color & 0xFF) << 16)
        | (current_color & 0xFF00)
        | ((current_color >> 16) & 0xFF);
    let mut custom = [0u32; 16];
    let mut cc = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: hwnd,
        rgbResult: COLORREF(bgr),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_FULLOPEN | CC_RGBINIT,
        ..Default::default()
    };
    if ChooseColorW(&mut cc).as_bool() {
        let bgr = cc.rgbResult.0;
        current_color = ((bgr & 0xFF) << 16)
            | (bgr & 0xFF00)
            | ((bgr >> 16) & 0xFF);
        CURRENT.with(|c| {
            if let Some(def) = c.borrow_mut().as_mut() {
                def.color = current_color & 0xFFFFFF;
            }
        });
    }
}

extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                let hinst: HMODULE = GetModuleHandleW(None).unwrap_or_default();
                create_controls(hwnd, hinst);
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wp.0 & 0xFFFF) as i32;
                match id {
                    ID_COLOR_BTN => pick_color(hwnd),
                    ID_OK => {
                        let name = read_text(hwnd, ID_NAME).trim().to_string();
                        let sc = read_text(hwnd, ID_SHORTCUT);
                        match validate(&name, &sc) {
                            Ok(shortcut) => {
                                let color = CURRENT.with(|c| {
                                    c.borrow()
                                        .as_ref()
                                        .map(|d| d.color)
                                        .unwrap_or(0xCCCCCC)
                                });
                                RESULT.with(|r| {
                                    *r.borrow_mut() = Some(TagDef { name, shortcut, color });
                                });
                                let _ = DestroyWindow(hwnd);
                            }
                            Err(err) => {
                                let msg_w = to_wide(err);
                                MessageBoxW(
                                    hwnd,
                                    PCWSTR(msg_w.as_ptr()),
                                    w!("Tag"),
                                    MB_OK | MB_ICONWARNING,
                                );
                            }
                        }
                    }
                    ID_CANCEL => {
                        RESULT.with(|r| *r.borrow_mut() = None);
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                RESULT.with(|r| *r.borrow_mut() = None);
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
```

- [ ] **Step 2: Verify build**

Run: `cargo build`
Expected: success.

- [ ] **Step 3: Commit**

```powershell
git add src/settings_edit.rs
git commit -m "feat: tag add/edit sub-dialog with color picker"
```

---

## Task 9: Cross-tag uniqueness validation in main settings dialog

**Files:**
- Modify: `src/settings.rs`

The sub-dialog only validates a single tag. We must reject duplicate names or duplicate shortcuts at the main dialog level when adding/editing.

- [ ] **Step 1: Add helper and use in ADD/EDIT branches**

Add this private helper near the top of `src/settings.rs`:

```rust
fn duplicate_check(
    defs: &[TagDef],
    candidate: &TagDef,
    skip_index: Option<usize>,
) -> Option<&'static str> {
    for (i, d) in defs.iter().enumerate() {
        if Some(i) == skip_index {
            continue;
        }
        if d.name.eq_ignore_ascii_case(&candidate.name) {
            return Some("Name bereits vergeben.");
        }
        if d.shortcut == candidate.shortcut {
            return Some("Shortcut bereits vergeben.");
        }
    }
    None
}
```

Update the `ID_ADD` branch:

```rust
                    ID_ADD => {
                        if let Some(new_def) = crate::settings_edit::show(hwnd, None) {
                            let err = EDITED.with(|e| {
                                e.borrow()
                                    .as_ref()
                                    .and_then(|v| duplicate_check(v, &new_def, None))
                            });
                            if let Some(msg) = err {
                                let w = to_wide(msg);
                                unsafe {
                                    MessageBoxW(hwnd, PCWSTR(w.as_ptr()), w!("Tag"), MB_OK | MB_ICONWARNING);
                                }
                            } else {
                                EDITED.with(|e| {
                                    if let Some(defs) = e.borrow_mut().as_mut() {
                                        defs.push(new_def);
                                    }
                                });
                                refresh_list(hwnd);
                            }
                        }
                    }
```

Update the `ID_EDIT` branch similarly (pass `Some(idx)` for `skip_index`):

```rust
                    ID_EDIT => {
                        if let Some(idx) = selected_index(hwnd) {
                            let cur = EDITED.with(|e| {
                                e.borrow().as_ref().and_then(|v| v.get(idx).cloned())
                            });
                            if let Some(c) = cur {
                                if let Some(updated) = crate::settings_edit::show(hwnd, Some(c)) {
                                    let err = EDITED.with(|e| {
                                        e.borrow()
                                            .as_ref()
                                            .and_then(|v| duplicate_check(v, &updated, Some(idx)))
                                    });
                                    if let Some(msg) = err {
                                        let w = to_wide(msg);
                                        unsafe {
                                            MessageBoxW(hwnd, PCWSTR(w.as_ptr()), w!("Tag"), MB_OK | MB_ICONWARNING);
                                        }
                                    } else {
                                        EDITED.with(|e| {
                                            if let Some(defs) = e.borrow_mut().as_mut() {
                                                defs[idx] = updated;
                                            }
                                        });
                                        refresh_list(hwnd);
                                    }
                                }
                            }
                        }
                    }
```

- [ ] **Step 2: Verify build**

Run: `cargo build`
Expected: success.

- [ ] **Step 3: Commit**

```powershell
git add src/settings.rs
git commit -m "feat: validate unique tag names and shortcuts"
```

---

## Task 10: Open settings via `S` key and persist results

**Files:**
- Modify: `src/main.rs` — `wndproc` WM_KEYDOWN, `App` helper for applying changes

- [ ] **Step 1: Add helper on App**

Insert in `impl App`:

```rust
    fn open_settings(&mut self, hwnd: HWND) {
        let current = self.tag_store.defs.clone();
        if let Some(new_defs) = settings::show(hwnd, &current) {
            self.tag_store.defs = new_defs;
            let _ = self.tag_store.save_defs(&tags::exe_dir());
        }
    }
```

- [ ] **Step 2: Wire `S` in `wndproc` WM_KEYDOWN**

In the WM_KEYDOWN match arm, before the A–Z fallthrough, add:

```rust
                        } else if key == VK_S.0 {
                            app.open_settings(hwnd);
                            redraw = true;
```

The block now reads `... else if key == VK_B.0 { ... } else if key == VK_S.0 { ... } else if (b'A' as u16..=b'Z' as u16).contains(&key) { ... }`.

- [ ] **Step 3: Verify build**

Run: `cargo build`
Expected: success.

- [ ] **Step 4: Manual smoke test**

Run: `cargo run -- C:\fotos\test.jpg`

- Press `S` → settings dialog opens.
- Click `Add` → sub-dialog opens. Enter name `favorit`, shortcut `K`, click `Choose...`, pick red, OK → new row appears.
- Click `Add` again, enter same name → "Name bereits vergeben." rejection.
- Click `Add`, name `loeschen`, shortcut `K` → "Shortcut bereits vergeben."
- Try shortcut `F` → "Shortcut reserviert (F/B/S)."
- Edit the first tag → change color, OK → row updates.
- Delete a tag → row removed.
- OK on main dialog → `target/debug/tags.json` updated.
- Cancel on main dialog → no changes saved.
- Close app, restart → tags persist.
- Press `K` → flyout updates immediately.

- [ ] **Step 5: Commit**

```powershell
git add src/main.rs
git commit -m "feat: open tag settings dialog via S key"
```

---

## Task 11: Final manual verification pass

- [ ] **Step 1: Build release**

Run: `cargo build --release`
Expected: success, no warnings.

- [ ] **Step 2: Walk through all spec requirements**

With release build, verify each item from the spec's "Testing" section:

- Open image without `tags.json` / `tags.txt` → no flyout, `S` opens empty dialog.
- Add tag with shortcut `K`, color red → save → press `K` → flyout shows red pill.
- Press `K` again → flyout hides.
- Add second tag, assign both → both pills shown.
- Restart app → tags persist.
- Try shortcut `F` in settings → rejected.
- Delete tag with assignments → flyout pill disappears for matching images; orphan stays in `tags.txt`.

- [ ] **Step 3: Confirm orphan behavior**

Manually inspect `tags.txt`. After deleting a tag definition that had assignments, the corresponding lines should still contain the now-orphan tag name. Open the affected image — flyout should not show that tag (filtered by `tags_for`).

- [ ] **Step 4: Final commit if any tweaks**

```powershell
git status
git diff
# only commit if real fixes; otherwise skip.
```

---

## Spec Coverage Self-Check

- Definitions in `tags.json` → Task 2.
- Assignments in `tags.txt`, atomic write, immediate save → Task 2 + Task 6.
- Toggle on shortcut press → Task 6.
- Flyout overlay (top-center, dark bg, colored pills, DirectWrite text) → Tasks 4–5.
- Settings dialog (S, ListView, Add/Edit/Delete, OK/Cancel) → Tasks 7–10.
- Sub-dialog with Name/Shortcut/Color, ChooseColor → Task 8.
- Validation (reserved keys, dup name, dup shortcut, single A–Z) → Tasks 8–9.
- Reload defs after OK → Task 10.
- Tree-subclass key forwarding for tag shortcuts and S → Task 6.
- Orphan tolerance for renamed/deleted tags → Tasks 2 (`tags_for` filter) + 11 (verified).
- Edge cases (missing/corrupt files, missing canonicalize) → Task 2.
