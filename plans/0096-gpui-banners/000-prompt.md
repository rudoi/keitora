# 0096 — banners and overlays: implementation entry point

Read first, in this order:
1. `proposal.md` (this folder). Everything under "Technical design", "Tests" and "Screenshots" is
   **binding**: file names, type names, signatures, strings, numbers. The refine tables at the end are
   the change record. `loss-report.md` lists what was checked.
2. The stage files below. They say which sections of the proposal to build and in what order, and don't
   repeat it.
3. `/AGENTS.md`, `plans/gpui-poc-completion.md` (row #96), `plans/0090-gpui-toasts/000-prompt.md`
   (the toast layer this builds on), `gpui/FRICTION.md`, `gpui/app/src/present.rs` (the contract below).

## Branch

`llm/andrew/keitora/0096-gpui-banners`, from the local trunk `gpui-poc`. **Local only: never push and
never open a PR.** It is merged locally into `gpui-poc` at finalization.

## Sequencing checks (made at sequencing: `git log --oneline gpui-poc -30` and branch ancestry)

- **#91 (render budget): not landed.** Its branch `llm/andrew/keitora/0091-gpui-render-budget` is not an
  ancestor of `gpui-poc`. Stages use **our own `spinner.rs`** (a `with_animation` rotation under a
  `reduce_motion` guard); the pane is not touched. If #91 lands before 001 starts, rebase and build the
  spinner on its sprite approach instead.
- **#98 (full keymap): not landed** (no branch, no commits). Stages use **our own provisional help table**
  (`gpui/app/src/keymap.rs`, stage 009). If #98 lands first, the overlay consumes its table and 009 adds
  only the `perf.toggle` and `help.toggle` rows if #98 lacks them.
- **#92 (dialogs): not landed.** No change: our modal stays at `layers::MODAL`.
- **#105 (app shell): not landed.** `quit_for_update` goes in `shell_quit.rs`. **#94 (diff viewer)** and
  **#101** have not landed either; whichever of #94 or this lands second orders `body_overlays()` (the
  diff below the perf overlay).
- Re-check all of this at the start of the run and again before 005 and 009
  (`git log --oneline gpui-poc -30`); record any change in the stage's commit body, not in code.

## Stages

Every stage is **sequential**: it starts only after the previous stage's validation passes and is
committed.

| # | File | Builds | Depends on |
|---|---|---|---|
| 001 | `001-layers-scaffold.md` | `layers.rs`, `focus/app_overlays.rs` scaffold, `spinner.rs` | none |
| 002 | `002-model-updates-recovery.md` | model: `updates.rs`, `agent_updates.rs`, `recovery.rs` + ported tests | none |
| 003 | `003-model-perf-help.md` | model: `perf.rs`, `keymap.rs` + ported tests | none |
| 004 | `004-backend-seam.md` | `Backend` block, events, mock state, script driver, hooks, mock tests | 002, 003 |
| 005 | `005-update-banner.md` | `UpdatesStore`, `shell_quit.rs`, `BannerStack` update strip, shell wiring | 001, 004 |
| 006 | `006-agent-update-banner.md` | agent rows, outcome row, restart, skip, later, copy | 005 |
| 007 | `007-recovery-banner.md` | recovery strip, `recovering` fixture, resize-count test | 005 |
| 008 | `008-perf-overlay.md` | `PerfLease`, `PerfOverlay`, `TogglePerf` chord, rail footer and pressed state | 001, 004 |
| 009 | `009-help-overlay.md` | help table, `HelpOverlay`, `?` keys, rail `shortcuts` event | 001, 003, 008 |
| 010 | `010-demos-screenshots.md` | `--demo`, 26 screenshots, `parity.md`, FRICTION | 005-009 |
| 011 | `011-quality-pass-land-prep.md` | fmt, clippy, full tests, perf run, screenshot review | 010 |

## Test rigor

- Build each slice with `/tdd` (red, green, refactor), **one slice at a time**; commit when the stage is
  green.
- New Rust logic ships with `#[cfg(test)]` coverage **in the same commit** (`AGENTS.md`). Untested new
  logic is not done. Each test states the invariant it protects.
- React tests are ported where the proposal's "React tests to port" table says parity, keeping the TS name
  in snake case (prefixed by its `describe` when two blocks share a name).
- Mock tests are written over `&dyn Backend` plus mock hooks so the RealBackend task can lift them.
- Per-stage validation names only the crates the stage touches; the full workspace run is at the end.

## Build rules

- Cargo always `-j 4`, with `CARGO_BUILD_JOBS=4` in the environment (commits included, since hooks may
  build).
- Before **any** build or test compile:
  ```powershell
  tasklist /FI "IMAGENAME eq cl.exe"; tasklist /FI "IMAGENAME eq link.exe"
  tasklist /FI "IMAGENAME eq UnrealBuildTool.exe"
  (Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1MB   # GB free; need >= 10
  ```
  If `cl.exe`, `link.exe` or `UnrealBuildTool.exe` is running, or less than 10 GB is free, wait; do not
  build.
- Clippy per stage: `cargo clippy -j 4 -p <crates> --all-targets -- -D warnings`; stages that touch
  `gpui/app` also run it with `--features keitora-gpui/perf,keitora-gpui/screenshot`.

## Safety and contracts (binding)

- **Never touch the live herdr server**: don't start, stop or restart it, and never write under
  `%USERPROFILE%\.keitora` or `%USERPROFILE%\.herdr`. Everything here runs on `MockBackend`. Kill
  processes only by PID.
- The terminal pane is fed **only** by `ByteStream::pump`. Nothing in this task feeds a pane another way.
- The **eager-present contract** in `gpui/app/src/present.rs` stays intact: a shown pane's output frame is
  kicked as before, and banners and overlays add no redraw on that path (the render-count tests in 008
  enforce it).
- No `#NNNN`, `Stage N` labels or `plans/` paths in source or commit messages
  (`git grep -nE '#[0-9]{3,4}' -- <changed files>` and `git log -1 --format=%B | grep -E '#[0-9]'` are
  both empty before every commit). Plan documents under `plans/` are exempt.
- Placeholder names only in fixtures, tests, demos and commits (`proj`, `my-game`, `alpha`,
  `example.com`, `C:/Users/x/...`): no real project, company, repo, machine or user names, and no private
  tool names.
- Conventional Commits, scopes `gpui`, `model`, `backend`, `plan`. Every commit is made with
  `CARGO_BUILD_JOBS=4` in the environment and ends with a blank line and:
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`

## Finalization

After 011: merge this branch into `gpui-poc` locally. Report: what each stage built, the perf run result,
the departures recorded in `parity.md`, and the live smokes still owed (the real-app look of banners and
overlays, the `?` key on a non-US layout, typing with an overlay open on the real backend).
