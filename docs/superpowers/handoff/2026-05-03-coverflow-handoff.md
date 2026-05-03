# Coverflow Preview — Session Handoff (2026-05-03)

## TL;DR

Implementing coverflow preview feature on branch `tag-feature`. T1 done + reviewed + clippy-fixed. T2 implemented but **not yet reviewed**. T3–T9 pending. Resume by spec-reviewing T2.

## Current State

- **Branch:** `tag-feature`
- **Last commit:** `cbdf0ef feat(app): load AppSettings on startup`
- **Working tree:** clean
- **Mode:** subagent-driven-development (one implementer + spec review + quality review per task)

## Spec & Plan

- Spec: `docs/superpowers/specs/2026-05-03-coverflow-preview-design.md`
- Plan: `docs/superpowers/plans/2026-05-03-coverflow-preview.md` (9 tasks)

## Task Progress

| # | Task | Status | Commit(s) |
|---|------|--------|-----------|
| T1 | AppSettings module | ✅ Done — implemented, spec ✓, quality ✓ (clippy fix applied) | `dac810c`, `85c8b32`, spec align `2b2c142` |
| T2 | Wire AppSettings into App | 🟡 Implemented, **awaiting spec + quality review** | `cbdf0ef` |
| T3 | Reserve C, toggle handler | ⬜ Pending | — |
| T4 | Layout struct + compute_layout | ⬜ Pending | — |
| T5 | Async neighbor loading | ⬜ Pending | — |
| T6 | Render side previews with skew | ⬜ Pending | — |
| T7 | Tag dots on previews | ⬜ Pending | — |
| T8 | Click + double-click | ⬜ Pending | — |
| T9 | Smoke + finalize | ⬜ Pending | — |

## How to Resume

### Step 1 — review T2

Dispatch a spec reviewer for commit `cbdf0ef` against Task 2 of the plan:

> Verify in `src/main.rs`: (a) `App` struct has new `settings: app_settings::AppSettings` field between `tag_store` and `dwrite`; (b) `App::new` calls `app_settings::AppSettings::load(&tags::exe_dir())` after the `tag_store` load and adds `settings,` to the struct literal; (c) no other code touched.

Then dispatch a code-reviewer subagent (BASE_SHA: `2b2c142`, HEAD_SHA: `cbdf0ef`) for quality. Expect: clean, pre-existing dead-code warning on `settings` field is fine (used in T3).

### Step 2 — proceed task by task

For each remaining task T3–T9:
1. Mark TodoWrite/TaskUpdate task `in_progress`.
2. Dispatch implementer subagent with full task text from the plan + scene-setting context (working dir `D:\Projects\QuickestViewer`, branch `tag-feature`, prior tasks landed).
3. Dispatch spec reviewer.
4. Dispatch code-reviewer.
5. Mark task `completed`.

Use the prompt templates from `~/.claude/plugins/cache/claude-plugins-official/superpowers/5.0.7/skills/subagent-driven-development/`.

### Step 3 — final review

After T9, dispatch a final code-reviewer for the entire diff `4363f7a..HEAD`, then invoke the `superpowers:finishing-a-development-branch` skill to wrap up.

## Important Decisions Made During Brainstorm

- Layout: 20% / 60% / 20% (prev / main / next)
- Tilt: D2D 2D affine skew + horizontal scale (option A in spec). Option B (perspective effect) only if A looks too flat — do NOT silently swap.
- Animation: instant (no slide / fade)
- Persistence: `app_settings.json` (separate from `tags.json`)
- Toggle shortcut: `C` (now reserved alongside Q/B/S)
- Click on prev/next: single-click steps, double-click steps + disables coverflow
- Tag display on previews: colored **dots** in top-right corner — NOT scaled pills (spec was originally wrong, plan + spec now agree on dots)
- Loading order rule: main image first, neighbors load via `PostMessage(WM_USER + 1)` after `EndDraw`. **Never block first-paint on neighbors.**

## Open Concerns / Backlog

- Pre-existing clippy `io_other_error` warning in `tags.rs:125` — not part of this feature; defer to T9 cleanup or after.
- Other pre-existing clippy noise (`missing_const_for_thread_local`, `unnecessary_cast`, `collapsible_if`) — not this feature's job.
- Visual companion brainstorm files saved to `.superpowers/brainstorm/` (gitignored); server stopped.

## Server / Misc

- Visual companion server (background task `b1akot83y`) terminated cleanly.
- `.gitignore` contains `.superpowers/` (added during brainstorm).

## Recent Earlier Work (Context for Next Session)

- F freed for tags, Q is the new reset_fit shortcut (commit `3104007 good`).
- Tag feature is in progress on this branch (per pre-existing memory `project_tag_feature.md`); coverflow is layered on top.

## File Map (Coverflow Feature)

| File | Status | Owner-task |
|------|--------|------------|
| `src/app_settings.rs` | Created in T1 | T1 |
| `src/main.rs` | Modified incrementally | T2–T8 |
| `src/settings_edit.rs` | Will modify in T3 | T3 |
| `Cargo.toml` | No change | — |
