# 0177 / 05 — App: the resume notice, the recovery banner live, the per-pane recovery UI

Source: `proposal.md` revision 5, sections 8 and 9 (the Backend methods and their contract cases are in
`02-backend-surface-and-contract.md`; the `live_agents` toggle is shared with
`06-live-and-managed.md`, section 1).
Paths are repo-relative. `app/` means `gpui/app/src/`, `model/` means `gpui/model/src/`,
`term/` means `gpui/terminal/src/`.

## Goal

1. Show how a launch came back: a dim pane line "resumed previous conversation", "continued most recent
   conversation" or "could not resume that session; ... " with React's wording.
2. Make the existing recovery banner live over the real backend (it is already built against the mock).
3. Give each pane React's recovering and suspended overlays: copy, spinner, the Resume and Start fresh
   buttons, click-to-resume, and resume-on-focus, over `recovery_focus` / `recovery_start_fresh`.
4. A Settings toggle for `live_agents` (the behaviour is in 06).

## Context it depends on

- `02-backend-surface-and-contract.md`: `Event::ResumeNotice { project, worktree, outcome, fell_back }`,
  `keitora_ui_model::ResumeOutcome`, `Backend::recovery_focus`, `Backend::recovery_start_fresh -> bool`.
- `03-gpui-resume.md`, `04-gpui-recovery.md`: the real backend emits the notice and drives the snapshot; this doc
  only consumes them.
- `06-live-and-managed.md`: what `live_agents` does; the managed server's panes reuse the Recovering overlay
  built here.
- Verified current state:
  - `route_event` (`app/store.rs:265-303`) matches `Event` exhaustively and ends with the arm that lists
    `AgentUpdatesStatus | AgentUpdateRun | AgentUpdateStop | AgentUpdateRestart | PerfSnapshot | TransferProgress |
    AgentUpdatePrompt` (`:296-301`).
  - The pane overlay store's event handler is `app/pane_overlay_store.rs:122` (`fn event`), a `match ev` with arms for
    `TransferProgress`, `AgentUpdatePrompt`, `AgentUpdateRestart`, `AgentUpdatesStatus` and `_ => {}`.
  - The banner stack subscribes to events and seeds `daemon_recovery()` (`app/banners.rs:108-145`), handles
    `Event::DaemonRecovery` (`:247-251`) and its Resume button calls `recovery_resume_now()` (`:417-427`).
  - The pure pane reducer already exists in the terminal crate: `Status::Recovering` / `Status::Suspended`,
    `PaneRecovery { Idle, Recovering, Suspended }` and `next_pane_status(status, daemon, rec)`
    (`term/pane_status.rs:7-30`, `:54-60`, `:112-137`). What is missing is the feed: `TerminalPane::react`
    (`app/focus/pane.rs:802-808`) always passes `PaneRecovery::Idle` ("recovery isn't ported"). The overlay text exists
    without buttons: `app/focus/overlay.rs:105-110` (`Status::Recovering` -> spinner + "herdr is recovering...",
    `Status::Suspended` -> "Suspended after herdr crash - click to resume", `&[]` buttons).
  - The shell (`FocusView`) pushes the daemon state to each pane (`app/focus/mod.rs:1286-1288` `set_daemon`) and handles
    pane requests in `app/focus/mod.rs:1465-1502` (`PaneRequest::{Status, Launch, Restart, Retry}`, pane request enum
    `app/focus/pane.rs:172-183`). It does not yet read the recovery snapshot; the rail's `Store` holds it
    (`app/store.rs:335`, `:1373-1376` `recovery()`, filled by `Update::Recovery` `:1450`).
  - The kill confirm lives in the rail: `Rail::kill_session` (`app/rail.rs:1350-1372`) confirms only when
    `kill_needs_confirm` (`:1390-1404`) says the session may be running; copy `kill_confirm(SessionKill::Fresh)`
    (`:1898-1901`).
  - React sources: `src/lib/resumeNotice.ts:88-94` (`resumeNoticeLine`), `:70-79` (`outcomeWords`),
    `src/lib/recovery.ts:25-58` (`paneRecoveryState`, `recoveryPaneMessage`),
    `src/components/TerminalPane.tsx:946-949` (resume-on-focus), `:951-961` (`startFreshFromRecovery`),
    `:2125-2136` (click on the overlay), `:2146-2191` (the recovering and suspended overlays).

## Files

Create: none.

Edit:
- `model/recovery.rs`: `PaneRecoveryState`, `pane_recovery_state`, `recovery_item`, `recovery_pane_message` (all new)
  beside `banner_visible` (`:27`), with unit tests.
- `model/resume_notice.rs` (new file, add `pub mod resume_notice;` in `model/lib.rs`): the notice line function.
- `app/store.rs`: `route_event` arm.
- `app/pane_overlay_store.rs`: the notice map, the event arm, a getter for the shown pane.
- `app/focus/overlay.rs`: `RESUME_NOTICE_FOR`, `OverlayButton` variants, `overlay_spec` inputs, the two overlays.
- `app/focus/pane.rs`: recovery inputs, `react`, `press`, `PaneRequest` variants, the notice line element, click and
  resume-on-focus.
- `app/focus/mod.rs`: feed recovery to panes, handle the two new `PaneRequest`s.
- `app/rail.rs`: `recovery_start_fresh` flow with the confirm.
- `app/focus/tests/` (component tests, new file `recovery_panes.rs` registered in `app/focus/tests.rs`), `app/banners_tests.rs`.
- `app/settings/preview.rs`, `app/state_file.rs` (`:176-186`), `app/real_projects.rs`, `app/ids.rs`, `app/main.rs` (`:226-231`): the `live_agents` switch (section 5).
- `gpui/terminal/src/pane_status.rs` only if a change is needed (none expected).

## Design

### 1. The resume notice

Event path: `Event::ResumeNotice` -> `route_event` gains
`Event::ResumeNotice { .. } => (vec![], vec![])` (add it to the "read these themselves" group at `app/store.rs:291-301`),
and the pane overlay store handles it in `fn event` (`app/pane_overlay_store.rs:122`).

The model function (React's text, `src/lib/resumeNotice.ts:70-94`), in `model/resume_notice.rs`:

```rust
pub fn resume_notice_line(outcome: ResumeOutcome, fell_back: bool) -> Option<String>
// words: Resumed -> "resumed previous conversation", Continued -> "continued most recent conversation",
//        Fresh -> "started a new conversation".
// fell_back -> Some("- could not resume that session; {words} -")   (React uses an em dash: "— ... —")
// outcome == Fresh (no fell_back) -> None
// otherwise -> Some("- {words} -")
```

(The line uses the same dash characters as React's source, U+2014. Write them as `\u{2014}` in the Rust string.)

The store keeps `notices: HashMap<String, String>` keyed by `transfer_key(project, worktree)` (the daemon namespace the
event carries): each `ResumeNotice` event replaces the entry with `resume_notice_line(..)` or removes it when `None`.
It notifies the shell only when the visible text changed (the store's existing rule, module doc `:1-9`).
A new getter `PaneOverlayStore::resume_notice(&self, key: &str) -> Option<&str>`.

The model's `TransferEvent::ResumeNotice` keeps its Codex-transfer role: for the same event the store builds
`transfer_key(project, worktree)` and, if a transfer entry exists, reduces
`TransferEvent::ResumeNotice { key, fell_back }` exactly as it reduces `TransferProgress` today
(`app/pane_overlay_store.rs:123-147`: reduce on the one entry, drop a no-change step, otherwise store and `cx.notify()`).

Rendering (pane line): a new dim single-line element at the **top edge of the shown pane**, drawn by
`TerminalPane` (a field `notice: Option<SharedString>` set by the shell from the store, next to the existing
"reattached" pill `app/focus/pane.rs:1959`): text colour the pane theme's dim foreground, the pane's font at 0.9 of its
size, non-interactive (no pointer events). It shows for `RESUME_NOTICE_FOR` = 10 s (a new constant in `app/focus/overlay.rs`, beside `REATTACHED_PILL` `:16`), or until the next
`ResumeNotice` for that key replaces it, or until the key's session ends, whichever comes first (decided). The store arms a timer per
notice (the pattern of its transfer backstops) that removes the entry and notifies.
React prints the line into the terminal so it scrolls away; GPUI cannot write into the byte stream, hence an overlay line.

### 2. The recovery banner live

Already built against the mock (`app/banners.rs:108-145`, `:247-251`, `:417-427`); it goes live as soon as the real
backend emits (04). One app test runs it over the real backend with the sandbox fake host (decided, see below): a
crash turns the strip on, the Resume button calls `recovery_resume_now`, and `Healthy` hides it.

### 3. The per-pane state and copy

**State** (`recoveryPaneState`, `src/lib/recovery.ts:25-41`), a pure function in `model/recovery.rs` beside
`banner_visible`:

```rust
pub enum PaneRecoveryState { Recovering, Suspended }
pub fn recovery_item<'a>(info: &'a DaemonRecovery, project: &str, worktree: &str) -> Option<&'a RecoveryQueueItem>
pub fn pane_recovery_state(info: &DaemonRecovery, project: &str, worktree: &str) -> Option<PaneRecoveryState>
```

Rules, in order: the key's queue item is `Suspended` -> `Some(Suspended)`; otherwise the key is in `info.settled` and the
phase is not `Paused` -> `None`; otherwise any non-`Healthy` phase -> `Some(Recovering)`; else `None`.

**Copy** (`recoveryPaneMessage`, `src/lib/recovery.ts:43-58`):

```rust
pub fn recovery_pane_message(info: &DaemonRecovery, item: Option<&RecoveryQueueItem>) -> &'static str
```

| Condition (first match) | Message |
|---|---|
| item `Resuming` | "Resuming your conversation..." |
| item `Queued` | "Waiting for its turn to resume..." |
| no item and phase `Down` or `AwaitHeadroom` | "Waiting for memory - your session will resume automatically" |
| phase `Restarting` or `Reconciling` | "herdr is restarting - your session will resume automatically" |
| phase `Paused` | "Recovery paused - use "Resume now" above" |
| otherwise | "Recovering..." |

(The punctuation is React's: the ellipsis is U+2026, the dashes U+2014, the quotes U+201C / U+201D. Copy the strings from
`src/lib/recovery.ts:43-58` byte for byte.)

Unit tests in `model/recovery.rs`: every phase x {no item, queued, resuming, suspended, settled}.

### 4. Feeding the pane, overlays and buttons

- `FocusView` (`app/focus/mod.rs`) reads the recovery snapshot from the rail's `Store` (`recovery()`), and for each
  shown pane computes `pane_recovery_state(info, resolved_project, worktree)` and the message and queue item. It pushes
  them with a new `TerminalPane::set_recovery(state: Option<PaneRecoveryState>, message: &'static str, has_item:
  bool, cx)`, called where `set_daemon` is called (`app/focus/mod.rs:1286-1288`) and again whenever the store's recovery
  snapshot changes (observe the store; the snapshot only changes on `Event::DaemonRecovery`).
- `TerminalPane::react` (`app/focus/pane.rs:802-808`) passes the mapped `PaneRecovery` (`None` -> `Idle`,
  `Some(Recovering)` -> `Recovering`, `Some(Suspended)` -> `Suspended`) to `next_pane_status` instead of
  `PaneRecovery::Idle`, and `set_recovery` calls `react`.
- `OverlayButton` (`app/focus/overlay.rs:20-31`) gains `RecoveryResume` (label "Resume", primary, id `recovery-resume`) and
  `RecoveryStartFresh` (label "Start fresh conversation", secondary, id `recovery-start-fresh`). The existing
  `StartFresh` (Ended or failed panes, "recreate the Scratch pane") is a different action and stays.
- `overlay_spec(status, spinner_due, failure)` (`:93-97`) gains two inputs, `recovery_message: &'static str` and
  `has_item: bool`:
  - `Status::Recovering`: spinner, message `recovery_message`, buttons `&[RecoveryStartFresh]` **only when `has_item`**,
    else `&[]` (React shows the button only when the key has a queue item, `TerminalPane.tsx:2150`).
  - `Status::Suspended`: message "Suspended after herdr crash - click to resume" (existing, `:110`), buttons
    `&[RecoveryResume, RecoveryStartFresh]`.
- `TerminalPane::press` (`app/focus/pane.rs:905-920`): `RecoveryResume` emits `PaneRequest::RecoveryFocus`;
  `RecoveryStartFresh` emits `PaneRequest::RecoveryStartFresh`. Two new variants in `PaneRequest`
  (`:172-183`).
- **Click and focus resume**: a pointer press anywhere on the overlay of a `Suspended` pane emits
  `PaneRequest::RecoveryFocus` (React `TerminalPane.tsx:2133`); and a `Suspended` pane that becomes the shown/active pane
  emits it once (React `:946-949`, "resume-on-focus").
- `FocusView` handles them (`app/focus/mod.rs:1465-1502`): `RecoveryFocus` calls
  `backend.recovery_focus(project, worktree)` and surfaces an error through `toast::failure`;
  `RecoveryStartFresh` calls `Rail::recovery_start_fresh(project, worktree, cx)`.
- `Rail::recovery_start_fresh` (new, `app/rail.rs`, beside `kill_session` `:1350`): **always asks first**, with
  `kill_confirm(SessionKill::Fresh)` (`:1898-1901`) -- it does not consult `kill_needs_confirm`, because a recovering
  session reads offline and the confirm would be skipped; then `backend.recovery_start_fresh(resolved, worktree)`; when
  that returns `false` (no queue entry), it falls back to `session_restart(resolved, worktree, true)`, as React does
  (`TerminalPane.tsx:954-961`). Errors toast as today.

### 5. The `live_agents` toggle (UI only)

#167 has landed, so the switch goes where #167's real-projects switch is: the drawer's **Preview** section,
`gpui/app/src/settings/preview.rs` (`PreviewSection`, switch `SWITCH` "Use my real projects" `:21`, the confirm `opt_in_confirm()`
`:31-34`, `toggle` `:81-95`, `render` `:97-123`, registered in `app/settings/mod.rs:37`, `:78`, `:235`, `:643`). Add:

- A second switch **"Launch agents on live lanes"** below the first (constant `LIVE_AGENTS_SWITCH`, id `ids::SETTINGS_PREVIEW_LIVE_AGENTS`, new
  in `app/src/ids.rs` beside `SETTINGS_PREVIEW_REAL`), with its own note and its own confirm (`live_agents_confirm()`, same shape as
  `opt_in_confirm`) whose body says that Restart, Fresh and recovery launch agents in your real worktrees. Turning it on asks first;
  turning it off saves at once; either takes effect at the next start ("Restart to apply").
- Storage: the same small file as the real-projects opt-in, `preview.json` (`real_projects::FILE`, `app/src/real_projects.rs:21`), under a
  new key `LIVE_AGENTS_KEY = "live_agents"` (next to `KEY = "real_projects"` `:23`), through new `StateFile::load_live_agents` /
  `save_live_agents` placed beside `load_real_projects` / `save_real_projects` (`app/src/state_file.rs:176-186`, built on `load_bool` /
  `save_key` `:237-242`), default `false`.
- The switch is enabled only when the installed build reads settings **and** real projects is on (`self.on` of the first switch, saved or
  pending): the behaviour applies only in real-projects mode (06). Otherwise it is disabled with the note "Needs Use my real projects."
- The pre-read is in `app/src/main.rs` next to #167's (`:226-231`, `real_projects::applies(..)` / `store(d).load_real_projects()`): read
  `store(d).load_live_agents()` in the same closure for a real-projects run and hand it to the launch (06).
- Tests next to `preview.rs:127-145`: the section reads the stored value; on needs the confirm; off saves at once; the switch is disabled
  without real projects; the confirm text names real worktrees.

## Tests

- Model (`model/recovery.rs`, `model/resume_notice.rs`): the state table, the message table, the notice line for every
  (outcome, fell_back).
- Store (`app/store.rs`): `route_event(ResumeNotice)` is `(vec![], vec![])`.
- Pane overlay store (`app/pane_overlay_store_tests.rs`): a notice event sets the line, a `Fresh` no-fallback event clears it,
  a Codex transfer entry is reduced by `TransferEvent::ResumeNotice` when `fell_back`.
- Overlay (`app/focus/overlay.rs` tests): `overlay_spec` for `Recovering` with and without an item and for `Suspended`: copy
  and buttons; spinner on `Recovering` only.
- Component tests (`app/focus/tests/recovery_panes.rs`, GPUI `TestAppContext`): over the mock, `crash_server(false)` then ticks:
  the shown pane goes Recovering (message per phase), then back to Running when `Healthy`; with `crash_server(true)` and a
  queued key the pane shows "Waiting for its turn..." and the Start fresh button; a key forced `Suspended` through
  `MockBackend::set_recovery` shows the Suspended overlay with Resume and Start fresh; a click on it, the Resume button and
  becoming shown each call `recovery_focus` (the mock records the action); Start fresh opens the confirm, confirming calls
  `recovery_start_fresh`, declining calls nothing; a `false` answer falls back to `session_restart(.., true)`.
- Banner (`app/banners_tests.rs`): the existing mock cases keep passing; the one over the real backend, built on the test-support gating of `03-gpui-resume.md` (Design 8): `FakeHost`, `RealBackend::with_parts` and `SessionTuning` are re-exported under `feature = "test-support"`, which the app's dev-dependency already enables (`gpui/app/Cargo.toml:95`).
- `live_agents` toggle: the tests listed in section 5 (state file key, confirm, disabled without real projects, pre-read).

## Out of scope

- Any backend behaviour (02, 03, 04, 06). Notifications. The managed server's overlay (06 reuses the Recovering overlay).
- A "Resume now" banner redesign (it exists).

## Open items

None. Decided: the notice line shows for `RESUME_NOTICE_FOR` = 10 s, or until replaced, or until the session ends; the app's real-backend
banner test is built on the test-support gating (03, Design 8); Start fresh always confirms, even when the session reads offline; the
`live_agents` switch is in `settings/preview.rs` under #167's switch; the notice line sits at the top edge of the pane, dim, 0.9 of
the pane font.

## Findings for the planner

All resolved.

1. Resolved: the pane statuses and `next_pane_status` / `PaneRecovery` already exist in `term/pane_status.rs`; the work is wiring the feed
   (`TerminalPane::react`, `app/focus/pane.rs:802-808`).
2. Resolved (follow React): "Start fresh conversation" shows on a Recovering pane only when the key has a queue item
   (`TerminalPane.tsx:2150`).
3. Resolved: Start fresh always confirms, bypassing `kill_needs_confirm` (`app/rail.rs:1357`, `:1390-1404`), with `kill_confirm(SessionKill::Fresh)`.
4. Resolved: `recovery_start_fresh` returns `BackendFuture<bool>`; `false` falls back to `session_restart(.., true)` (`TerminalPane.tsx:954-961`).
5. Resolved: `FocusView` gains the recovery feed (section 4); `app/focus/mod.rs` is shared with #184.
6. Resolved: #167's real-projects switch is `gpui/app/src/settings/preview.rs` (state in `app/src/real_projects.rs` and
   `app/src/state_file.rs:176-186`); the `live_agents` switch is placed beside it. Files in `gpui/app/src/` that this doc cites and that
   the rebase changed are `settings/mod.rs`, `settings/preview.rs`, `state_file.rs`, `main.rs`, `real_projects.rs`, `ids.rs`, `focus/sandbox.rs`,
   `focus/session_smoke.rs`, `cli.rs`; the lines cited for `store.rs`, `pane_overlay_store.rs`, `banners.rs`, `rail.rs`, `focus/mod.rs`,
   `focus/pane.rs`, `focus/overlay.rs` are unchanged.
