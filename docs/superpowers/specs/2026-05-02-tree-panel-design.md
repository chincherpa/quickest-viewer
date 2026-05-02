# Tree Panel for qv

**Date:** 2026-05-02
**Status:** Approved design
**Scope:** Add a left-side filesystem tree panel to the `qv` image viewer for navigating to other images.

## Goal

After an image is loaded, pressing `B` toggles a left-side tree panel showing the filesystem. The user can navigate the tree to any image file on any fixed drive and have it loaded into the viewer. Existing left/right arrow behavior (previous/next image in current folder) is preserved while the tree has focus.

## User-facing behavior

### Toggle

- `B` toggles tree panel visibility (open if hidden, close if visible).
- `Esc` continues to close the window (unchanged).

### Layout

- Tree panel: fixed width 300 px, full client height, anchored to the left edge.
- Image render area: client rect minus the 300 px on the left when tree is visible; full client rect when hidden.
- No splitter, no user-resizable panel.

### Tree contents

- Roots: fixed drives (`DRIVE_FIXED`) and mapped network drives (`DRIVE_REMOTE`, e.g. NAS shares mounted as drive letters). Removable, optical, and unknown drives are excluded to avoid stalls.
- Each folder node lists, on lazy expansion:
  - All subfolders (no "has-images" filter, no gray-out).
  - Image files only — extensions in the existing `EXTS` constant (`jpg`, `jpeg`, `png`).
  - Sort order: folders first, then files; both alphabetic, case-insensitive.
- Folder nodes always show the expand glyph (`+`) until first expanded, even if empty. After first expansion the glyph reflects the real children.

### Tree keyboard

While the tree has focus:

| Key | Action |
|-----|--------|
| `Up` / `Down` | Move selection. If new selection is an image file, load it (auto-load on highlight). |
| `Left` / `Right` | Previous / next image in the **current image's folder** (same as when tree is hidden). Default TreeView collapse/expand behavior on these keys is overridden. |
| `Enter` / `Space` | If selected node is a folder, toggle expand/collapse. Swallowed for files. |
| `Esc` | Close the window (forwarded to main window proc). |
| `B` | Toggle tree (forwarded to main window proc). |

### Selection vs. "current folder"

- "Current folder" = parent directory of the currently displayed image. Left/Right always wrap within this folder, regardless of where the tree selection sits.
- Loading an image from the tree updates "current folder" to the parent of that image (existing `scan_dir` is invoked with the new path).

### Initial expand on first open

When `B` opens the tree for the first time in a session, the panel auto-expands the path from drive root down to the currently displayed image, selects that image's node, and ensures it is visible. Re-opening after a manual close preserves whatever the user last had expanded; no re-expansion.

## Architecture

All changes live in `src/main.rs`. The viewer remains a single-binary, single-file app.

### `App` additions

```rust
struct App {
    // ...existing fields...
    tree_hwnd: Option<HWND>,   // child TreeView; created on first show
    tree_visible: bool,        // current visibility state
}
```

`tree_hwnd == None` means "never created". After first creation, `tree_visible` toggles `ShowWindow` between `SW_SHOW` and `SW_HIDE`. The HWND is reused.

### Window composition

- Main window class is unchanged.
- Tree panel is a native `WC_TREEVIEW` (`SysTreeView32`) child window with styles `WS_CHILD | WS_VISIBLE | WS_BORDER | TVS_HASBUTTONS | TVS_HASLINES | TVS_LINESATROOT | TVS_SHOWSELALWAYS`.
- The Direct2D `HwndRenderTarget` is still attached to the main window. The tree, being a child window, paints over its own region; D2D paints the rest.
- Image area dimensions for layout/zoom/fit math are derived from `client_rect` minus the tree's region when visible.

### Common controls init

- Add `Win32_UI_Controls` to the `windows` crate features.
- At startup (in `main`, before `CreateWindowExW` of the main window), call `InitCommonControlsEx` with `ICC_TREEVIEW_CLASSES`.

### Drive enumeration

- Add `Win32_Storage_FileSystem` to features.
- On tree creation: `GetLogicalDrives()` returns a bitmask. For each set bit, build `"X:\\"`, call `GetDriveTypeW`, keep `DRIVE_FIXED` and `DRIVE_REMOTE`.
- Network drive `read_dir` calls may block briefly on a sleeping NAS — acceptable since tree expansion is user-initiated and per-folder. No background prefetch.
- Each drive becomes a top-level `TVI_ROOT` item with one dummy child.

### Lazy population

Each tree item carries an owning struct as `lParam`:

```rust
struct NodeData {
    path: PathBuf,
    is_dir: bool,
    populated: bool,
}
```

`Box::into_raw` on insert; freed on `TVN_DELETEITEM` (via `Box::from_raw`).

`TVN_ITEMEXPANDING` with `action == TVE_EXPAND` and `!populated`:
1. Read directory entries with `std::fs::read_dir`.
2. Partition into folders and image files (filter by `EXTS`).
3. Sort each list case-insensitively.
4. Delete the dummy child.
5. Insert real children in folders-then-files order. Each folder gets a dummy child.
6. Set `populated = true`.

I/O errors (permission denied, unreadable directory) are swallowed: the node simply shows no children and `populated` is set to true so retries do not loop.

### Auto-load on selection

`TVN_SELCHANGED` handler:
- Read the new item's `NodeData`.
- If `!is_dir` and the path's extension is in `EXTS`:
  - Call a new `App::load_path(&PathBuf)` which invokes `scan_dir(parent)`, drops `bitmap`, and `InvalidateRect`s the main window.
- If `is_dir`, do nothing (no auto-load, no auto-expand on selection alone).

### TreeView subclass for key overrides

TreeView's built-in key handling for `Left`/`Right` (collapse/expand) and `Enter` (default action) conflicts with our needs. Subclass via `SetWindowSubclass`:

- `WM_KEYDOWN`:
  - `VK_LEFT` / `VK_RIGHT`: forward `WM_KEYDOWN` to main window (`SendMessageW(parent, ...)`), return 0 — swallowed by TreeView.
  - `VK_RETURN` / `VK_SPACE`: get current selection; if folder, send `TVM_EXPAND` with `TVE_TOGGLE`. Swallow.
  - `VK_ESCAPE` / `VK_B`: forward to main window, swallow.
  - Other keys: `DefSubclassProc`.

Using `B` from inside the tree must reach the main `WM_KEYDOWN` `B` handler to toggle visibility.

### Layout on `WM_SIZE`

Main `WM_SIZE`:
1. Compute image area: if `tree_visible`, `(300, 0, w, h)`; else `(0, 0, w, h)`.
2. If `tree_hwnd` exists, `SetWindowPos` it to `(0, 0, 300, h)` (always, even when hidden — cheap and keeps state correct).
3. Resize the D2D render target to the image area's pixel size, OR drop it and let the next paint rebuild (matches the existing device-lost recovery path). Drop is simpler and keeps render path identical to today.
4. `InvalidateRect` only the image area.

### Toggle handler (`B`)

In main `WM_KEYDOWN`:
1. Flip `tree_visible`.
2. If `tree_hwnd.is_none()`:
   - Create the TreeView, init common controls already done.
   - Populate fixed drives.
   - Walk current image's path top-down, expanding and selecting at each step until the image item is found; `TVM_ENSUREVISIBLE` on the final node.
3. Else: `ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE })`.
4. Trigger `WM_SIZE` reflow (post `WM_SIZE` with current size, or call layout helper directly).
5. Drop D2D target so next paint rebuilds at new image-area size; `InvalidateRect`.

### Render area

`render` already reads client rect via `GetClientRect`. Replace with helper `image_rect(hwnd, app)` that subtracts the tree width when visible. All `cw`/`ch` math (fit scale, center, pan) uses this rect. The render target is created at the image area's size.

### Mouse capture

Existing pan-drag (`WM_LBUTTONDOWN` etc.) only fires on the main window — the tree gets its own clicks and doesn't forward them. No change needed.

## Data flow

```
B pressed
  └─> wndproc(WM_KEYDOWN, VK_B)
        ├─> first time: create_tree(app, hwnd)
        │     ├─> InitCommonControlsEx (once)
        │     ├─> CreateWindowExW(WC_TREEVIEW, ...)
        │     ├─> populate fixed drives (one TVI_ROOT each + dummy)
        │     └─> expand_to_path(current_image_path)
        ├─> toggle visible flag
        ├─> ShowWindow / layout / drop D2D target
        └─> InvalidateRect

Up/Down in tree
  └─> TreeView default selection move
        └─> TVN_SELCHANGED notify to parent
              └─> if file: app.load_path(path)
                    ├─> scan_dir(parent)  // updates files + idx
                    ├─> bitmap = None
                    └─> InvalidateRect(image area)

Folder expand (click + or Enter)
  └─> TVN_ITEMEXPANDING (action TVE_EXPAND, !populated)
        └─> read_dir, partition, sort, replace dummy with real children
```

## Error handling

- `read_dir` failures during populate: swallowed; node shown as empty, `populated = true` (no retry loop).
- Unreadable file selected (permission, deleted between TVN populate and selection): existing `load_current` returns `Result<()>`; on error, leave previous bitmap in place. Add a brief OutputDebugString log; no MessageBox (would be intrusive during arrow-key browsing).
- Tree create failure: log and leave `tree_hwnd = None`, `tree_visible = false`. `B` will retry on next press.

## Testing

No automated tests in this project (none exist today). Manual verification checklist for the implementer:

1. Launch with an image. Press `B`. Tree appears, expanded down to current image, that node selected and visible.
2. `Up`/`Down` traverse — image updates live when crossing image-file nodes.
3. `Left`/`Right` from inside the tree change the displayed image to prev/next in the current image's folder, even if tree selection is elsewhere.
4. `Enter`/`Space` on a folder expands/collapses; on a file does nothing visible.
5. `B` again hides tree; image area expands to full window. `B` once more shows tree with same expansion state.
6. `Esc` from tree closes the window.
7. Resize window: tree stays at 300 px wide, image area resizes correctly with no D2D errors.
8. Expand a folder containing many images and many subfolders: folders sort first, files after, both alphabetic, only `jpg`/`jpeg`/`png` files visible.
9. Expand a folder you don't have permission to read: silently empty, no crash.
10. Drives shown: only fixed (verify by checking that USB stick / DVD is not listed).

## Out of scope (v1)

- File-type icons, shell icons (`SHGetFileInfo`).
- Splitter / user-resizable panel.
- Filesystem change watching (`ReadDirectoryChangesW`).
- Removable, optical drives. UNC paths without drive letters (`\\server\share`) — only mapped letter drives are listed.
- "Has images" gray-out for empty folders (explicitly dropped during design).
- Search / filter within the tree.
- Right-click context menu.
- Persisting expansion state across application restarts.
- Additional image formats (still gated by existing `EXTS`).

## Dependencies

Add to `Cargo.toml` `[dependencies.windows]` features list:

- `Win32_UI_Controls`
- `Win32_Storage_FileSystem`

No new crates.
