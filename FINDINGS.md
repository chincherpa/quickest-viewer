# Code Review Findings

## Status (follow-up review, 2026-12-22)

The findings below were re-checked against the code. Line numbers refer to the state before the fixes.

| # | Status |
|---|---|
| 1, 9 | Fixed: `WM_SIZE` resizes the render target instead of dropping it, `discard_target()` owns the full invalidation set |
| 2 | Fixed: `Thumb::{Pending, Failed, Ready}`, repaint only after a change |
| 3, 10 | Fixed in `WM_LBUTTONDBLCLK` |
| 4 | Fixed: `go_to()` is used by arrow keys, tree, gallery and filmstrip |
| 5 | **Open**: `G` still reads every file header on the UI thread |
| 6 | Error text and README corrected; `F` stays unbound and usable as a tag |
| 7 | Fixed: `G` is reserved (the key lists are still separate copies) |
| 8 | Fixed |

From "below the cut": the WIC pipeline now lives once in `src/wic.rs`; the rest is open.

New findings, fixed:

- `qv foo.jpg` (no directory part) found no other images: `parent()` is `""`, which `read_dir` rejects.
- A broken current image aborted `render()`: the previous picture stayed on screen and was mistaken for the new one.
- A comma in a tag name split it into two unknown tags on the next start (`tags.txt` is comma-separated).
- EXIF orientation was ignored, so portrait phone photos appeared (and printed) sideways.
- The window title kept the name of the first file while browsing.
- Dragging a fitted image jumped to the last used zoom level.

New findings, open:

- Renaming a tag orphans its assignments; they reference the tag by name.
- Startup canonicalizes every path in `tags.txt` and the folder's files up to the opened one before the first paint; slow on network drives.

**Scope:** merge `7a247ac` (coverflow previews, gallery view, settings dialog, tags) — diff `HEAD~1..HEAD` over `src/main.rs`, `src/settings.rs`, `src/settings_edit.rs`, `src/tags.rs`, `src/app_settings.rs`.
**Method:** 8 independent finder passes (3 correctness angles, reuse/simplification/efficiency, altitude, conventions) followed by a per-candidate verification pass. Every finding below was **CONFIRMED** by tracing the actual code paths; line numbers refer to the current state of `master`.

---

## 1. Gallery becomes permanently black after a window resize

**File:** `src/main.rs:797` (error path in `draw_gallery`), `src/main.rs:1481` (`WM_SIZE`)
**Severity: High — unrecoverable rendering failure**

`gallery_thumbs` are `ID2D1Bitmap`s bound to the render target that created them. `WM_SIZE` clears only `target` and `bitmap`; the thumbs survive. On the next paint, `ensure_target` builds a new target, `DrawBitmap` is called with bitmaps from the old target, and `EndDraw` fails with `D2DERR_WRONG_RESOURCE_DOMAIN`. The error path clears only `self.target` — never the thumbs — and `load_visible_thumbs` only fills slots that are currently empty, so the stale bitmaps poison **every** subsequent frame. Nothing evicts them except a folder change.

**Repro:** open gallery (`G`), let thumbnails load, resize the window → gallery stays black until the folder is changed or the app restarts.

**Fix:** clear `gallery_thumbs` (and `prev_bitmap`/`next_bitmap`, see finding 9) wherever the target is discarded — in `WM_SIZE` and in both `EndDraw` error paths — and request a repaint.

## 2. One corrupt image spins the gallery at 100 % CPU forever

**File:** `src/main.rs:801` (`draw_gallery` → `WM_USER_LOAD_THUMBS` repost)
**Severity: High — busy loop with continuous disk I/O**

A thumbnail slot is `None` both for "not yet loaded" and "decode failed". When `load_thumb` fails (corrupt/truncated file, file locked or deleted after scan), the slot stays `None`; `draw_gallery` sees the placeholder, sets `need_thumbs`, and posts `WM_USER_LOAD_THUMBS`; the handler re-attempts the decode, fails again, and **unconditionally** calls `InvalidateRect` → paint → post → decode, forever. One undecodable file in the visible region pegs a core and re-opens the file continuously for as long as the gallery is open.

**Fix:** make the slot tri-state (`NotLoaded` / `Failed` / `Loaded(bitmap)`), never re-queue `Failed` slots, and only invalidate when something actually loaded.

## 3. Double-clicking a gallery thumbnail can silently disable and persist coverflow

**File:** `src/main.rs:1678` (`WM_LBUTTONDBLCLK`)
**Severity: High — settings change from an unrelated gesture, persisted to disk**

The window class has `CS_DBLCLKS`, so a double-click arrives as `WM_LBUTTONDOWN` + `WM_LBUTTONDBLCLK`. In gallery mode the first click already opens the image and sets `gallery = false`. The `WM_LBUTTONDBLCLK` handler has no gallery awareness: it runs the viewer-mode hit test, and if the point lies in the coverflow `prev_rect`/`next_rect` (the outer 20 % on each side — 40 % of the window width), it sets `coverflow_enabled = false` **and saves `app_settings.json`**. A user double-clicking a thumbnail near the window edge just wanted to open the image and permanently loses coverflow. (If the double-click lands on a gutter between thumbnails, coverflow is disabled while the gallery is still on screen.)

**Fix:** guard `WM_LBUTTONDBLCLK` on the mode; a double-click whose first click exited the gallery should be swallowed (e.g. set a "just left gallery" flag, or handle open-on-double-click instead of on-single-click).

## 4. Changing folders via the tree leaves the old folder's images in the coverflow side panels

**File:** `src/main.rs:1220` (`load_path`)
**Severity: High — wrong images displayed persistently**

`load_path` (tree navigation) only calls `scan_dir` and clears `bitmap`. It never clears `prev_bitmap`/`next_bitmap` or sets `neighbors_dirty` — unlike `step()`, which resets all of them. `render()` draws the side previews whenever they are `Some`, and the reload is only posted while `neighbors_dirty` is true. So after picking folder B in the tree, the main image shows B but the side panels keep showing folder A's neighbors — indefinitely, until the user presses an arrow key — while `draw_tag_dots` overlays tag dots computed for B's files onto A's pictures.

**Fix:** introduce one `on_image_changed()` / `go_to(idx)` owning the full invalidation set (`bitmap`, `prev/next_bitmap`, `neighbors_dirty`, `fit`, `pan`) and call it from `step()`, `load_path`, and the gallery click path (which also forgets `prev/next` — it shows one mismatched frame after a gallery jump).

## 5. Pressing `G` freezes the UI while every file in the folder is header-decoded synchronously

**File:** `src/main.rs:632` (`gallery_aspect_scan`), called from the `G` keydown at `src/main.rs:1552`
**Severity: High — multi-second to multi-minute UI freeze**

`gallery_aspect_scan` runs on the UI thread and calls `image_aspect` (`CreateDecoderFromFilename` + `GetFrame(0)`) for **every** file in the folder, with no cap, chunking, or background path, before the first gallery frame can paint. The folder tree explicitly admits `DRIVE_REMOTE`, so a network share with thousands of images blocks the message loop (no paint, no input, "Not Responding") for the whole scan. `load_visible_thumbs` then continues decoding full thumbnails on the same thread.

**Fix:** seed aspects with a default (1.0) and refine incrementally (per posted message or on a worker thread posting results back), relaying out rows as real aspect ratios arrive.

## 6. The old `F` (fit) key was silently rebound to `Q`, and `F` now falls into the tag-toggle branch

**File:** `src/main.rs:1554` (A–Z tag branch), `src/settings_edit.rs:225` (stale error text)
**Severity: Medium — silent behavior change plus possible unintended file writes**

Before the merge, `VK_F` called `reset_fit()`. The fit action moved to `Q`, and `F` is neither handled specially nor in the dialog's `RESERVED` list. Pressing `F` (muscle memory from every previous version) now either does nothing, or — if the user defined a tag with shortcut `F`, which validation happily accepts — silently toggles that tag and rewrites the assignments file on disk. The validation error text still reads `"Shortcut reserviert (F/B/S)."`, naming a key that is no longer reserved and omitting `Q`/`C` which are: the rebind was left half-finished.

**Fix:** decide whether `F` should remain an alias for fit (or at least be reserved), and regenerate the error text from the actual reserved list.

## 7. A tag shortcut of `G` is accepted by the dialog but can never fire

**File:** `src/settings_edit.rs:19` (`RESERVED = ['Q','B','S','C']`)
**Severity: Medium — dead user configuration, no feedback**

`RESERVED` omits `G`, but the `WM_KEYDOWN` chain consumes `G` for the gallery toggle *before* the tag branch (which also explicitly excludes `G`), and the tree subclass forwards `G` to the same chain. A user can save a tag with shortcut `G`; pressing `G` always toggles the gallery, and the tag can never be applied via keyboard. This is the third copy of the reserved-key set — `settings_edit.rs:19` (`Q,B,S,C`), `tree_subclass` at `main.rs:1421` (excludes only `Q,B,C`), and the keydown chain (`Q,B,S,C,G`) — and they have already drifted apart.

**Fix:** one shared `pub const RESERVED_SHORTCUTS` consumed by the dialog validator, the key dispatcher, and the tree forwarder; build the error message from it.

## 8. Enabling coverflow with `C` shows empty side panels until the next navigation

**File:** `src/main.rs:1545` (`C` handler)
**Severity: Medium — feature appears broken when switched on**

While coverflow is disabled, `load_neighbors` clears `prev/next_bitmap` and sets `neighbors_dirty = false`. The `C` handler flips `coverflow_enabled` and saves, but never sets `neighbors_dirty`. After enabling, the layout reserves the 20 % side strips, `render()` has nothing to draw there, and the reload guard (`neighbors_dirty && bitmap.is_some()`) is false — so `WM_USER_LOAD_NEIGHBORS` is never posted. The panels stay blank until the user steps to another image.

**Fix:** set `neighbors_dirty = true` when toggling coverflow on.

## 9. `WM_SIZE` doesn't reset coverflow neighbor state: one dead frame, then blank panels

**File:** `src/main.rs:1481` (`WM_SIZE`), `src/main.rs:601` (`load_neighbors` clears `dirty` unconditionally)
**Severity: Medium — transient blank/failed frames after every resize with coverflow on**

Two related holes: (a) `WM_SIZE` leaves `prev/next_bitmap` bound to the destroyed target; the first paint after a resize fails at `EndDraw`, and the recovery path nulls `bitmap` so the repost guard is false and **no `InvalidateRect` is issued** — the window shows a stale/blank frame until some unrelated event repaints. (b) `load_neighbor` bails when `self.target` is `None`, but `load_neighbors` still sets `neighbors_dirty = false`; if a resize lands between the post and the handler, the side panels stay blank until the next navigation.

**Fix:** clear `prev/next_bitmap` and set `neighbors_dirty = true` in `WM_SIZE`; don't clear `dirty` when the load bailed; invalidate after an `EndDraw` failure.

## 10. `CS_DBLCLKS` broke quick click-then-drag panning

**File:** `src/main.rs:1844` (class style), `src/main.rs:1678` (`WM_LBUTTONDBLCLK`)
**Severity: Medium — regression of a previously working input gesture**

Pre-merge, every `WM_LBUTTONDOWN` unconditionally set `app.drag` and called `SetCapture`, so click–release–press-and-drag panned immediately. With `CS_DBLCLKS` added, the second press of a fast sequence arrives as `WM_LBUTTONDBLCLK`, whose handler sets no drag state and takes no capture in any branch — the drag motion is dead until the button is released and pressed again.

**Fix:** in the `WM_LBUTTONDBLCLK` handler, fall through to the same drag-start logic as `WM_LBUTTONDOWN` when the point is in the main image rect.

---

## Verified but below the top-10 cut

These were also confirmed during verification; listed briefly for follow-up:

- **Unclamped gallery scroll used for hit-testing** (`main.rs:750/821`): the clamp lives only in `draw_gallery`; wheel/key handlers add unbounded deltas and `gallery_hit`/`load_visible_thumbs` read the raw value, so a click processed before the next paint (easy while the UI thread is busy decoding) selects the wrong image. Clamp at mutation time.
- **`step()` decodes up to 3 full-resolution images per arrow keypress** (`main.rs:1376`): all three cached bitmaps are discarded although the old `next` is the new `current` and the old `current` is the new `prev`. Rotate the caches and decode only the newly exposed neighbor; decode neighbors through a WIC scaler (they render into a 20 %-width strip).
- **WIC decode pipeline copy-pasted four times** (`load_current` 497, `load_neighbor` 541, `image_aspect` 605, `load_thumb` 646): ~120 lines of near-identical unsafe FFI; a future fix (EXIF orientation, new format) applied to one path will desynchronize the others. Extract one `decode_bitmap(path, target_h: Option<u32>)`.
- **`atomic_write` duplicated byte-for-byte** (`tags.rs:169`, `app_settings.rs:43`) and **`to_wide` in three copies** (`main.rs:101`, `settings.rs:25`, `settings_edit.rs:26`). Share one `pub(crate)` helper each.
- **Dead guard in the tag-toggle branch** (`main.rs:1555`): the `key != Q/B/S/C/G` checks are unreachable — all five keys are consumed by earlier `else if` arms. Delete the inner `if`.
- **Modal dialog scaffold duplicated** between `settings.rs:48` and `settings_edit.rs:30` (class registration, `EnableWindow` protocol, `IsDialogMessageW` pump). Extract a `run_modal(...)` helper.
- **Per-frame churn in the paint path**: `tags_for` → `fs::canonicalize` up to 3× per frame (`tags.rs:151`), one `IDWriteTextLayout` per tag plus fresh brushes per element per frame (`main.rs:1026`), and `gallery_layout` recomputed per paint/hit/scroll (`main.rs:747`). Cache the canonical key per index, measured pill widths, one reusable brush, and the layout `Vec`.
- **Redundant dialog state**: the `SAVED` thread-local in `settings.rs:22` duplicates what `EDITED.take()` already expresses; `prev_bitmap`+`prev_img` (and `next_*`) split one value into two fields that can go stale independently (`main.rs:201`).

---

## Machine-readable summary

```json
[
  {"file": "src/main.rs", "line": 797, "summary": "Gallery thumbnails are device-dependent D2D bitmaps that survive render-target recreation: WM_SIZE and draw_gallery's EndDraw error path clear only the target, so after a resize every paint draws wrong-domain bitmaps and fails permanently.", "failure_scenario": "Open gallery, let thumbs load, resize the window -> EndDraw fails with D2DERR_WRONG_RESOURCE_DOMAIN every frame; gallery stays black until folder change or restart."},
  {"file": "src/main.rs", "line": 801, "summary": "Thumbnail slots have no failed state, and the WM_USER_LOAD_THUMBS handler invalidates unconditionally, so a permanently failing decode loops paint->post->decode->invalidate forever.", "failure_scenario": "One corrupt .jpg visible in the gallery pegs a core at 100% CPU with continuous disk reads for as long as the gallery is open."},
  {"file": "src/main.rs", "line": 1678, "summary": "WM_LBUTTONDBLCLK has no gallery awareness: the first click of a double-click on a thumbnail already exits gallery mode, and the DBLCLK then hit-tests the coverflow side rects and disables + persists coverflow_enabled.", "failure_scenario": "Double-click a gallery thumbnail in the outer 20% of the window -> image opens and coverflow is silently switched off and saved to app_settings.json."},
  {"file": "src/main.rs", "line": 1220, "summary": "load_path (tree navigation) never clears prev/next_bitmap or sets neighbors_dirty, so the coverflow side panels keep showing the previous folder's images indefinitely.", "failure_scenario": "With coverflow on, select folder B in the tree: main image shows B while side panels show folder A's neighbors (with B's tag dots overlaid) until an arrow key is pressed."},
  {"file": "src/main.rs", "line": 632, "summary": "gallery_aspect_scan synchronously opens a WIC decoder for every file in the folder on the UI thread when G is pressed, with no cap or async path.", "failure_scenario": "Press G in a folder with thousands of images or on a DRIVE_REMOTE network share -> message loop blocks for the whole scan; window freezes / Not Responding."},
  {"file": "src/main.rs", "line": 1554, "summary": "The old F (reset-fit) key was rebound to Q but F now falls into the A-Z tag-toggle branch, and settings_edit's error text still says 'reserviert (F/B/S)' - the rebind is half-finished.", "failure_scenario": "User presses F to fit the image as in every prior version: nothing happens, or an F-shortcut tag is silently toggled and the assignments file rewritten."},
  {"file": "src/settings_edit.rs", "line": 19, "summary": "RESERVED omits 'G' (and the reserved-key set exists in three drifting copies), so the dialog accepts a tag shortcut that the key dispatcher always consumes for the gallery toggle.", "failure_scenario": "Create a tag with shortcut G: validation passes, but pressing G always opens/closes the gallery; the tag shortcut is permanently dead with no feedback."},
  {"file": "src/main.rs", "line": 1545, "summary": "Toggling coverflow ON with C never sets neighbors_dirty, and load_neighbors had already cleared the side bitmaps while disabled, so no WM_USER_LOAD_NEIGHBORS is ever posted.", "failure_scenario": "Press C to enable coverflow: layout reserves the 20% side panels but they stay empty until the user navigates to another image."},
  {"file": "src/main.rs", "line": 1481, "summary": "WM_SIZE leaves prev/next_bitmap bound to the destroyed target and load_neighbors clears neighbors_dirty even when it bailed on target=None; the post-resize EndDraw failure path also issues no InvalidateRect.", "failure_scenario": "Resize with coverflow on: one blank/failed frame stands until an unrelated event repaints, and if the resize races the posted neighbor load, side panels stay blank until the next navigation."},
  {"file": "src/main.rs", "line": 1844, "summary": "Adding CS_DBLCLKS turns the second press of a fast click-release-click-drag into WM_LBUTTONDBLCLK, whose handler never sets app.drag or calls SetCapture, breaking the previously working rapid pan gesture.", "failure_scenario": "On a zoomed image, click, release, quickly press again and drag: pre-merge this panned; now the drag is dead until the button is released and pressed again."}
]
```
