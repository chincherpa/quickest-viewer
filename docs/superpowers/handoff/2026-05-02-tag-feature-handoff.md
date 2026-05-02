# Tag Feature — Session Handoff

**Date:** 2026-05-02
**Branch:** `tag-feature` (off `master`)
**Working dir:** `D:\Projects\QuickestViewer`

## Where we are

Implementing the photo-tagging feature via subagent-driven-development. Tasks 1 and 2 of 11 are done. Task 2 passed spec compliance review; **code quality review for T2 was not run** (interrupted). Resume there.

## Documents

- Spec: `docs/superpowers/specs/2026-05-02-tag-feature-design.md`
- Plan: `docs/superpowers/plans/2026-05-02-tag-feature.md` (11 tasks, full code in each)

## Git state

```
eda61ec feat: tag store module with JSON + text persistence   <- T2
9d3c662 deps: add serde + DirectWrite for tag feature         <- T1
0f7801d feat: dark mode styling for tree panel                <- pre-existing work, committed at session start
4c22411 plan: tag feature implementation
eeaae3d spec: tag feature design
```

Working tree clean. On branch `tag-feature`. Not pushed.

## Task status

| # | Task | Status |
|---|------|--------|
| 1 | deps + Win32 features | ✅ done, verified inline |
| 2 | `src/tags.rs` module | ✅ implementer DONE, ✅ spec review passed, ⏸ code-quality review pending |
| 3 | load tag store on App startup | pending |
| 4 | DirectWrite factory + text format | pending |
| 5 | render tag flyout | pending |
| 6 | shortcut keys toggle assignments | pending |
| 7 | settings dialog skeleton (`src/settings.rs` + stub `src/settings_edit.rs`) | pending |
| 8 | settings_edit sub-dialog real impl | pending |
| 9 | cross-tag uniqueness validation | pending |
| 10 | `S` key opens settings, persist | pending |
| 11 | final manual verification | pending |

## How to resume

1. **Re-read this file + the plan + the spec** before doing anything else.
2. Re-create the task list (TaskCreate) — tasks from previous session don't persist across sessions:
   - T1 completed, T2 spec-reviewed, T3–T11 pending.
3. Run the **code-quality review for T2** (was interrupted). Use:
   - Agent type: `superpowers:code-reviewer`
   - BASE_SHA `9d3c662`, HEAD_SHA `eda61ec`
   - Focus: `src/tags.rs` only (one new file). Skip test-coverage gripes — project has no test suite by design.
4. If T2 quality review passes, mark T2 done and dispatch T3 implementer.
5. Continue subagent-driven flow: implementer → spec-review → quality-review → next task.

## Implementation flow per task

Each plan task is self-contained — full code blocks, file paths, commit message included. Hand the implementer the task text from the plan plus this context:

- Working dir `D:\Projects\QuickestViewer`, branch `tag-feature`.
- Use **PowerShell tool** (not Bash) for shell commands. `cargo build` is the verification gate.
- Project has no automated test suite — verification is `cargo build` + manual smoke tests at the steps where the plan calls them out.
- Unused-code warnings are expected for early tasks; ignore them.

## Known plan adjustments already applied

The plan has small Win32 type-cast fixes baked in for `windows = 0.58`:
- `HMENU(id as isize as *mut _)` (not `id as *mut _`)
- `HBRUSH((COLOR_WINDOW.0 as usize + 1) as *mut _)` (not `as *mut _` direct)

If a future implementer hits other 0.58 cast issues (e.g. `HBRUSH`, `HCURSOR`, `LRESULT`), apply the same `as isize as *mut _` or `as usize as *mut _` pattern.

## Branch hygiene reminder

User chose: keep working on `tag-feature`, not master. Don't merge until T11 passes. Don't push without asking.

## Reserved keys (already in app)

`F`, `B`, `S` (S becomes settings hotkey in T10), `ESC`, `←`, `→`. Tag shortcuts are A–Z minus those.

## Files this feature creates / modifies

- New: `src/tags.rs` ✅
- New: `src/settings.rs` (T7)
- New: `src/settings_edit.rs` (T7 stub, T8 real)
- Modified: `src/main.rs` (multiple tasks: module decls, App fields, `App::new`, `App::render`, `App::open_settings`, `wndproc` keys, `tree_subclass` key forwarding)
- Modified: `Cargo.toml` ✅

## Side note

User interacts in German + caveman mode (terse, drop articles). Reply style guidance for the next session: short fragments, German when user writes German.
