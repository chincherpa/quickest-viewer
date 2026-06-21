# Gallery View — Design (2026-06-21)

## Summary

New view mode in QuickestViewer: a justified-rows photo gallery of all images
in the current folder, toggled by the `G` shortcut. Click a thumbnail to open
that image in the normal viewer and close the gallery. Vertical scrolling via
mouse wheel and keys. Thumbnails decode lazily and asynchronously, only for
visible rows, to keep open fast and memory low on large folders.

Branch: `tag-feature` (gallery layers on top of existing tag + coverflow work).
Renderer: Win32 + Direct2D, single `App` struct in `src/main.rs`.

## Decisions

- **Layout:** justified rows (Google-Photos style). Rows fill full client
  width; images keep aspect ratio; row height varies.
- **Scope:** current folder only (`App.files`, already populated).
- **Click:** open image in normal viewer + close gallery.
- **Loading:** lazy async, visible rows only, via `PostMessage` (mirrors the
  coverflow neighbor-loading pattern).
- **Scroll:** vertical — mouse wheel + `Up`/`Down`/`PgUp`/`PgDn`.
- **Tag dots on thumbs:** out of scope for v1 (YAGNI); `draw_tag_dots` stays
  reusable for later.

## State (new `App` fields)

```rust
gallery: bool,                              // mode active
gallery_scroll: f32,                        // vertical offset, px
gallery_aspect: Vec<f32>,                   // w/h per file, filled on open
gallery_thumbs: Vec<Option<ID2D1Bitmap>>,   // lazy pixel thumbs, parallel to files
```

`gallery_aspect` and `gallery_thumbs` are index-parallel to `App.files`.
Cleared on folder change (in `scan_dir`/`load_path`).

## Layout — justified rows

`compute_gallery_layout(client_w) -> Vec<Cell>` where
`Cell { idx: usize, rect: D2D_RECT_F }` in content coordinates (y from 0).

Algorithm:
1. Target row height `H` ≈ 220 px.
2. Walk files. Per image, scaled width = `aspect * H`. Accumulate into the
   current row until summed width ≥ `client_w`.
3. Justify the full row: `row_scale = (client_w - total_gap) / sum_w`; final
   image width = `aspect * H * row_scale`, row height = `H * row_scale`.
4. Last (partial) row: keep height `H`, left-aligned (no upscaling).
5. Total content height = bottom of last row.

`aspect` clamped to e.g. `0.3..=3.0` so a panorama can't blow out a row.
2 px gap between images.

## Aspect scan (on first `G`)

For each file, WIC `CreateDecoderFromFilename` + `GetFrame(0)` + `GetSize` —
metadata/header only, no pixel decode. Fast for dozens–hundreds of files.
Fills `gallery_aspect` once; cached. Decode failure → default aspect `1.0`.

## Thumbnail decode (lazy, async)

`load_thumb(idx, target_h) -> Option<ID2D1Bitmap>`: same path as
`load_neighbor`, but insert `IWICBitmapScaler` to scale down to ~`target_h`
before the format converter, so thumbnails are small in memory.

Async trigger (mirrors `WM_USER_LOAD_NEIGHBORS`, main.rs:1190):
- During `draw_gallery`, collect visible cells whose `gallery_thumbs[idx]` is
  `None`. If any, `PostMessageW(hwnd, WM_USER_LOAD_THUMBS, ...)`.
- Handler decodes the visible-missing batch, stores bitmaps, `InvalidateRect`.
- Cells without a thumb yet draw a dark placeholder rect.

New const `WM_USER_LOAD_THUMBS = WM_USER + 2`.

## Render

In `render()`, branch at the top: if `self.gallery`, call `draw_gallery(hwnd)`
and return early (skip the single-image path).

`draw_gallery`:
- Clear background (black).
- Compute layout (cache it, recompute when client width changes).
- For each visible cell (rect intersects `[scroll, scroll + client_h]`):
  `DrawBitmap` the thumb into `rect` shifted by `-scroll`. Rect is already
  aspect-correct → no letterboxing.
- Visible cells without a thumb → placeholder + async trigger.

## Input

`WM_KEYDOWN` — add an early branch `if app.gallery { ...; return }` so existing
tag-toggle / coverflow / nav keys don't fire in gallery mode:
- `G` or `Esc` → close gallery (app stays open; do **not** `DestroyWindow`).
- `Up`/`Down`/`PgUp`/`PgDn` → adjust `gallery_scroll`, clamped to
  `[0, max(0, content_h - client_h)]`.
- `G` when gallery off → open gallery (run aspect scan if `gallery_aspect`
  empty).

`WM_MOUSEWHEEL` — if gallery, scroll instead of zoom.

`WM_LBUTTONDOWN` — if gallery, hit-test cells (account for `gallery_scroll`).
On hit: `idx = clicked`, `gallery = false`, `bitmap = None`,
`neighbors_dirty = true`, `fit = true`, `InvalidateRect`. Next render loads
the current image normally.

`WM_SIZE` — layout is width-dependent → invalidate; layout recomputes on next
render.

## Edge cases

- Empty folder → gallery renders nothing.
- Decode failure → default aspect `1.0`, placeholder stays.
- Scroll always clamped.
- Folder change → clear `gallery_thumbs` and `gallery_aspect`.
- Thumbs kept when gallery closes (cheap, downscaled) for fast re-open.

## File map

- `src/main.rs`:
  - `App` struct: 4 new fields.
  - `App::new`: init new fields.
  - New: `compute_gallery_layout`, `gallery_aspect_scan`, `load_thumb`,
    `draw_gallery`, scroll-clamp helper.
  - `render`: early gallery branch.
  - `scan_dir`/`load_path`: clear gallery caches.
  - `wndproc`: `WM_KEYDOWN` gallery branch + `VK_G`; `WM_MOUSEWHEEL`,
    `WM_LBUTTONDOWN`, `WM_USER_LOAD_THUMBS` handling.
  - New const `WM_USER_LOAD_THUMBS`.
