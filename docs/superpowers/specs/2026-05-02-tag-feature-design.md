# Tag Feature — Design

Status: Approved
Date: 2026-05-02

## Goal

Allow user to tag photos with named, color-coded labels triggered by single-key shortcuts. Display tags as overlay pills on top of the image. Manage tag definitions through a Win32 settings dialog. Persist assignments next to the executable.

## User Flow

1. User opens image. If image has tags, dark flyout with colored pills appears at top-center.
2. User presses a tag's shortcut → tag added; pill appears in flyout.
3. User presses same shortcut again → tag removed; pill disappears.
4. User presses `S` → settings dialog opens. Add/edit/delete tags. Each tag has name, shortcut (single letter A–Z), color.
5. Closing settings with OK saves tag definitions to `tags.json`.

## Architecture

- New module `src/tags.rs` — data model, file I/O, validation. No Win32/UI calls.
- `src/main.rs` — UI integration: flyout rendering, settings dialog, key routing.
- `App` struct gains:
  - `tag_defs: Vec<TagDef>` — loaded from `tags.json`.
  - `assignments: HashMap<PathBuf, Vec<String>>` — loaded from `tags.txt`, key is canonicalized path.

## Data Model (`src/tags.rs`)

```rust
pub struct TagDef {
    pub name: String,
    pub shortcut: char,   // uppercase A–Z
    pub color: u32,       // 0x00RRGGBB
}

pub struct TagStore {
    pub defs: Vec<TagDef>,
    pub assignments: HashMap<PathBuf, Vec<String>>,
}

impl TagStore {
    pub fn load(exe_dir: &Path) -> Self;             // missing/corrupt files → empty
    pub fn save_defs(&self, exe_dir: &Path) -> io::Result<()>;
    pub fn save_assignments(&self, exe_dir: &Path) -> io::Result<()>;
    pub fn toggle(&mut self, image: &Path, tag_name: &str);
    pub fn tags_for(&self, image: &Path) -> Vec<&TagDef>;  // resolved against defs
    pub fn def_by_shortcut(&self, key: char) -> Option<&TagDef>;
}
```

Path key uses `std::fs::canonicalize` if the file exists, else raw path. Lookup uses same rule for stable matching.

## File Formats

### `tags.json` (definitions)

```json
{
  "tags": [
    { "name": "favorit",  "shortcut": "K", "color": "#e74c3c" },
    { "name": "loeschen", "shortcut": "L", "color": "#3498db" }
  ]
}
```

- Unknown fields ignored.
- Missing/parse error → empty list, app continues.
- Color stored as `#RRGGBB`.

### `tags.txt` (assignments)

```
C:\fotos\bild1.jpg|favorit,loeschen
C:\fotos\bild2.jpg|favorit
```

- One line per image with at least one tag.
- Image with zero tags → line removed.
- Tag names are comma-separated, no spaces.
- Pipe `|` separates path from tag list.
- Path written as canonical absolute path (Windows style with backslashes).
- Atomic write: write to `tags.txt.tmp`, then `rename`.
- Save triggered immediately after every assignment toggle.

## Settings Dialog

Triggered by `S` key when no other dialog is open and main window has focus.

Programmatic Win32 modal dialog (no `.rc` file). Owner: main window.

Layout:

- ListView (Report style) with columns: Name | Shortcut | Color swatch
  - Color column owner-drawn: small filled rectangle in tag color
- Buttons: `Add`, `Edit`, `Delete`, `OK`, `Cancel`
- Double-click on row = Edit
- Sub-dialog (Add/Edit) fields:
  - Name — Edit control, max 64 chars
  - Shortcut — Edit control, single uppercase letter, auto-uppercased
  - Color — button labeled with hex; opens `ChooseColor` common dialog

Validation in sub-dialog OK:

- Name non-empty, unique among existing tags (case-insensitive compare; original kept for current row in Edit mode)
- Shortcut single char A–Z, not in reserved set `{F, B, S}`, not duplicate of another tag's shortcut

Reserved set is hardcoded for now; matches keys handled in `wndproc`/`tree_subclass`.

Cancel discards changes. OK persists `tags.json` and reloads `tag_defs` in `App`.

## Flyout Rendering

Drawn at end of `App::render` (after image, before `EndDraw`), only when `tags_for(current_image)` is non-empty.

- Position: top-center of image area, 10 px margin from top, 10 px margin from left/right of image rect
- Background: `rgba(20, 20, 20, 0.85)`, rounded rect radius 8 px
- Padding: 8 px around pill row
- Pills laid out left-to-right; spacing 6 px; if total width exceeds image area, wrap to next row (max 3 rows; overflow truncated with `…`)
- Each pill:
  - Height ~24 px
  - Horizontal padding 8 px
  - Background: tag color
  - Text: tag name, white, Segoe UI 13 px
  - Rounded corners radius 4 px
- DirectWrite factory + `IDWriteTextFormat` cached on `App`. Solid color brushes created on demand from cache.
- Flyout never blocks input — purely visual.

## Key Routing

In `wndproc::WM_KEYDOWN`:

1. Existing keys handled first (`ESC`, `LEFT`, `RIGHT`, `F`, `B`).
2. New: `S` → open settings dialog.
3. Otherwise convert key to char A–Z; if `def_by_shortcut(c)` returns a tag and an image is loaded, toggle tag, save assignments, redraw.

In `tree_subclass::WM_KEYDOWN`:

- Currently routes `LEFT/RIGHT/ESC/B` to parent. Extend so `S` and any tag shortcut letter (A–Z minus reserved) also routes to parent.

## Rename / Delete Semantics

- Renaming a tag in settings updates `tags.json` only. Previously assigned tag names in `tags.txt` are not rewritten — they become orphans (not displayed, kept in file).
- Deleting a tag: same. Orphan entries remain in `tags.txt`.
- This is the user's accepted tradeoff: simple, no full-file rewrite cascade.

## Edge Cases

- `tags.json` missing/corrupt → empty defs; settings opens empty.
- `tags.txt` missing/corrupt → empty assignments.
- Image path no longer exists on disk → entry stays in `tags.txt`; not displayed because `App.files` won't include it.
- Same shortcut pressed but no tag defined → ignored.
- Settings dialog open while another key event arrives → main window has no focus, so unaffected.
- Path canonicalization fails (file removed) → fall back to raw path so save still works.

## Testing

Manual verification (no automated tests in repo):

- Open image without `tags.json` / `tags.txt` → no flyout, `S` opens empty dialog.
- Add tag with shortcut `K`, color red → save → press `K` → flyout shows red pill.
- Press `K` again → flyout hides.
- Add second tag, assign both → both pills shown.
- Restart app → tags persist.
- Try shortcut `F` in settings → rejected.
- Delete tag with assignments → flyout pill disappears for matching images; orphan stays in `tags.txt`.

## Out of Scope

- Tag groups/categories
- Bulk tag operations
- Search/filter by tag
- Tag rename propagation to `tags.txt`
- Tag export/import
- Multi-character shortcuts or modifiers
