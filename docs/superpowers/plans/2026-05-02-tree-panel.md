# Tree Panel Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a left-side native Win32 TreeView panel to `qv` (toggled by `B`) for browsing fixed and mapped network drives, auto-loading selected images, while preserving Left/Right arrow prev/next behavior in the current image's folder.

**Architecture:** Single-file Rust + raw Win32. Add a `SysTreeView32` child window to the main window. Direct2D continues to render only the image area. TreeView is lazily populated (drives at root, contents on expand). A `SetWindowSubclass` proc on the TreeView intercepts arrow / Enter / Space / Esc / B keys to enforce the spec's keyboard semantics. Selection changes auto-load image files. The image render area shrinks by 300 px on the left when the tree is visible; the D2D render target is dropped on layout change (matches the existing device-lost recovery path).

**Tech Stack:** Rust 2021, `windows = "0.58"` crate (adds `Win32_UI_Controls`, `Win32_Storage_FileSystem` features), Direct2D + WIC (already in use), no new external crates.

**Project conventions:**
- Repo is **not** a git repo, so steps that the writing-plans template would commit instead end in a `cargo check` + `cargo build --release` gate.
- No test framework exists; "tests" are a manual smoke checklist at the end (Task 12). Do not add a test framework as part of this plan.
- All code lives in `src/main.rs`. Keep it that way — the project's convention is single-file. Use modules within the file (`mod tree { ... }`) only if it visibly improves readability for the tree code.

**Spec:** `docs/superpowers/specs/2026-05-02-tree-panel-design.md`

---

## File Structure

| File | Change | Responsibility |
|------|--------|----------------|
| `Cargo.toml` | Modify (lines 19-30, features list) | Add `Win32_UI_Controls` and `Win32_Storage_FileSystem` features. |
| `src/main.rs` | Modify throughout | App struct fields, drive enumeration, lazy tree populate, subclass proc, key/notify handling, layout helper, toggle handler. |

No new files. No deletions.

---

## Task 1: Add windows crate features

**Files:**
- Modify: `Cargo.toml` (lines 19-30)

- [ ] **Step 1: Edit Cargo.toml**

Replace the `features = [...]` block in `[dependencies.windows]` with:

```toml
features = [
    "Win32_Foundation",
    "Win32_Graphics_Gdi",
    "Win32_Graphics_Direct2D",
    "Win32_Graphics_Direct2D_Common",
    "Win32_Graphics_Imaging",
    "Win32_Graphics_Dxgi_Common",
    "Win32_Storage_FileSystem",
    "Win32_System_Com",
    "Win32_System_LibraryLoader",
    "Win32_UI_Controls",
    "Win32_UI_WindowsAndMessaging",
    "Win32_UI_Input_KeyboardAndMouse",
]
```

- [ ] **Step 2: Verify build still works**

Run: `cargo check`
Expected: Compiles cleanly (no warnings from added features alone). If `windows` re-downloads, that's fine.

---

## Task 2: Initialise common controls + add new App fields

**Files:**
- Modify: `src/main.rs` (App struct ~line 22, `main` ~line 378)

- [ ] **Step 1: Add new imports at top of file**

Add to the `use windows::Win32::...` block:

```rust
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::UI::Controls::*;
```

- [ ] **Step 2: Add fields to App**

Modify the `App` struct (currently ends at `img: (f32, f32),`) to add:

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
}
```

And update the `App { ... }` literal in `App::new` to add:

```rust
            tree_hwnd: None,
            tree_visible: false,
```

- [ ] **Step 3: Initialise common controls in main**

In `main`, immediately after the existing `CoInitializeEx` call, add:

```rust
    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TREEVIEW_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }
```

- [ ] **Step 4: Build gate**

Run: `cargo check`
Expected: Compiles cleanly.

Run: `cargo build --release`
Expected: Build succeeds.

---

## Task 3: Drive enumeration helper

**Files:**
- Modify: `src/main.rs` (add free function above `App` impl)

- [ ] **Step 1: Add `fixed_and_remote_drives` helper**

Add this free function above `impl App` (around line 36):

```rust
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
        if kind == DRIVE_FIXED.0 || kind == DRIVE_REMOTE.0 {
            out.push(PathBuf::from(&root));
        }
    }
    out
}
```

- [ ] **Step 2: Build gate**

Run: `cargo check`
Expected: Function compiles, dead-code warning is acceptable for now.

---

## Task 4: NodeData type + insertion helper

**Files:**
- Modify: `src/main.rs` (add struct + helpers above `App` impl)

- [ ] **Step 1: Define `NodeData` and insertion helpers**

Add above `impl App`:

```rust
struct NodeData {
    path: PathBuf,
    is_dir: bool,
    populated: bool,
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn tv_insert(
    tree: HWND,
    parent: HTREEITEM,
    label: &str,
    data: NodeData,
    has_children: bool,
) -> HTREEITEM {
    let label_w = to_wide(label);
    let boxed = Box::into_raw(Box::new(data)) as isize;
    let item = TVITEMEXW {
        mask: TVIF_TEXT | TVIF_PARAM | TVIF_CHILDREN,
        pszText: PWSTR(label_w.as_ptr() as *mut u16),
        cchTextMax: label_w.len() as i32,
        cChildren: if has_children { 1 } else { 0 },
        lParam: LPARAM(boxed),
        ..Default::default()
    };
    let ins = TVINSERTSTRUCTW {
        hParent: parent,
        hInsertAfter: HTREEITEM(usize::MAX as *mut _), // TVI_LAST
        Anonymous: TVINSERTSTRUCTW_0 { itemex: item },
    };
    let res = SendMessageW(
        tree,
        TVM_INSERTITEMW,
        WPARAM(0),
        LPARAM(&ins as *const _ as isize),
    );
    HTREEITEM(res.0 as *mut _)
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
```

Note: `TVI_LAST` is `(HTREEITEM)-1`; we cast `usize::MAX` to the raw pointer.

- [ ] **Step 2: Build gate**

Run: `cargo check`
Expected: Compiles. Dead-code warnings OK at this stage.

---

## Task 5: Tree creation + initial drive population

**Files:**
- Modify: `src/main.rs` (new method `App::create_tree`)

- [ ] **Step 1: Add `create_tree` to `impl App`**

Add this method to `impl App`:

```rust
fn create_tree(&mut self, parent: HWND) -> Result<()> {
    if self.tree_hwnd.is_some() {
        return Ok(());
    }
    let class = w!("SysTreeView32");
    let style = WS_CHILD
        | WS_VISIBLE
        | WS_BORDER
        | WINDOW_STYLE(
            (TVS_HASBUTTONS | TVS_HASLINES | TVS_LINESATROOT | TVS_SHOWSELALWAYS) as u32,
        );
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

    for drive in fixed_and_remote_drives() {
        let label = drive.to_string_lossy().to_string();
        unsafe {
            tv_insert(
                tree,
                HTREEITEM(std::ptr::null_mut()), // TVI_ROOT
                &label,
                NodeData {
                    path: drive,
                    is_dir: true,
                    populated: false,
                },
                true,
            );
            // Add dummy child so the [+] glyph appears.
            // Using current item == TVI_ROOT means parent is root; we need
            // the parent to be the just-inserted drive item. tv_insert returned it,
            // but we discarded — fix below.
        }
    }
    Ok(())
}
```

- [ ] **Step 2: Capture inserted handle and add dummy child**

The first version above discards the returned `HTREEITEM`. Replace the `for drive` loop with:

```rust
    for drive in fixed_and_remote_drives() {
        let label = drive.to_string_lossy().to_string();
        unsafe {
            let parent_item = tv_insert(
                tree,
                HTREEITEM(std::ptr::null_mut()),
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
```

- [ ] **Step 3: Build gate**

Run: `cargo check`
Expected: Compiles. `create_tree` is unused — warning is OK.

---

## Task 6: Lazy populate on TVN_ITEMEXPANDING

**Files:**
- Modify: `src/main.rs` (add `App::populate_node` method)

- [ ] **Step 1: Add `populate_node` to `impl App`**

```rust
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

    // Remove dummy children (single dummy with empty path).
    unsafe {
        let mut child = SendMessageW(
            tree,
            TVM_GETNEXTITEM,
            WPARAM(TVGN_CHILD as usize),
            LPARAM(item.0 as isize),
        );
        while child.0 != 0 {
            let next = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                WPARAM(TVGN_NEXT as usize),
                LPARAM(child.0),
            );
            SendMessageW(
                tree,
                TVM_DELETEITEM,
                WPARAM(0),
                LPARAM(child.0),
            );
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
```

- [ ] **Step 2: Build gate**

Run: `cargo check`
Expected: Compiles.

---

## Task 7: Image-area layout helper + render uses it

**Files:**
- Modify: `src/main.rs` (`render` ~line 157, `WM_MOUSEWHEEL` handler ~line 294)

- [ ] **Step 1: Add `image_rect` method to `impl App`**

```rust
fn image_rect(&self, hwnd: HWND) -> RECT {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    if self.tree_visible {
        rc.left = rc.left.saturating_add(300).min(rc.right);
    }
    rc
}
```

- [ ] **Step 2: Update `render` to use `image_rect`**

Replace the first lines of `render`:

```rust
    fn render(&mut self, hwnd: HWND) -> Result<()> {
        let rc = self.image_rect(hwnd);
        let cw = (rc.right - rc.left) as u32;
        let ch = (rc.bottom - rc.top) as u32;
        if cw == 0 || ch == 0 {
            return Ok(());
        }
        self.ensure_target(hwnd, cw, ch)?;
```

The `dx`/`dy` math inside currently computes positions relative to (0,0) of the render target. The render target is created against the main HWND but `ensure_target` does not offset to the image area; the simplest correct approach is to position the render target's origin to match the image area by translating draw coordinates. Update the draw rect inside the `if let Some(bmp) = &self.bitmap` block to add `rc.left as f32` and `rc.top as f32` to `dx` and `dy`:

```rust
                let dx = (cw_f - dw) * 0.5 + self.pan.0 + rc.left as f32;
                let dy = (ch_f - dh) * 0.5 + self.pan.1 + rc.top as f32;
```

The render target already covers the full window (its size is set via `ensure_target`'s `w, h` arguments). Update the `ensure_target` call to pass the *full* window size, then clip drawing via a `PushAxisAlignedClip`/`PopAxisAlignedClip` pair so the image cannot bleed under the tree:

In `render`, replace `self.ensure_target(hwnd, cw, ch)?;` with:

```rust
        let mut full = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut full);
        }
        let fw = (full.right - full.left) as u32;
        let fh = (full.bottom - full.top) as u32;
        self.ensure_target(hwnd, fw, fh)?;
```

And inside the `unsafe { target.BeginDraw(); ... }` block, immediately after `target.Clear(...)`, add:

```rust
            let clip = D2D_RECT_F {
                left: rc.left as f32,
                top: rc.top as f32,
                right: rc.right as f32,
                bottom: rc.bottom as f32,
            };
            target.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
```

And immediately before `let r = target.EndDraw(None, None);` add:

```rust
            target.PopAxisAlignedClip();
```

- [ ] **Step 3: Update WM_MOUSEWHEEL fit calculation**

In `WM_MOUSEWHEEL` (around line 294), the wheel handler computes `cw`/`ch` from `GetClientRect`. Replace those lines so it uses the same image area:

```rust
                            let rc = app.image_rect(hwnd);
                            let cw = (rc.right - rc.left) as f32;
                            let ch = (rc.bottom - rc.top) as f32;
```

(Replace the existing `let mut rc = RECT::default(); let _ = GetClientRect(...); let cw = ...; let ch = ...;` block.)

- [ ] **Step 4: Build gate**

Run: `cargo check`
Expected: Compiles.

Run: `cargo build --release && ./target/release/qv.exe <some.jpg>`
Expected: Image displays exactly as before (tree not yet wired in). Confirm no regression.

---

## Task 8: WM_NOTIFY handling for expand and select-changed

**Files:**
- Modify: `src/main.rs` (`wndproc` add `WM_NOTIFY` arm)

- [ ] **Step 1: Add `App::load_path`**

```rust
fn load_path(&mut self, path: &PathBuf) {
    self.scan_dir(path);
    self.bitmap = None;
}
```

- [ ] **Step 2: Add `WM_NOTIFY` arm to `wndproc`**

Inside the `match msg` block, before the `_ => DefWindowProcW(...)` fallback, add:

```rust
            WM_NOTIFY => {
                let nmhdr = &*(lp.0 as *const NMHDR);
                let mut redraw = false;
                if let Some(tree) = APP.with(|a| a.borrow().as_ref().and_then(|app| app.tree_hwnd)) {
                    if nmhdr.hwndFrom == tree {
                        match nmhdr.code {
                            TVN_ITEMEXPANDINGW => {
                                let nm = &*(lp.0 as *const NMTREEVIEWW);
                                if nm.action == TVE_EXPAND.0 {
                                    let item = nm.itemNew.hItem;
                                    APP.with(|a| {
                                        if let Some(app) = a.borrow_mut().as_mut() {
                                            app.populate_node(item);
                                        }
                                    });
                                }
                            }
                            TVN_SELCHANGEDW => {
                                let nm = &*(lp.0 as *const NMTREEVIEWW);
                                let item = nm.itemNew.hItem;
                                APP.with(|a| {
                                    if let Some(app) = a.borrow_mut().as_mut() {
                                        let payload = tv_get_data(tree, item)
                                            .map(|d| (d.path.clone(), d.is_dir));
                                        if let Some((p, false)) = payload {
                                            if p
                                                .extension()
                                                .and_then(|e| e.to_str())
                                                .map(|e| EXTS.iter().any(|x| x.eq_ignore_ascii_case(e)))
                                                .unwrap_or(false)
                                            {
                                                app.load_path(&p);
                                                redraw = true;
                                            }
                                        }
                                    }
                                });
                            }
                            TVN_DELETEITEMW => {
                                let nm = &*(lp.0 as *const NMTREEVIEWW);
                                if nm.itemOld.lParam.0 != 0 {
                                    let _ = Box::from_raw(nm.itemOld.lParam.0 as *mut NodeData);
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
```

Note: `TVN_ITEMEXPANDINGW`, `TVN_SELCHANGEDW`, `TVN_DELETEITEMW` are `u32` constants in the `windows` crate; `nmhdr.code` is `u32`.

- [ ] **Step 3: Build gate**

Run: `cargo check`
Expected: Compiles. Resolve any namespace-import issues (you may need `use windows::Win32::UI::Controls::*;` already added in Task 2).

---

## Task 9: B key — toggle tree, create on first use, expand to current image

**Files:**
- Modify: `src/main.rs` (`WM_KEYDOWN` arm, `App::expand_to_path`)

- [ ] **Step 1: Add `expand_to_path` to `impl App`**

```rust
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
    components.reverse(); // root → leaf

    // Find root drive item.
    let drive_root = components.first().cloned().unwrap_or_default();
    let mut current = unsafe {
        SendMessageW(
            tree,
            TVM_GETNEXTITEM,
            WPARAM(TVGN_ROOT as usize),
            LPARAM(0),
        )
    };
    let mut handle = HTREEITEM(current.0 as *mut _);
    let mut found_root = false;
    while current.0 != 0 {
        let h = HTREEITEM(current.0 as *mut _);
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
        // Expand current handle (populates children if needed).
        unsafe {
            SendMessageW(
                tree,
                TVM_EXPAND,
                WPARAM(TVE_EXPAND.0 as usize),
                LPARAM(handle.0 as isize),
            );
        }
        self.populate_node(handle); // ensure children exist even if notification path didn't run

        // Find child whose path matches comp.
        let mut next_h: Option<HTREEITEM> = None;
        let mut child = unsafe {
            SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                WPARAM(TVGN_CHILD as usize),
                LPARAM(handle.0 as isize),
            )
        };
        while child.0 != 0 {
            let h = HTREEITEM(child.0 as *mut _);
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
            LPARAM(handle.0 as isize),
        );
        SendMessageW(
            tree,
            TVM_ENSUREVISIBLE,
            WPARAM(0),
            LPARAM(handle.0 as isize),
        );
    }
}
```

- [ ] **Step 2: Add `paths_eq` helper above `impl App`**

```rust
fn paths_eq(a: &std::path::Path, b: &std::path::Path) -> bool {
    let ca = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let cb = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    ca == cb
}
```

- [ ] **Step 3: Add `App::toggle_tree`**

```rust
fn toggle_tree(&mut self, parent: HWND) {
    if self.tree_hwnd.is_none() {
        if self.create_tree(parent).is_err() {
            return;
        }
        self.tree_visible = true;
        let cur = self.files.get(self.idx).cloned();
        if let Some(p) = cur {
            self.expand_to_path(&p);
        }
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
    // Drop render target so next paint rebuilds at new image-area size.
    self.target = None;
    self.bitmap = None;
}
```

- [ ] **Step 4: Wire `B` key in WM_KEYDOWN**

In the existing `WM_KEYDOWN` arm, inside the `APP.with` closure, add a new branch alongside the existing `VK_F` branch:

```rust
                        } else if key == VK_B.0 {
                            app.toggle_tree(hwnd);
                            redraw = true;
                        }
```

The existing `VK_F` branch ends with `redraw = true;` — your new `else if` block should be inserted before the closing brace of the `if let Some(app)` block.

- [ ] **Step 5: Build gate**

Run: `cargo check`
Expected: Compiles.

Run: `cargo build --release && ./target/release/qv.exe <some.jpg>`
Expected: Press `B`. Tree appears, drives listed, current image's path expanded and selected.

---

## Task 10: WM_SIZE updates tree position

**Files:**
- Modify: `src/main.rs` (`WM_SIZE` arm)

- [ ] **Step 1: Update `WM_SIZE` handler**

Replace the `WM_SIZE` arm:

```rust
            WM_SIZE => {
                let _w = (lp.0 & 0xFFFF) as u32;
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
                        // Drop render target; let next paint rebuild at correct size.
                        app.target = None;
                        app.bitmap = None;
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
```

(`SetWindowPos` requires the `Win32_UI_WindowsAndMessaging` feature, already enabled.)

- [ ] **Step 2: Build gate**

Run: `cargo check`
Expected: Compiles.

Run: `cargo build --release && ./target/release/qv.exe <some.jpg>`
Expected: `B` toggles tree; resizing the window keeps tree at 300 px wide and resizes image area cleanly.

---

## Task 11: TreeView subclass — keyboard overrides

**Files:**
- Modify: `src/main.rs` (subclass proc + `SetWindowSubclass` after `create_tree`)

- [ ] **Step 1: Add subclass proc**

Add as a free function (e.g. directly above `wndproc`):

```rust
extern "system" fn tree_subclass(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _ref_data: usize,
) -> LRESULT {
    unsafe {
        if msg == WM_KEYDOWN {
            let key = wp.0 as u16;
            let parent = GetParent(hwnd).unwrap_or(HWND(std::ptr::null_mut()));
            if key == VK_LEFT.0 || key == VK_RIGHT.0 || key == VK_ESCAPE.0 || key == VK_B.0 {
                let _ = SendMessageW(parent, WM_KEYDOWN, wp, lp);
                return LRESULT(0);
            }
            if key == VK_RETURN.0 || key == VK_SPACE.0 {
                // If selection is a folder, toggle expand. Otherwise swallow.
                let sel = SendMessageW(
                    hwnd,
                    TVM_GETNEXTITEM,
                    WPARAM(TVGN_CARET as usize),
                    LPARAM(0),
                );
                if sel.0 != 0 {
                    let h = HTREEITEM(sel.0 as *mut _);
                    let is_dir = APP.with(|a| {
                        a.borrow()
                            .as_ref()
                            .and_then(|_| tv_get_data(hwnd, h).map(|d| d.is_dir))
                            .unwrap_or(false)
                    });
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
```

- [ ] **Step 2: Install subclass at end of `create_tree`**

At the end of `App::create_tree` (before `Ok(())`), add:

```rust
    unsafe {
        let _ = SetWindowSubclass(tree, Some(tree_subclass), 0, 0);
    }
```

`SetWindowSubclass` lives in `Win32_UI_Shell` *or* `Win32_UI_Controls` depending on the windows-rs version. For 0.58 it is in `windows::Win32::UI::Shell`. If the `cargo check` step fails on the import, add `Win32_UI_Shell` to features in `Cargo.toml` and `use windows::Win32::UI::Shell::*;` at the top of the file.

- [ ] **Step 3: Build gate**

Run: `cargo check`
Expected: Compiles. If `SetWindowSubclass` is unresolved, add the `Win32_UI_Shell` feature and re-check.

Run: `cargo build --release && ./target/release/qv.exe <some.jpg>`
Expected:
- `B` opens tree, `B` again closes.
- Up/Down moves selection; selecting a `.jpg`/`.png`/`.jpeg` file loads it.
- Left/Right loads prev/next image in the current image's folder, even when tree is focused.
- Enter/Space on a folder toggles expand/collapse.
- Esc closes the window.

---

## Task 12: Manual smoke checklist

This task does not produce code; it is the verification gate before considering the feature done. Execute every item against a fresh `cargo build --release` binary.

- [ ] Launch with an image: `./target/release/qv.exe D:\some\photo.jpg`. Image renders.
- [ ] Press `B`. Tree panel appears at 300 px width on the left. Image area shrinks but renders correctly (no smearing under tree, no stretched aspect).
- [ ] Tree shows current image's drive letter (and other fixed/network drives), expanded down to and including the loaded image, with the image item selected and visible.
- [ ] Press `Up` / `Down` repeatedly across image-file nodes — each new selection auto-loads (image visibly changes).
- [ ] Press `Up` / `Down` onto a folder node — image stays unchanged (no auto-load on folders).
- [ ] Press `Right` while tree focused but selection is on a folder in another drive — viewer advances to the *next* image in the **currently displayed image's** folder (not the tree-selected folder).
- [ ] Press `Left` similarly — previous image in current folder.
- [ ] Press `Enter` on a folder — folder expands. Press again — collapses.
- [ ] Press `Space` on a folder — same as Enter.
- [ ] Press `Enter` / `Space` on a file — nothing happens (no error, no double-load).
- [ ] Press `B` again — tree hides. Image area expands to full window, render scales up cleanly.
- [ ] Press `B` once more — tree reappears with the same expansion state (no re-expand to current image).
- [ ] Resize window — tree remains 300 px wide, image area resizes, no D2D errors visible.
- [ ] Expand a folder containing many subfolders + images — folders appear first, files after, both alphabetic, only `.jpg`/`.jpeg`/`.png` files visible.
- [ ] Expand a system folder you cannot read (e.g. `C:\System Volume Information`) — silently shows no children, no crash.
- [ ] Verify NAS / mapped network drive (`Z:\` style) appears in the root list and expands to show shares' contents.
- [ ] Verify a USB stick / DVD (when present) does **not** appear.
- [ ] Press `Esc` while tree is focused — window closes cleanly (process exits).

---

## Self-review checklist (run before handing plan off)

- [x] Spec coverage: B toggle (T9), 300 px panel (T7/T9/T10), drive enumeration with NAS (T3), lazy populate (T6), folders-then-files sort (T6), image-only filter (T6), no gray-out (no task — correctly absent), auto-load on selection (T8), Left/Right preserved via subclass (T11), Enter/Space expand (T11), initial expand to current image (T9), drop target on layout change (T9/T10), no crash on permission errors (T6), only fixed + remote drives (T3), no UNC bare paths (covered by drive enumeration, no extra logic needed).
- [x] No "TBD" / "implement later" / "appropriate error handling" placeholders.
- [x] All field names and method names consistent (`tree_hwnd`, `tree_visible`, `create_tree`, `toggle_tree`, `populate_node`, `expand_to_path`, `load_path`, `image_rect`, `paths_eq`, `tree_subclass`, `tv_insert`, `tv_get_data`, `to_wide`, `fixed_and_remote_drives`).
- [x] Task 11's `Win32_UI_Shell` fallback noted up front.
- [x] Task 7's interaction between full-window render target and clipped image-area drawing handled explicitly.
