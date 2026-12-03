# 0097 — pane overlays: implementation entry point

Read first, in this order:
1. `proposal.md` (this folder). "Technical design", "The zero-work proof", "Other tests" and
   "Screenshots" are **binding**: file names, type names, signatures, strings, numbers. The refine table
   at the end is the change record; `loss-report.md` lists what was checked.
2. The stage files below. They say which proposal sections to build, in what order, and don't repeat
   them.
3. `/AGENTS.md`, `plans/gpui-poc-completion.md` (row #97), `plans/0096-gpui-banners/000-prompt.md` (the
   banner layer this builds on), `gpui/dialogs.md`, `gpui/app/src/present.rs` (the contract below).

## Branch

`llm/andrew/keitora/0097-gpui-pane-overlays`, on the local trunk `gpui-poc` (rebased onto `6a3a01bd`).
**Local only: never push, never open a PR.** Don't create or switch branches.

## Stages

Every stage is **sequential**: it starts only after the previous stage's validation passes and it is
committed. One focused commit per stage.

| # | File | Builds | Depends on |
|---|---|---|---|
| 001 | `001-run-root-fix.md` | the perf report's `run_root` and scrubbers (§14) | none |
| 002 | `002-model-drive-banner.md` | model `PaneDrive`, `drive_banner_view` + ported tests (§1) | none |
| 003 | `003-model-transfer.md` | model `transfer.rs`: wire types, reducer, helpers, overlay view (§2) | none |
| 004 | `004-model-hint-compose.md` | model hint copy, `pending_restart_action`, `pane_overlays.rs` compose, `PaneStatus` + terminal `From` (§3, §4) | 002, 003 |
| 005 | `005-backend-seam.md` | events, trait block, mock scripted transfer + hooks, real stubs, rail call-site adapt (§5) | 003 |
| 006 | `006-overlay-store.md` | `PaneOverlayStore`, rail routing (§6, §7 routing) | 004, 005 |
| 007 | `007-shell-drive-banner.md` | pane `Status`, `StageLane.resolved`, `RailEvent::Drive`, shell sync, view + drive banner, layers doc, zero-work tests (§7–§11) | 006 |
| 008 | `008-update-hint.md` | the hint in the view, shell wiring, tests (§9, §12) | 007 |
| 009 | `009-transfer-overlay.md` | the transfer overlay, focus rule, ticker, tests (§8, §9, §12) | 008 |
| 010 | `010-demos-screenshots.md` | `--demo overlay:*`, 20 screenshots looked at, `parity.md` (§13) | 009 |

## Test rigor

- Build each logic slice with `/tdd`: **red first** (the test fails for the right reason), then green,
  then refactor. Commit when the stage is green.
- New Rust logic ships with `#[cfg(test)]` coverage in the same commit (`AGENTS.md`). Each test states
  the invariant it protects in a one-line comment.
- React tests are ported where the proposal says so, keeping the TS name in snake case.
- Mock tests run over `&dyn Backend` plus mock hooks.
- Per-stage validation names only the crates the stage touches; `cargo check` on every commit (the
  pre-commit hook also runs `cargo clippy --workspace --all-targets -- -D warnings`). The full
  workspace run is the Testing stage.

## Build rules

- Cargo always `-j 4`, with `CARGO_BUILD_JOBS=4` in the environment (commits included: the hook builds).
- Before **any** build, test or commit that builds:
  ```powershell
  Get-Process cl,link,UnrealBuildTool -ErrorAction SilentlyContinue   # must be empty
  (Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1MB     # GB free; need >= 10
  (Get-PSDrive D).Free / 1GB                                            # < 150: delete ONLY this worktree's target/debug/incremental
  ```
  If anything is running or RAM is short, wait; don't build. Honour any orchestrator quiet window.
- Clippy per stage: `cargo clippy -j 4 -p <crates> --all-targets -- -D warnings`; stages touching
  `gpui/app` also run it with `--features keitora-gpui/perf,keitora-gpui/screenshot`.

## Safety and contracts (binding)

- **No herdr.** Everything runs on `MockBackend`; never `--backend real`, never an isolated server here
  (perf, if run, follows the proposal's Perf section). Kill processes only by PID you started.
- App runs (screenshots) use temp `KEITORA_CONFIG_HOME` and `KEITORA_GPUI_DATA_DIR`; never write
  `%USERPROFILE%\.keitora`, `%USERPROFILE%\.herdr` or `%APPDATA%\keitora` (record `keitora.toml`'s
  mtime before and after).
- The pane is fed **only** by `ByteStream::pump`. The pane's only change is the `Status` emit inside
  `set_status`'s `if was != status` branch.
- The **eager-present contract** (`present.rs`) stays intact: hidden overlays add nothing per batch or
  per frame (§11 enforces it).
- Real backend changes are pure `not_yet` stubs; never a keitora-tasks call.
- No `#NNNN`, "Stage N" or `plans/` paths in source or commit messages
  (`git grep -nE '#[0-9]{3,4}' -- <changed files>` and `git log -1 --format=%B | grep -E '#[0-9]'`
  both empty). Placeholder names only (`proj`, `my-game`, `alpha`, `example.com`).
- Conventional Commits (scopes `gpui`, `gpui-model`, `gpui-backend`, `gpui-perf`, `plan`), ending with a
  blank line and `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Never `--no-verify`, never
  a bare `git stash`.
- Keep `WORKFLOW_STATE.json` (repo root, gitignored) current at every commit.
