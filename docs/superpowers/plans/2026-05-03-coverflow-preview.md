# Coverflow Preview Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Show prev/next images as 20%-wide perspective-tilted side panels around the central main image, loaded asynchronously after first-paint of the main image.

**Architecture:** State-driven render with a new `AppSettings` module for persistence, async neighbor decode via `PostMessage(WM_USER + 1)` after `EndDraw`, Direct2D 2D affine skew for the tilt approximation, layout rects computed centrally so click hit-testing and rendering share the same source of truth.

**Tech Stack:** Rust 2021, `windows-rs` 0.58 (Win32 + D2D 1.0 + DirectWrite + WIC), `serde` + `serde_json` for settings persistence.

**Spec:** `docs/superpowers/specs/2026-05-03-coverflow-preview-design.md`

---

## File Structure

| File | Status | Responsibility |
|------|--------|----------------|
| `src/app_settings.rs` | Create | `AppSettings` struct, JSON load/save, default values. Holds the persistent app-wide flags (initially just `coverflow_enabled`). |
| `src/main.rs` | Modify | `App` struct gains `settings: AppSettings`, neighbor bitmap fields, and a `Layout` struct with `main_rect`/`prev_rect`/`next_rect`. Render path, key handler, mouse handlers, neighbor loader. |
| `src/settings_edit.rs` | Modify | `RESERVED` adds `'C'`. |
| `Cargo.toml` | No change | `serde` + `serde_json` already declared. |

`src/settings.rs` (the tag-edit dialog) is **not** modified — name collision is unfortunate but the existing module is purely the tag-list dialog and a rename is out of scope.

---

## Task 1: AppSettings module — load, save, defaults

**Files:**
- Create: `src/app_settings.rs`
- Modify: `src/main.rs:1-5` (mod declaration)

- [ ] **Step 1.1: Create `src/app_settings.rs` with the struct, defaults, and unit tests**

```rust
use std::fs;
use std::io;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppSettings {
    #[serde(default = "default_coverflow")]
    pub coverflow_enabled: bool,
}

fn default_coverflow() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            coverflow_enabled: default_coverflow(),
        }
    }
}

impl AppSettings {
    pub fn load(exe_dir: &Path) -> Self {
        let path = exe_dir.join("app_settings.json");
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(_) => return Self::default(),
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    pub fn save(&self, exe_dir: &Path) -> io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        atomic_write(&exe_dir.join("app_settings.json"), json.as_bytes())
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
    fs::rename(&tmp, target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn tmp_dir(name: &str) -> std::path::PathBuf {
        let mut d = env::temp_dir();
        d.push(format!("qv-app-settings-test-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn load_missing_file_returns_default() {
        let dir = tmp_dir("missing");
        let s = AppSettings::load(&dir);
        assert_eq!(s, AppSettings::default());
        assert!(s.coverflow_enabled);
    }

    #[test]
    fn save_then_load_roundtrip() {
        let dir = tmp_dir("roundtrip");
        let s = AppSettings { coverflow_enabled: false };
        s.save(&dir).unwrap();
        let loaded = AppSettings::load(&dir);
        assert_eq!(loaded, s);
    }

    #[test]
    fn malformed_json_falls_back_to_default() {
        let dir = tmp_dir("malformed");
        fs::write(dir.join("app_settings.json"), b"{not json").unwrap();
        let s = AppSettings::load(&dir);
        assert_eq!(s, AppSettings::default());
    }

    #[test]
    fn missing_field_uses_default() {
        let dir = tmp_dir("partial");
        fs::write(dir.join("app_settings.json"), b"{}").unwrap();
        let s = AppSettings::load(&dir);
        assert!(s.coverflow_enabled);
    }
}
```

- [ ] **Step 1.2: Wire the module into `main.rs`**

Open `src/main.rs` and edit the top `mod` block (currently lines 1-5). After the `mod settings_edit;` line, add `mod app_settings;`:

```rust
#![windows_subsystem = "windows"]

mod tags;
mod settings;
mod settings_edit;
mod app_settings;
```

- [ ] **Step 1.3: Run unit tests, expect all to pass**

Run: `cargo test --lib app_settings`
Expected: 4 passed (the four `#[test]` functions in step 1.1).

If tests don't fire, check that `mod app_settings;` is reachable from `main.rs` and that the file is saved.

- [ ] **Step 1.4: Build the whole crate to confirm no breakage**

Run: `cargo build`
Expected: success (warnings about unused imports inside `app_settings` are OK at this stage — `AppSettings` isn't used yet).

- [ ] **Step 1.5: Commit**

```bash
git add src/app_settings.rs src/main.rs
git commit -m "feat(settings): add AppSettings module with coverflow_enabled flag"
```

---

## Task 2: Wire AppSettings into App, add `coverflow_enabled` field

**Files:**
- Modify: `src/main.rs` — `App` struct (around line 116-133), `App::new` (around line 136-180)

- [ ] **Step 2.1: Add the field to the `App` struct**

Locate the struct (around line 116):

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
    dwrite: IDWriteFactory,
    text_format: IDWriteTextFormat,
}
```

Add the new field after `tag_store`:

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
    settings: app_settings::AppSettings,
    dwrite: IDWriteFactory,
    text_format: IDWriteTextFormat,
}
```

- [ ] **Step 2.2: Initialize the field in `App::new`**

Locate the body where `tag_store` is loaded (around line 159) and the struct literal (line 160-177). Update:

```rust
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
};
```

- [ ] **Step 2.3: Build to confirm**

Run: `cargo build`
Expected: success. Warnings about `settings` being unread are fine — used in later tasks.

- [ ] **Step 2.4: Commit**

```bash
git add src/main.rs
git commit -m "feat(app): load AppSettings on startup"
```

---

## Task 3: Reserve `C`, add toggle handler

**Files:**
- Modify: `src/settings_edit.rs:19`
- Modify: `src/main.rs` — tree-panel key forwarder (around line 863-867), main-window key handler (around line 947-1000)

- [ ] **Step 3.1: Update RESERVED in `settings_edit.rs`**

Locate line 19:

```rust
const RESERVED: &[char] = &['Q', 'B', 'S'];
```

Replace with:

```rust
const RESERVED: &[char] = &['Q', 'B', 'S', 'C'];
```

- [ ] **Step 3.2: Update tree-panel key forwarder**

Locate the block in `main.rs` around line 863-867:

```rust
if (b'A' as u16..=b'Z' as u16).contains(&key)
    && key != VK_Q.0 && key != VK_B.0
{
    SendMessageW(parent, WM_KEYDOWN, wp, lp);
    return LRESULT(0);
}
```

Replace with (so `C` does not echo back when tree has focus):

```rust
if (b'A' as u16..=b'Z' as u16).contains(&key)
    && key != VK_Q.0 && key != VK_B.0 && key != VK_C.0
{
    SendMessageW(parent, WM_KEYDOWN, wp, lp);
    return LRESULT(0);
}
```

- [ ] **Step 3.3: Add `C` toggle in the main-window key handler**

Locate the chain in `main.rs` around line 947-955:

```rust
} else if key == VK_Q.0 {
    app.reset_fit();
    redraw = true;
} else if key == VK_B.0 {
    app.toggle_tree(hwnd);
    redraw = true;
} else if key == VK_S.0 {
    open_settings = true;
} else if (b'A' as u16..=b'Z' as u16).contains(&key) {
    if key != VK_Q.0 && key != VK_B.0 && key != VK_S.0 {
```

Insert a new branch for `C` before the catch-all, and add `C` to the skip list:

```rust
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
    let _ = app.settings.save(&tags::exe_dir());
    redraw = true;
} else if (b'A' as u16..=b'Z' as u16).contains(&key) {
    if key != VK_Q.0 && key != VK_B.0 && key != VK_S.0 && key != VK_C.0 {
```

- [ ] **Step 3.4: Build**

Run: `cargo build`
Expected: success.

- [ ] **Step 3.5: Manual smoke test**

Run: `cargo run` (open a folder via the standard file dialog the app shows)

1. Press `C` — observe console / no crash. Setting changes silently (no visual difference yet — render path is unchanged).
2. Close the app, look at the directory next to the `qv.exe` (target/debug) for `app_settings.json` — should contain `"coverflow_enabled": false` after one toggle.
3. Reopen, press `C` again — should flip back to `true`.

- [ ] **Step 3.6: Commit**

```bash
git add src/main.rs src/settings_edit.rs
git commit -m "feat(settings): reserve C and toggle coverflow_enabled with persistence"
```

---

## Task 4: Layout rects — `Layout` struct + `compute_layout`

**Files:**
- Modify: `src/main.rs` — `image_rect` (around line 475-481), all callers of `image_rect`

- [ ] **Step 4.1: Add a `Layout` struct above the `App` struct**

Locate the area around line 115 (just above `struct App {`). Add:

```rust
#[derive(Clone, Copy)]
struct Layout {
    main_rect: RECT,
    prev_rect: RECT,
    next_rect: RECT,
}
```

- [ ] **Step 4.2: Replace `image_rect` with `compute_layout`**

Locate the function (line 475-481):

```rust
fn image_rect(&self, hwnd: HWND) -> RECT {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    rc
}
```

Replace with two functions:

```rust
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
```

- [ ] **Step 4.3: Build**

Run: `cargo build`
Expected: success — every existing caller of `image_rect` keeps working since `image_rect` still returns a `RECT`.

- [ ] **Step 4.4: Manual smoke test**

Run: `cargo run`. With coverflow_enabled = true (default) the main image now occupies only the central 60% of the window — left and right 20% are black. Press `C` to disable; image fills the full width again.

This is the first user-visible change.

- [ ] **Step 4.5: Commit**

```bash
git add src/main.rs
git commit -m "feat(layout): split client area into main/prev/next rects"
```

---

## Task 5: Async neighbor loading

**Files:**
- Modify: `src/main.rs` — `App` struct (add fields), `App::new` (init), `step` (mark dirty), `load_current` (mark dirty), `render` (post message after EndDraw), main `WndProc` (handle `WM_USER_LOAD_NEIGHBORS`)

- [ ] **Step 5.1: Add the message constant**

Find `const EXTS:` near line 27 in `main.rs`. Add directly below it:

```rust
const WM_USER_LOAD_NEIGHBORS: u32 = WM_USER + 1;
```

`WM_USER` is already imported via the wildcard `use windows::Win32::UI::WindowsAndMessaging::*;`.

- [ ] **Step 5.2: Add neighbor fields to the `App` struct**

In the struct literal block from Task 2, append three fields after `settings`:

```rust
prev_bitmap: Option<ID2D1Bitmap>,
prev_img: (f32, f32),
next_bitmap: Option<ID2D1Bitmap>,
next_img: (f32, f32),
neighbors_dirty: bool,
```

So the full struct now reads:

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
    settings: app_settings::AppSettings,
    prev_bitmap: Option<ID2D1Bitmap>,
    prev_img: (f32, f32),
    next_bitmap: Option<ID2D1Bitmap>,
    next_img: (f32, f32),
    neighbors_dirty: bool,
    dwrite: IDWriteFactory,
    text_format: IDWriteTextFormat,
}
```

- [ ] **Step 5.3: Initialize the new fields in `App::new`**

In the struct literal in `App::new` add the same five fields:

```rust
tree_visible: false,
tag_store,
settings,
prev_bitmap: None,
prev_img: (0.0, 0.0),
next_bitmap: None,
next_img: (0.0, 0.0),
neighbors_dirty: true,
```

- [ ] **Step 5.4: Mark neighbors dirty when the main image changes**

Locate `step` (around line 822-830):

```rust
fn step(&mut self, dir: i32) {
    if self.files.is_empty() {
        return;
    }
    let n = self.files.len() as i32;
    let i = (self.idx as i32 + dir).rem_euclid(n);
    self.idx = i as usize;
    self.bitmap = None;
}
```

Replace the body with:

```rust
fn step(&mut self, dir: i32) {
    if self.files.is_empty() {
        return;
    }
    let n = self.files.len() as i32;
    let i = (self.idx as i32 + dir).rem_euclid(n);
    self.idx = i as usize;
    self.bitmap = None;
    self.prev_bitmap = None;
    self.next_bitmap = None;
    self.neighbors_dirty = true;
}
```

`load_current` is called from `render` when `bitmap.is_none()` and from `scan_dir` flows. It does not need to set `neighbors_dirty` itself — `step` already does, and the initial `App::new` sets it to true. Verify by `grep "load_current" src/main.rs` — only callers are `render` and `App::new` flow through `scan_dir` (which doesn't currently call `load_current`, the first `render` call handles it).

- [ ] **Step 5.5: Add the neighbor loader method**

Add this method to the `impl App { ... }` block, right after `load_current` (so around the line where `load_current` ends, near line 445). Search for `fn load_current` and place the new method immediately below the closing `}` of `load_current`.

```rust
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
    let src: IWICBitmapSource = frame.cast().ok()?;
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
```

- [ ] **Step 5.6: Schedule neighbor load after main paint**

Locate `render` and find its `EndDraw` block (around line 657):

```rust
target.PopAxisAlignedClip();
let r = target.EndDraw(None, None);
if r.is_err() {
    self.target = None;
    self.bitmap = None;
}
```

Replace with:

```rust
target.PopAxisAlignedClip();
let r = target.EndDraw(None, None);
if r.is_err() {
    self.target = None;
    self.bitmap = None;
    self.prev_bitmap = None;
    self.next_bitmap = None;
    self.neighbors_dirty = true;
}
```

Then, *after* the unsafe block of `render` ends, but still inside `fn render`, before `Ok(())`, append:

```rust
if self.neighbors_dirty && self.bitmap.is_some() {
    unsafe {
        let _ = PostMessageW(hwnd, WM_USER_LOAD_NEIGHBORS, WPARAM(0), LPARAM(0));
    }
}
```

The full tail of `render` should now look like:

```rust
            target.PopAxisAlignedClip();
            let r = target.EndDraw(None, None);
            if r.is_err() {
                self.target = None;
                self.bitmap = None;
                self.prev_bitmap = None;
                self.next_bitmap = None;
                self.neighbors_dirty = true;
            }
        }
        if self.neighbors_dirty && self.bitmap.is_some() {
            unsafe {
                let _ = PostMessageW(hwnd, WM_USER_LOAD_NEIGHBORS, WPARAM(0), LPARAM(0));
            }
        }
        Ok(())
    }
```

(There may already be an `Ok(())` at the bottom of `render` — keep it; the new block goes immediately above it.)

- [ ] **Step 5.7: Handle `WM_USER_LOAD_NEIGHBORS` in the main `WndProc`**

In `main.rs`, find the main window proc (the one that handles `WM_KEYDOWN`, `WM_PAINT`, etc. — there's exactly one defined as `extern "system" fn wnd_proc`). Search for `WM_KEYDOWN =>` to find it, then look upward for the `match msg {` line.

Add a new arm BEFORE `WM_KEYDOWN`:

```rust
m if m == WM_USER_LOAD_NEIGHBORS => {
    APP.with(|a| {
        if let Some(app) = a.borrow_mut().as_mut() {
            app.load_neighbors();
        }
    });
    let _ = InvalidateRect(hwnd, None, false);
    LRESULT(0)
}
```

- [ ] **Step 5.8: Build**

Run: `cargo build`
Expected: success.

- [ ] **Step 5.9: Manual smoke test**

Run: `cargo run`. Open a folder. Step through with arrow keys. The visible behavior should NOT change yet (no rendering of side bitmaps). But — and this is the test — the message loop must remain responsive: holding the right arrow should not stutter, and switching images should still feel instant.

If the app freezes when stepping rapidly, the loader is being called synchronously somewhere it shouldn't. Check that `load_neighbors` is **only** called from the `WM_USER_LOAD_NEIGHBORS` arm, never directly from `render`.

- [ ] **Step 5.10: Commit**

```bash
git add src/main.rs
git commit -m "feat(coverflow): async neighbor bitmap loading via PostMessage"
```

---

## Task 6: Render side previews with skew transform

**Files:**
- Modify: `src/main.rs` — `render` (around lines 593-665)

- [ ] **Step 6.1: Add the import for the transform matrix type**

At the top of `main.rs`, add to the existing windows imports:

```rust
use windows::Foundation::Numerics::Matrix3x2;
```

This goes near the other `use windows::...` lines. The `Foundation_Numerics` feature is already enabled in `Cargo.toml`.

- [ ] **Step 6.2: Add a helper method that draws one tilted neighbor**

Add this to the `impl App` block, near `render`:

```rust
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
    let angle_deg = if is_left { 6.0 } else { -6.0 };
    let skew = Matrix3x2::skew(0.0, angle_deg, cx, cy);
    unsafe {
        target.SetTransform(&skew);
        target.DrawBitmap(
            bmp,
            Some(&dest),
            0.65,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            None,
        );
        target.SetTransform(&Matrix3x2::identity());
    }
}
```

`Matrix3x2::skew(angle_x_deg, angle_y_deg, center_x, center_y)` is the `windows-rs` constructor; it skews around the given point in degrees. Verify this signature compiles before continuing — if the signature is different in the installed version of `windows-rs`, look up the actual constructor with `cargo doc --open -p windows` and adapt the call.

- [ ] **Step 6.3: Call the helper from `render`**

Locate the inner block of `render` where the main bitmap is drawn (around line 629-654, inside `if let Some(bmp) = &self.bitmap { ... draw_flyout(target, img_rc); }`).

Restructure so side previews draw **before** the main bitmap (z-order: previews underneath, main on top so manual zoom can overlap them). Replace the current `if let Some(bmp) = &self.bitmap { ... }` block with:

```rust
let layout = self.compute_layout(hwnd);
if self.settings.coverflow_enabled {
    if let Some(prev) = &self.prev_bitmap {
        self.draw_side_preview(target, prev, self.prev_img, layout.prev_rect, true);
    }
    if let Some(next) = &self.next_bitmap {
        self.draw_side_preview(target, next, self.next_img, layout.next_rect, false);
    }
}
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
```

Note: keep the existing `PushAxisAlignedClip` / `PopAxisAlignedClip` around this — but the clip rect was previously the full image area. With coverflow on, you want the clip to NOT cut off the side previews. Find the existing `PushAxisAlignedClip` (around line 622) and confirm it uses `img_rc`. With `img_rc` now == `main_rect` (60% center), the clip would slice the side previews — bad.

Replace the clip rect to use the full client area when coverflow is on:

```rust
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
```

(The variable `full` is the local `RECT` already computed in `render` — if it isn't, search for `GetClientRect(hwnd, &mut full)` near the top of `render` and confirm it's named `full`.)

- [ ] **Step 6.4: Build**

Run: `cargo build`
Expected: success. If `Matrix3x2::skew` has a different signature, fix the call to match.

- [ ] **Step 6.5: Manual smoke test**

Run: `cargo run`. Open a folder with at least 3 images.

1. With coverflow on, you should see prev image on the left (tilted, dim) and next image on the right (tilted opposite direction, dim). Main image is the center.
2. First image: prev slot is empty (black). Last image: next slot is empty.
3. Press `C` — coverflow off, main fills full width again.
4. Hold the right arrow: each step is instant, side previews "pop" in shortly after.

If side previews don't appear, check:
- `neighbors_dirty` actually flips to `false` after `load_neighbors` (sprinkle a `dbg!` if needed)
- `WM_USER_LOAD_NEIGHBORS` is reaching the wnd proc (add `eprintln!` temporarily)
- `prev_bitmap` is `Some` after the message arm runs

- [ ] **Step 6.6: Commit**

```bash
git add src/main.rs
git commit -m "feat(coverflow): draw skewed prev/next previews around main image"
```

---

## Task 7: Tag dot markers on side previews

The main image draws full tag pills (text + colored chip — see `draw_flyout`). Side previews are too small for legible text, so they show only colored **dots** — one per tag — stacked along the top-right corner of the preview slot. This matches Frage 7 answer "kleinere Punkte" (smaller dots) from brainstorming.

**Files:**
- Modify: `src/main.rs` — add a `draw_tag_dots` helper, call from render after each side preview

- [ ] **Step 7.1: Add the `draw_tag_dots` helper**

Add this method to the `impl App` block, near `draw_flyout` and `draw_side_preview`:

```rust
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
```

`D2D_POINT_2F` and `D2D1_ELLIPSE` are already in scope via the existing `Direct2D::*` and `Direct2D::Common::*` wildcard imports.

- [ ] **Step 7.2: Call the helper for prev and next in `render`**

In `render`, the block from Task 6 step 6.3 looks like:

```rust
if self.settings.coverflow_enabled {
    if let Some(prev) = &self.prev_bitmap {
        self.draw_side_preview(target, prev, self.prev_img, layout.prev_rect, true);
    }
    if let Some(next) = &self.next_bitmap {
        self.draw_side_preview(target, next, self.next_img, layout.next_rect, false);
    }
}
```

Replace with:

```rust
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
```

The `let p = p.clone();` shrugs off the borrow of `self.files` so the subsequent `self.draw_tag_dots(...)` call (which takes `&self`) does not collide.

- [ ] **Step 7.3: Build**

Run: `cargo build`
Expected: success.

- [ ] **Step 7.4: Manual smoke test**

Run: `cargo run`. Tag a few files using the existing tag shortcuts (for example, define tag `Red` with shortcut `R` and color red, then on file 5 press `R`). Step to file 4 — the right side preview (file 5) shows a red dot in the upper-right corner. Step to file 6 — the left side preview (file 5) shows the same red dot.

If the tagged file has multiple tags, the dots stack vertically (newest on top, then below).

- [ ] **Step 7.5: Commit**

```bash
git add src/main.rs
git commit -m "feat(coverflow): draw tag dots on side previews"
```

---

## Task 8: Click + double-click on previews

**Files:**
- Modify: `src/main.rs` — `WM_LBUTTONDOWN` handler (around line 1021), main `WndProc` (add `WM_LBUTTONDBLCLK`), `WNDCLASS` registration (enable double-click style)

- [ ] **Step 8.1: Enable `CS_DBLCLKS` on the main window class**

Search for `WNDCLASSW` or `RegisterClassW` in `main.rs`. Find the main window's class registration. Locate the `style:` field — if absent, add it. Set or OR-in `CS_DBLCLKS`:

```rust
let wc = WNDCLASSW {
    style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
    // ... rest unchanged
};
```

`CS_HREDRAW`, `CS_VREDRAW`, `CS_DBLCLKS` are in `windows::Win32::UI::WindowsAndMessaging`. If the existing code uses different style flags, just add `| CS_DBLCLKS` to whatever's already there.

- [ ] **Step 8.2: Update `WM_LBUTTONDOWN` to detect side-preview clicks**

Locate the existing handler (around line 1021):

```rust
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
```

Replace with:

```rust
WM_LBUTTONDOWN => {
    let x = (lp.0 & 0xFFFF) as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
    let mut handled = false;
    let mut redraw = false;
    APP.with(|a| {
        if let Some(app) = a.borrow_mut().as_mut() {
            if app.settings.coverflow_enabled {
                let layout = app.compute_layout(hwnd);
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
```

Add a small helper near the top of `main.rs` (just below the constants block):

```rust
fn pt_in_rect(x: i32, y: i32, r: &RECT) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}
```

- [ ] **Step 8.3: Add `WM_LBUTTONDBLCLK` handler**

Add a new arm in the main `WndProc` immediately after `WM_LBUTTONDOWN`:

```rust
WM_LBUTTONDBLCLK => {
    let x = (lp.0 & 0xFFFF) as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
    let mut redraw = false;
    APP.with(|a| {
        if let Some(app) = a.borrow_mut().as_mut() {
            if app.settings.coverflow_enabled {
                let layout = app.compute_layout(hwnd);
                let on_prev = pt_in_rect(x, y, &layout.prev_rect) && app.idx > 0;
                let on_next = pt_in_rect(x, y, &layout.next_rect)
                    && app.idx + 1 < app.files.len();
                if on_prev {
                    app.step(-1);
                }
                if on_next {
                    app.step(1);
                }
                if on_prev || on_next {
                    app.settings.coverflow_enabled = false;
                    let _ = app.settings.save(&tags::exe_dir());
                    redraw = true;
                }
            }
        }
    });
    if redraw {
        let _ = InvalidateRect(hwnd, None, false);
    }
    LRESULT(0)
}
```

`WM_LBUTTONDBLCLK` is fired after a `WM_LBUTTONDOWN` of the second click, so the first click already stepped — the double-click handler steps a second time and disables coverflow. Net effect: double-click on prev advances 2 backward + disables coverflow. That's a UX wart.

To avoid the double-step, track the click count via timestamps in `App` would be heavier. Simpler fix: in `WM_LBUTTONDBLCLK`, do NOT call `step` — only disable coverflow. The first `WM_LBUTTONDOWN` already moved by one. Replace the body:

```rust
WM_LBUTTONDBLCLK => {
    let x = (lp.0 & 0xFFFF) as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
    let mut redraw = false;
    APP.with(|a| {
        if let Some(app) = a.borrow_mut().as_mut() {
            if app.settings.coverflow_enabled {
                let layout = app.compute_layout(hwnd);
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
    if redraw {
        let _ = InvalidateRect(hwnd, None, false);
    }
    LRESULT(0)
}
```

Net behavior of double-click on prev: step back (from first click) → step back again? No — Windows fires `WM_LBUTTONDOWN` for click 1, then `WM_LBUTTONDBLCLK` for click 2 (NOT a second `WM_LBUTTONDOWN`). So the user steps once, then on the second click the dblclk handler fires (no extra step) and disables coverflow. Final position: idx-1 with coverflow off. That matches the spec.

- [ ] **Step 8.4: Build**

Run: `cargo build`
Expected: success.

- [ ] **Step 8.5: Manual smoke test**

Run: `cargo run`. Open a folder.

1. Single-click on the prev preview → main image becomes prev. Coverflow stays on.
2. Single-click on next preview → forward. Coverflow stays on.
3. Double-click on prev preview → main becomes prev (one step) AND coverflow turns off.
4. Press `C` to re-enable. Click on the main image area should still drag-pan as before — no regression.

- [ ] **Step 8.6: Commit**

```bash
git add src/main.rs
git commit -m "feat(coverflow): click and double-click handling on side previews"
```

---

## Task 9: Final smoke run + edge cases

**Files:** None — verification only.

- [ ] **Step 9.1: Run the full manual test plan from the spec**

Open the spec's "Testing" section (`docs/superpowers/specs/2026-05-03-coverflow-preview-design.md`) and walk through tests 1-11 in order. For each, note pass/fail.

Specifically check:

1. **First image** — prev slot empty, next visible.
2. **Last image** — next slot empty.
3. **Single-image folder** — both slots empty, main visible.
4. **Toggle persistence** — `C`, close, reopen → state preserved.
5. **Tree overlay** — `B` opens tree on top of prev preview area.
6. **Tag markers** — pills visible on side previews after a brief delay.
7. **Click navigation** — single + double click as in Task 8.5.
8. **Rapid stepping** — hold arrow, no freeze, side previews lag/pop.
9. **Manual zoom overflow** — zoom main beyond fit, main overlaps previews.
10. **Corrupt neighbor file** — drop a `.jpg` file containing junk near a real image, step past it, slot stays empty, no crash.
11. **F as tag shortcut** — verify F still triggers tag toggle when defined; coverflow change must not have re-reserved F.

- [ ] **Step 9.2: Fix any failures found**

If any test fails, write a small follow-up commit per fix. Don't rush — each fix is a real bug.

- [ ] **Step 9.3: Final build + format check**

Run: `cargo build --release`
Expected: success, no warnings introduced.

Run: `cargo clippy -- -D warnings` (if clippy is installed)
Expected: clean. If existing warnings exist on master, do not touch them — only ensure new code does not introduce additional ones.

- [ ] **Step 9.4: Commit any remaining cleanup**

```bash
git add -u
git commit -m "chore(coverflow): final cleanup after manual smoke pass" || true
```

---

## Self-Review Checklist (run before declaring complete)

- All spec sections have at least one task: layout (T4), async load (T5), render (T6), tag markers (T7), click (T8), settings (T1+T3), F-still-free verification (T9.1 #11). ✓
- Tilt option B (perspective effect) is intentionally **not** implemented — falls back to spec's documented "Option A first." If the smoke test in T6.5 finds the parallelogram look unacceptable, file a follow-up plan; do not silently swap to perspective effects mid-implementation.
- Double-click semantics deliberately don't re-step (see T8.3 reasoning) — matches spec wording "click jumps + double-click disables coverflow."
- Settings file path is `<exe_dir>/app_settings.json`, not `tags.json` — separate file to avoid coupling.
- Reserved letters are now `Q B S C` — F remains free for tag shortcuts (verified manually in T9.1 #11).

---

**End of plan.** When all tasks are checked off, this branch is ready for review and merge into master.
