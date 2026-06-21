# Tag Feature — Session Handoff (rev 2)

**Date:** 2026-05-02 (second session same day)
**Branch:** `tag-feature` (off `master`)
**Working dir:** `D:\Projects\QuickestViewer`

## Where we are

Implementing tag feature via subagent-driven-development. Tasks 1–5 complete and reviewed (spec + quality). T6 code is staged in the working tree but **uncommitted, unbuilt, unreviewed** — session interrupted mid-dispatch.

## Documents

- Spec: `docs/superpowers/specs/2026-05-02-tag-feature-design.md`
- Plan: `docs/superpowers/plans/2026-05-02-tag-feature.md` (11 tasks, full code in each)
- Previous handoff: `docs/superpowers/handoff/2026-05-02-tag-feature-handoff.md` (this file, was rev 1)

## Git state

```
1276b41 feat: render tag flyout pills over image                 <- T5 (cast removed, spec-literal)
0c3bfb9 feat: DirectWrite factory and text format for flyout     <- T4
97bc250 feat: load tag store on app startup                      <- T3
29cb96a fix(tags): rely on fs::rename atomic replace on Windows  <- T2 quality fix
8e5169a docs: tag feature session handoff (T2 done, T2 quality review pending)
eda61ec feat: tag store module with JSON + text persistence      <- T2
9d3c662 deps: add serde + DirectWrite for tag feature            <- T1
```

**Working tree NOT clean.** Uncommitted changes in `src/main.rs`:
- `tree_subclass` WM_KEYDOWN: A-Z fallthrough forwards to parent (excludes F, B)
- `wndproc` WM_KEYDOWN: A-Z fallthrough toggles tag via `tag_store` (excludes F, B, S)

These match the T6 plan spec exactly. They were dropped by the dispatched implementer agent before the dispatch was rejected. Verify with `git diff src/main.rs` before doing anything.

Branch not pushed.

## Task status

| # | Task | Status |
|---|------|--------|
| 1 | deps + Win32 features | ✅ done |
| 2 | `src/tags.rs` module | ✅ done + spec ✅ + quality ✅ (1 fix applied: 29cb96a) |
| 3 | load tag store on App startup | ✅ done + spec ✅ + quality ✅ |
| 4 | DirectWrite factory + text format | ✅ done + spec ✅ + quality ✅ |
| 5 | render tag flyout | ✅ done + spec ✅ + quality ✅ (cast deviation removed; `Foundation_Numerics` Cargo feature added) |
| 6 | shortcut keys toggle assignments | ⏸ code in working tree, NOT committed, NOT built, NOT reviewed |
| 7 | settings dialog skeleton (`src/settings.rs` + stub `src/settings_edit.rs`) | pending |
| 8 | settings_edit sub-dialog real impl | pending |
| 9 | cross-tag uniqueness validation | pending |
| 10 | `S` key opens settings, persist | pending |
| 11 | final manual verification | pending |

## How to resume — exact next steps

1. **Re-read this file + plan + spec.**
2. Re-create the task list (TaskCreate). Tasks from previous sessions don't persist.
3. **Resolve T6:**
   - `git diff src/main.rs` — confirm the changes match plan T6 Step 1 + Step 2 (tree_subclass A-Z forward + wndproc A-Z toggle).
   - `cargo build` — must succeed. Pre-existing dead-code warnings expected.
   - If build fails, fix or revert (`git checkout src/main.rs`) and re-dispatch T6 implementer.
   - If build succeeds, commit: `git commit -am "feat: toggle tag assignments via shortcut keys"` (BASE for review will be `1276b41`).
   - Dispatch spec reviewer for T6 (BASE 1276b41, HEAD = new commit).
   - Dispatch code-quality reviewer for T6.
   - Apply fixes if any.
4. Continue subagent-driven flow for T7–T11: implementer → spec-review → quality-review → next.

## T5 deviation history (resolved)

Implementer originally added `let rt: ID2D1RenderTarget = target.cast()?;` and routed render calls through `rt`. Spec reviewer flagged it as ❌ deviation. Verified that the spec-literal version (direct `target.CreateSolidColorBrush(...)` etc.) compiles fine once `Foundation_Numerics` is in the windows crate features. Cast removed and committed; `Foundation_Numerics` retained in Cargo.toml — that addition IS necessary.

## Implementation flow per task

Each plan task is self-contained — full code blocks, file paths, commit message. Hand the implementer the task text from the plan plus this context:

- Working dir `D:\Projects\QuickestViewer`, branch `tag-feature`.
- Use **PowerShell tool** for shell commands. `cargo build` is the verification gate.
- Project has no automated test suite — verification is `cargo build` + manual smoke tests at the steps where the plan calls them out.
- **Tell implementer to SKIP the manual smoke-test steps** in T5/T6/T10 — those are for the user, not the implementer.
- Unused-code warnings are expected for early tasks; ignore them.
- Implementer model: `sonnet` (fast, cheap, sufficient for mechanical plan transcription).

## Plan adjustments already applied / discovered

- `windows = 0.58` cast workarounds for HMENU/HBRUSH (already in plan):
  - `HMENU(id as isize as *mut _)` not `id as *mut _`
  - `HBRUSH((COLOR_WINDOW.0 as usize + 1) as *mut _)` not `as *mut _` direct
- **NEW (T5):** `Cargo.toml` windows features must include `"Foundation_Numerics"` for D2D `CreateSolidColorBrush` to compile. Already added.
- **NEW (T2 quality):** `atomic_write` in tags.rs no longer pre-removes target — `fs::rename` on Windows already atomic-replaces (uses `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING` since Rust 1.46). The previous remove+rename pattern actively created a crash window.

## Branch hygiene reminder

User chose: keep working on `tag-feature`, not master. Don't merge until T11 passes. Don't push without asking.

## Reserved keys (already in app)

`F`, `B`, `S` (S becomes settings hotkey in T10), `ESC`, `←`, `→`. Tag shortcuts are A–Z minus those.

## Files this feature creates / modifies

- `src/tags.rs` ✅ created (T2)
- `src/main.rs` ✅ modified through T5; T6 staged uncommitted
- `src/settings.rs` (T7, pending)
- `src/settings_edit.rs` (T7 stub, T8 real)
- `Cargo.toml` ✅ updated (T1 deps; T5 added Foundation_Numerics)

## Subagent-driven flow notes

- Spec reviewer is paranoid by design — it found T5's `target.cast()` deviation that the implementer thought was harmless. Trust its findings; verify by minimal experiment if unsure (controller tested with sed + cargo build, took 30s).
- Code-quality reviewer (`superpowers:code-reviewer` agent) gives Strengths/Critical/Important/Minor + Assessment. Important issues should be fixed before moving on; Minor can be deferred.
- When code-quality issue is trivial 1-line fix the controller can do directly (no need to re-dispatch implementer). T2 atomic_write fix was done that way.

## Side note

User interacts in German + caveman mode (terse, drop articles). Reply style: short fragments, German when user writes German.
