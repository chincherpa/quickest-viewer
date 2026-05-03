# Coverflow Preview — Design Spec

**Date:** 2026-05-03
**Branch:** `tag-feature` (or new branch off master)
**Status:** Approved design, ready for implementation plan

## Goal

Show the previous and next image in the current folder as smaller, perspective-tilted side panels around the main image. Switching to a neighbor (via arrow keys or click) shifts the layout so the new current image is centered, with its own neighbors shown as side panels. Empty space if no neighbor exists (first/last image).

The feature must not slow down the app's primary promise: instant display of the requested main image. All neighbor work happens after the main image is painted.

## User-Facing Behavior

### Layout (when coverflow enabled)

- **Center (~60% of available width):** main image (the current one)
- **Left (~20%):** previous image, perspective-tilted, opacity ~0.65
- **Right (~20%):** next image, mirror-tilted, opacity ~0.65
- Tilt is a Direct2D 2D approximation — horizontal scale 0.85 + vertical skew (~6°) — not true 3D
- If no previous image exists (idx == 0), the left slot stays empty (black background)
- If no next image exists (idx == last), the right slot stays empty
- Single-image folder: both slots empty

### Layout (when coverflow disabled)

Identical to current app behavior: main image fills client area minus tree panel.

### Toggle

- New shortcut **`C`** toggles coverflow on/off
- Setting persists in `app_settings.json` as `coverflow_enabled: bool`
- Default: `true` (feature on by default)
- Reserved letters become `['Q', 'B', 'S', 'C']` — F remains free for tags

### Switching Images (no animation)

- `Left` / `Right` arrow keys: instant swap (no slide, no fade)
- After swap, neighbor previews load asynchronously and pop in once decoded

### Click on Side Preview

- **Single click on prev:** equivalent to `step(-1)`
- **Single click on next:** equivalent to `step(+1)`
- **Double click on prev or next:** equivalent to step + disable coverflow (`coverflow_enabled = false`, persisted)

### Tag Markers on Previews

- Side previews render colored **dots** (one per tag) in the top-right corner of each preview slot — no text, no pill shape
- Dots are screen-space (not skewed with the tilted bitmap) so they stay readable
- Dot rendering depends on the neighbor bitmap being loaded (so dots appear after first-paint, deferred along with the bitmap)

### Tree Panel (`B`)

- Tree is drawn as overlay above the previous-image slot
- If tree is wider than 20% of client, it additionally overlaps part of the main image (tolerated)
- Coverflow stays active when tree is open; layout 20/60/20 is computed on full client width

### Fit / Manual Zoom

- **Fit-scale** is computed against the central 60% rect — main image always fits between previews
- **Manual zoom** beyond fit is allowed: the main image is drawn after side previews (z-order), so a zoomed-in main image overlaps the side previews

## Architecture

### Approach: Async Post-Paint Preload

First-paint of a new main image happens with neighbor slots empty. Neighbors are decoded only after the main image is on screen.

**Flow:**

1. `step(dir)` or `load_current()` runs — sets `prev_bitmap = None`, `next_bitmap = None`, `neighbors_dirty = true`
2. `render()` paints main image (and empty side slots if coverflow on)
3. After successful `EndDraw`, if `neighbors_dirty`, post `WM_USER_LOAD_NEIGHBORS` to self
4. Handler decodes `files[idx-1]` and `files[idx+1]` (if in range) via WIC, creates D2D bitmaps, stores in state, sets `neighbors_dirty = false`, calls `InvalidateRect`
5. Next paint draws full coverflow

**Why not synchronous:** Loading 3 bitmaps before first paint blocks the user from seeing the requested image — violates the app's core speed promise.

**Why not worker thread:** Larger refactor, cross-thread D2D resource handling, no measurable benefit for 2 small bitmaps.

## Components

### State changes (`AppState`)

```rust
// new fields
coverflow_enabled: bool,            // mirrored from settings, default true
prev_bitmap: Option<ID2D1Bitmap>,
prev_img: (f32, f32),               // (width, height) of original prev image
next_bitmap: Option<ID2D1Bitmap>,
next_img: (f32, f32),
neighbors_dirty: bool,              // true if main changed and neighbors not yet loaded
```

### Settings (`app_settings.json`)

```json
{
  "coverflow_enabled": true
}
```

Missing key → default `true`.

### Render pipeline (`render`)

1. Compute layout rects (`main_rect`, `prev_rect`, `next_rect`) based on `coverflow_enabled` and tree state
2. Clear background
3. **If coverflow enabled and `prev_bitmap` is `Some`:** draw prev with skew transform + opacity 0.65, then draw its tag markers (scaled)
4. **If coverflow enabled and `next_bitmap` is `Some`:** draw next with mirrored skew + opacity 0.65, then tag markers
5. Draw main image into `main_rect` (clipped to `main_rect` for fit, unclipped for manual zoom so it can overlap previews)
6. Draw main-image tag markers + flyout
7. `EndDraw`. If `neighbors_dirty` and coverflow enabled, `PostMessage(WM_USER_LOAD_NEIGHBORS)`

### Neighbor loader

New message handler `WM_USER_LOAD_NEIGHBORS` (constant `WM_USER + 1`):

```
fn on_load_neighbors(&mut self, hwnd):
    if idx > 0:
        decode files[idx-1] via WIC, create D2D bitmap → prev_bitmap
    if idx < files.len() - 1:
        decode files[idx+1] → next_bitmap
    neighbors_dirty = false
    InvalidateRect(hwnd)
```

Decode failure: bitmap stays `None`, slot stays empty. No error dialog.

### Click handler

In `WM_LBUTTONDOWN` and `WM_LBUTTONDBLCLK`:

```
if coverflow_enabled:
    pt = (LOWORD(lp), HIWORD(lp))
    if pt in prev_rect: step(-1); on dbl-click also disable coverflow
    elif pt in next_rect: step(+1); on dbl-click also disable coverflow
```

### Keybind handler (`C`)

- Add `else if key == VK_C.0 { coverflow_enabled ^= true; persist_setting(); InvalidateRect(); }` to the main-window key arm
- Tree-panel key forwarder: also forward `C` to parent (same pattern as other letters except reserved)
- `RESERVED` in `settings_edit.rs` becomes `&['Q', 'B', 'S', 'C']`

### Tilt transform

D2D 1.0 has only affine transforms (`Matrix3x2F`), which can produce a parallelogram skew but not a true trapezoidal perspective. Two implementation options:

**Option A (default, try first):** Affine skew + horizontal scale via `target.SetTransform`.

```
let angle_rad = 6f32.to_radians();
let m = Matrix3x2::scale(0.85, 1.0) * Matrix3x2::skew(0.0, angle_rad);
target.SetTransform(&m);
target.DrawBitmap(prev_bitmap, dest, 0.65, ...);
target.SetTransform(&Matrix3x2::identity());
```

Next side uses `skew(0.0, -angle_rad)` and a mirrored translate so the tilted bitmap lands inside `next_rect`. Translate offsets get tuned during implementation against `prev_rect` / `next_rect`.

**Option B (fallback if Option A looks too flat):** D2D 1.1 `D2D1_3DPERSPECTIVETRANSFORM` effect on an off-screen render target, then composite. Heavier code path. Use only if Option A's parallelogram look is unacceptable.

Plan implementation with Option A. Decision on B happens after first visual prototype in implementation phase.

### Tag dots on previews

The main image renders full tag pills (text + colored chip) via `draw_flyout`. Side previews are too small for legible text. Instead they render one **colored dot** per tag (radius ~5 px, color = tag color), stacked vertically along the top-right corner of the preview slot. Dots are *not* skewed with the bitmap — they sit on top in screen-space so they stay readable. If more dots than fit in the slot height, the excess is silently truncated.

## Edge Cases

| Case | Behavior |
|------|----------|
| First image (idx=0) | prev slot empty, next renders normally |
| Last image | next slot empty |
| Single image folder | both slots empty |
| Decode error on neighbor | slot stays empty, no error UI |
| Resize during neighbor decode | layout recomputed on next paint, bitmaps reused |
| Manual zoom > fit | main image overlaps prev/next (intentional) |
| Tree open, narrow window | tree overlays prev and possibly part of main |
| Coverflow off | layout falls back to current app behavior, neighbors not loaded |
| Rapid stepping (key held) | first paint stays instant, neighbors pop in when key release lets decode finish |

## Error Handling

- WIC decode failures during neighbor load: silently leave slot empty
- D2D `CreateBitmapFromWicBitmap` failure: same — slot empty
- Settings parse failure (missing/invalid `coverflow_enabled`): default to `true`
- D2D target lost (existing path): clears all bitmaps including prev/next, next paint reloads main; neighbors get reloaded via the normal `neighbors_dirty` flow

## Testing

No unit-test framework in this repo. Manual test plan:

1. **First image** — open folder, navigate to first image. Prev slot empty, next shows image 2.
2. **Last image** — navigate to last image. Next slot empty.
3. **Single image folder** — both slots empty, main displays normally.
4. **Toggle persistence** — press `C`, close app, reopen — coverflow state restored.
5. **Tree overlay** — press `B` to open tree. Coverflow stays. Tree covers prev preview area.
6. **Tag markers on previews** — apply tag to neighbor file, navigate so it becomes prev or next, marker appears (after brief decode delay).
7. **Click navigation** — single click prev → step back; double click next → step forward + coverflow off; verify persistence.
8. **Rapid stepping** — hold right arrow. Main image updates instantly per step. Side previews lag behind / pop in when key released.
9. **Manual zoom overflow** — zoom main beyond fit. Main image overlaps prev/next slots.
10. **Corrupt neighbor file** — place non-image file with image extension next to a real image. Stepping past it leaves slot empty, no crash.
11. **F as tag shortcut** — confirm F is no longer reserved (separately validated by recent commit; coverflow change keeps F free).

## Open Questions

None at design stage. All decisions captured above.

## Future Extensions (not in scope)

- Slide/cross-fade animation on switch (deliberately deferred — A chosen for v1)
- Larger LRU cache of recent bitmaps
- Per-folder coverflow state
- Preview thumbnails generated from EXIF where available
