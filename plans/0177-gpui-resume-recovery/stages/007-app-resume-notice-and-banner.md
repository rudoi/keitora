# 007 - App: the resume notice line and the recovery banner over the real backend

## Goal

Show how a launch came back as a dim line at the top of the pane (React's wording), and prove that the existing recovery banner works live over the real backend with the sandbox fake host.

## Design docs

`05-app-and-pane-ui.md` sections 1 and 2 (and the model, store, overlay and banner tests for them); `proposal.md` section 8.

## Prerequisites

Stage 3 (`Event::ResumeNotice`, the `route_event` arm), stage 4 (the real backend emits notices; `FakeHost` re-exported under `test-support`), stage 6 (`SessionTuning`, `with_parts`, recovery events). The banner test needs stages 4 and 6.

## Implementation

Paths: `app/` = `gpui/app/src/`, `model/` = `gpui/model/src/`.

1. **Model function, failing test first.** `model/resume_notice.rs` (new; `pub mod resume_notice;` in `model/lib.rs`): test every `(outcome, fell_back)`: `Resumed` -> `"\u{2014} resumed previous conversation \u{2014}"`, `Continued` -> `"... continued most recent conversation ..."`, `Fresh` without fallback -> `None`,
   any `fell_back` -> `"\u{2014} could not resume that session; {words} \u{2014}"` with `Fresh` words `"started a new conversation"`. Verify the exact strings against `src/lib/resumeNotice.ts:70-94` and copy them byte for byte. Then `pub fn resume_notice_line(outcome, fell_back) -> Option<String>`.
2. **Overlay store** (`app/pane_overlay_store.rs`, tests in `app/pane_overlay_store_tests.rs`). Failing tests first: a notice event sets the line; a plain-`Fresh` event clears it; a later notice for the same key replaces it; a Codex transfer entry is reduced by `TransferEvent::ResumeNotice { key, fell_back }` when `fell_back` (and is untouched otherwise);
   the store notifies only when the visible text changed; the timer removes the entry after `RESUME_NOTICE_FOR` and notifies (use the store's existing backstop-timer pattern and its test clock); the entry is dropped when the key's session ends. Implement `notices: HashMap<String, String>` keyed by `transfer_key(project, worktree)`, the `Event::ResumeNotice` arm in `fn event`,
   and `PaneOverlayStore::resume_notice(&self, key: &str) -> Option<&str>`.
3. **Rendering** (`app/focus/overlay.rs`, `app/focus/pane.rs`). Add `pub const RESUME_NOTICE_FOR: Duration = Duration::from_secs(10)` beside `REATTACHED_PILL`. `TerminalPane` gets `notice: Option<SharedString>` set by the shell from the store and renders a non-interactive single-line element at the top edge of the shown pane (the pane theme's dim foreground, the pane font at 0.9 of its size),
   next to the "reattached" pill (`pane.rs:1959`). Component test (`app/focus/tests/`): a notice shows on the shown pane, is not shown on a hidden pane, disappears after `RESUME_NOTICE_FOR`, and does not capture pointer events (a click through it reaches the pane).
4. **Shell wiring** (`app/focus/mod.rs`): push the store's notice to the matching pane where it already pushes overlay state; clear it when the session ends.
5. **Banner over the real backend** (`app/banners_tests.rs`). Failing test first: build `RealBackend::with_parts(.., SessionTuning { zero backoff, switchable headroom })` over the sandbox `FakeHost` (the `test-support` re-exports, `gpui/app/Cargo.toml:95`), launch a session, crash the host: the strip turns on, its Resume button calls `recovery_resume_now`
   (starve the headroom first so the machine waits), and `Healthy` hides it. The existing mock banner cases keep passing.

## Validation

Run the environment preamble from `000-prompt.md`, then:

```bash
cargo test -j 4 -p keitora-ui-model
cargo test -j 4 -p keitora-gpui
cargo test -j 4 -p keitora-ui-backend-real
cargo clippy -j 4 --workspace --all-targets -- -D warnings
pwsh scripts/cross-check.ps1 -Target linux -Clippy
```

## Commit message

```
feat(gpui): show how a launch resumed and test the recovery banner live

Render a dim line at the top of the pane after a launch ("resumed previous
conversation", "continued most recent conversation", or a could-not-resume
line), with React's wording, for ten seconds or until replaced. Feed the
same event to Codex transfer progress. Add an app test that drives the
recovery banner over the real backend with the sandbox fake host.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

## Risks / notes

- React prints the line into the terminal; GPUI cannot write into the byte stream, hence an overlay line. Keep it non-interactive.
- Copy the punctuation (U+2014 dashes) exactly; write them as `\u{2014}` in Rust.
- GPUI tests run under `TestAppContext`; use the existing harness patterns and never use real timers longer than the test clock allows.
- The banner test depends on `SessionTuning` being re-exported under `test-support` (stage 6); if the export is missing, fix it in this stage.
