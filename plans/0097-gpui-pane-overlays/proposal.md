# 0097 — GPUI port: terminal pane overlays

## Goal

Give the GPUI app's terminal pane (`gpui/app/src/focus/pane.rs`, fed only by `ByteStream::pump`) the
React pane's three in-pane overlays, at parity, on the mock backend:

- the **drive banner** (`src/components/DriveBanner.tsx`, `src/lib/drive.ts` `paneDrive` /
  `driveBannerView`);
- the **agent update hint** (`TerminalPane.tsx` `.pane-update-hint`: the update-prompt hint and the
  pending-restart notice; `src/lib/agentUpdates.ts`, `AgentUpdatesProvider.tsx`);
- the **transfer overlay** (`src/components/TransferOverlay.tsx`, `src/lib/transferPhase.ts`).

The overlays are driven from `MockBackend` state through `Backend` seam calls and events; the real
flows are a later task. The real backend (`gpui/backend-real`) only gains pure `not_yet` stubs.

**The hard constraint** is performance: while hidden, the overlays add **no work** to the pump path
or the eager-present path — nothing per batch, nothing per frame — and tests prove it.

**A small extra fix** rides along as its own commit: the perf report's `run_root` and its scrubbers
still name the Scratch root (`<tmp>\keitora-gpui-poc\scratch`), but isolated runs moved the panes to
`<tmp>\keitora-gpui-perf\<run>\scratch`.

**How to read this document.** "What React does" is the parity target. "Technical design" is the
contract: file names, type names, signatures, strings and numbers there are decisions, not
suggestions. Strings in `code` are exact, including `…` (U+2026), `—` (U+2014) and `×` (U+00D7).
`{x}` is an interpolation.

## What React does (the parity target)

### Placement

`TerminalPane.tsx:2025-2140` draws, inside `.pane` (position relative) and over `.term-host`:

| Element | When | Position | z |
|---|---|---|---|
| `DriveBanner` | `drive && !transfer` | absolute strip, `top/left/right: 0` | 12 |
| prompt hint `.pane-update-hint` | `promptedCli && !transfer` (`promptedCli` only while `status === "running"`) | absolute, `top: 8px`, centred | 12 |
| restart notice `.pane-update-hint` | `restartAction === "notice" && restartCli && !promptedCli` | same box | 12 |
| `TransferOverlay` | `transfer` (whatever the status) | `.pane-overlay`, `inset: 0` | 15 |
| status overlay `.pane-overlay` | `status !== "running" && !transfer` | `inset: 0` | 15 |

`.pane.driven .pane-update-hint { top: 44px }` moves the hint under the banner. Nothing here resizes
the terminal: they are overlays (no refit, no pty resize).

### Drive banner (`drive.ts`)

`paneDrive(activity, session, driveView)` → `PaneDrive | null`:
- `driver = session.driven_by ?? activity.drivenBy ?? null`; null → no banner.
- `paused = activity.drivePaused ?? view.paused ?? false`;
- `pendingCount = view.pending.length ?? activity.pendingPrompts ?? 0` (view first);
- `firstPending = view.pending[0]` as `{toolName, summary}`, else null;
- `escalatedReason = session.state === "waiting" && !session.brokered ? session.escalated_reason ?? null : null`;
- `forcedFrom = view.forced_from ?? null`.

`driveBannerView(d)`:
- **text**: escalated → `{driver} escalated: {reason}`; else paused →
  `Driven by {driver} (paused) — prompts come to you, and {driver} can't send until resumed.`; else
  `Driven by {driver} — what you type here mixes with {driver}'s prompts.`
- **buttons**, in order: `Take over` (disabled with title `No pending prompts` when
  `pendingCount === 0`), `Resume` (only when paused), `Release`.
- **pendingLine** (only when `firstPending`): lead `{driver} is deciding: {toolName}`, then the
  summary as code, cut to `BANNER_SUMMARY_MAX = 80` chars (chars, not UTF-16 units) plus `…` when
  longer, then more = ` (+{pendingCount-1} more)` when `pendingCount > 1`, else empty.
- **note**: `Took over from {forcedFrom}.` when `forcedFrom`.
- **escalated** = `!!escalatedReason`; **deciding** = `pendingLine !== null`: either one switches the
  strip to the waiting colours.
- ARIA: `role="status"`, `aria-live="polite"`. The banner never takes the keyboard.

Actions (`App.tsx:876-882`, `runPaneDriveAction`): Take over → `take-over`, Resume →
`resume-driver`, Release → `release`, through the same `runDriveAction` the lane menu uses (its toasts
included), with `driver` from the pane's drive (fallback `the driver`).

Style (`App.css:1592-1645`): 12px text `--tx-1`, padding 4px 8px, gap 4px 10px, wrapping;
background `accent-2` 14 % over `bg-2`, bottom border `accent-2` 40 % over `line`; deciding/escalated:
`waiting` 14 % over `bg-2`, border `waiting` 55 % over `line`. Pending row 100 % wide, `--tx-2`, its
code mono `--tx-1`. Buttons: padding 2px 8px, 11.5px, weight 600, radius 6, 1px `line` border, `tx-1`,
transparent; hover `tx-1` 10 %; disabled opacity 0.45.

### Agent update hint (`agentUpdates.ts`, `AgentUpdatesProvider.tsx`, `TerminalPane.tsx`)

Two hints share one box:

1. **Prompt hint.** `agent-updates://prompt {project, worktree, cli}` marks the session prompted
   (and triggers a quiet check). Shown while the pane is `running`; the mark is dropped when the pane
   is neither `running` nor `attaching` (it survives an attach) and at the pane's next spawn. Text `updatePromptHint(cli)` =
   `{CliTitle} is asking to update — answer in the terminal, or use keitora's updater`; buttons
   `update {cli}` (opens the AgentUpdate dialog) and `×` (`aria-label="Dismiss"`, clears the mark).
2. **Restart notice.** `agent-updates://restart {cli, keys}` marks sessions for a restart onto the
   updated CLI. `pendingRestartAction({pending, markedBeforeMount, status, transferring})`:
   not pending or transferring → `none`; terminated → `drop`; marked before the pane mounted →
   `notice` when running, else `none`; otherwise `restart` for `running`, `spawn-failed`, `ended`,
   `ended-while-away`, `lost`, else `none`. `restart` relaunches at once; `notice` shows
   `restartNoticeCopy(cli, version)` = `restart to use {CliTitle} {version}` or
   `restart to use the updated {CliTitle}` with buttons `restart` (takes the mark, restarts) and `×`
   (takes the mark). `drop` forgets the mark. Hidden while the prompt hint shows.

Style (`App.css:1558-1590`): absolute, top 8px, centred, max width `100% - 32px`, padding
4px 6px 4px 12px, gap 8px, 12px `tx-1`, `bg-2`, 1px border `accent` 50 % over `line`, radius 8,
shadow `0 2px 8px rgba(0,0,0,.35)`. Buttons like the drive banner's (no disabled state). ARIA
`role="status"`.

### Transfer overlay (`transferPhase.ts`, `TransferOverlay.tsx`, `App.tsx:529-900`)

The **phase machine** (`transferReducer`, pure): a map keyed `{project}/{worktree}` of
`TransferEntry {project, worktree, to, mode: transfer|switch, phase: importing|restarting, startedAt,
progress, cancelling, result}`. Events: `begin`, `progress`, `cancel_requested`, `outcome`, `failed`,
`spawn_settled`, `resume_notice`, `backstop`. Effects: `restart {fresh}`, `inject_handoff`,
`toast {message, diagnostics}`, `settle`, `report {ok, message}`. Every terminal path goes through
`finish` (remove, toast, settle, report). The controller owns one backstop timer per `restarting`
entry (`RESTARTING_BACKSTOP_MS = 120_000`), and drops a progress event that changes nothing visible
(`sameVisibleEntry`).

The **overlay**: covers the pane (`.pane-overlay`, `inset: 0`, `bg-0` 82 %), takes focus on every
phase change (the Cancel button when there is one, else the overlay), `role="status"`,
`aria-live="polite"`, spinner `aria-label` `Switching` or `Transferring`. Content:
- a switch with no result yet: `Switching to {CliTitle}…`;
- importing: `Transferring to {CliTitle}…`, then `progressLabel(progress)`, then the progress
  message (detail, when non-empty), `Elapsed {m:ss}` (ticks every second, only while importing),
  `Input is paused while the conversation is imported.`, and — only for a Claude→Codex transfer — a
  secondary `Cancel` button (`Cancelling…` while cancelling), disabled unless `canCancel`;
- otherwise: `Starting {CliTitle}…`.

`progressLabel`: null `Preparing transfer…`; `preflight` `Checking the Claude session…`;
`starting_codex` `Starting Codex…`; `initializing` `Initializing Codex…`; `importing`
`Importing the conversation…`; `awaiting_completion` `Waiting for Codex to finish the import…`;
`reading_ledger` `Checking the imported session…`; `persisting` `Saving the transfer…`; `cancelling`
`Cancelling…`.

Toasts: `resultToast` (`Transferred {worktree} to {CliTitle}.`, `Switched {worktree} to {CliTitle}.`,
or `freshToastMessage`), `Transfer cancelled.`, the backend's error text, `backstopMessage`
(`{CliTitle} did not report that it started within 120 seconds. Check the {worktree} pane.`). Starting a
second transfer for a key already in flight toasts `A transfer is already in progress for this
worktree.` (`App.tsx:748`); a second switch toasts `A transfer or switch is already in progress for
this worktree.` (`App.tsx:896`). App starts a transfer by selecting the
worktree and showing Focus first, so the overlay renders on a visible pane.

## Scope

**In:**
1. Model (pure, `gpui/model`): the drive banner view; the transfer phase machine and overlay view;
   the update-hint copy and `pending_restart_action`; one composition function that decides what the
   visible pane shows. React tests ported.
2. Backend seam: three events (`TransferProgress`, `AgentUpdatePrompt`, `AgentUpdateRestart`); the
   transfer and switch calls return their `TransferOutcome`; `cancel_transfer`, `transfer_settled`,
   `inject_handoff_summary`. MockBackend: a scripted transfer on the script driver, hooks for tests and
   demos. Real backend: `not_yet` stubs only.
3. App: one store for the per-session overlay state (`PaneOverlayStore`), the overlay view
   (`PaneOverlays`) mounted over the visible pane only while it shows something, the shell wiring
   (focus, status, drive), the rail routing transfers and switches through the store.
4. Zero-work tests, accessibility ids and roles, `--demo overlay:<variant>` screenshots (dark and
   light), parity notes.
5. The `run_root` / scrubber fix (separate commit).

**Out (seams left, recorded in the parity file):**
- The transfer **confirm dialogs** (React's transcript preview before a transfer, `switchConfirmCopy`
  before a switch): the real-flow task. The rail starts transfers and switches unconfirmed, as today.
- The **`report` effect** (a driver's swap request): no driver swaps exist in the GPUI app; ignored.
- **Copy diagnostics** on transfer toasts (`transfer_diagnostics`): plain toasts here.
- **`resume_notice`** (`pty://resume` fell-back notice): the reducer handles it (ported and tested),
  but nothing emits it yet.
- **`transferBusyKeys`** in the rail menu (`store.rs` `transfer_busy: false`): stays stubbed.
- The **AgentUpdate dialog**: the hint's `update {cli}` records `UiStub::AgentUpdate(cli)`, exactly as
  the agent update banner does.
- Restarting a real agent CLI: "restart" here is `Backend::session_restart`, a recorded mock action;
  the Scratch pane itself is not relaunched.

## Architecture

```
MockBackend ──events──► PaneOverlayStore (global entity, app)        RailStore (snapshot: sessions,
   │  TransferProgress        transfers: TransferMap + backstops        activity, drives)
   │  AgentUpdatePrompt       prompted, restart marks, statuses              │
   │  AgentUpdateRestart      mounted lanes, installed versions              │ RailEvent::Drive
   │  AgentUpdatesStatus             │ notify (only on change)               │ (pane drive changed)
   ▼                                 ▼                                       ▼
 Backend calls ◄──── effects ──── FocusShell::sync_pane_overlay ◄──── PaneRequest::Status
 (transfer, switch, restart,          │ compose(...) → PaneOverlaySpec      (pane status changed,
  settle, cancel, drive_*)            │ empty → pane_overlay = None          emitted only on change)
                                      ▼
                       Option<PaneOverlays>  (entity, drawn .cached() as the last child of
                                              the stage pane div, over the cached pane)
```

- The overlay entity exists **only while it shows something** for the visible lane. Hidden, the shell
  holds `None`: its render adds no child, the stage pane div is unchanged, and nothing runs.
- Nothing about the overlays is computed in any render. `sync_pane_overlay` runs only on: the store's
  notify, `RailEvent::Drive`, `RailEvent::Focus` (via `refresh`), a visible pane's
  `PaneRequest::Status`, and the view switches (`show_view`, `open_diff`/`close_diff`). None of these
  fires per pump batch or per frame (the pane's `set_status` emits only on a status *change*).
- **The pump and present paths are untouched.** `TerminalPane::service`, `model_changed`,
  `kick_eager`, `changed` and `render` gain nothing. The pane's only change is one `cx.emit` inside
  `set_status`'s existing `if was != status` branch.
- Input blocking needs no pane change: the transfer overlay takes the keyboard (the terminal's key
  path only runs while the terminal has focus) and occludes the pane (no click, wheel, context menu
  or drop reaches it).

## Technical design

### 1. Model: drive banner (`gpui/model/src/drive.rs`, extended)

```rust
/// The pane banner's facts, or `None` when the worktree isn't driven (`paneDrive`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneDrive {
    pub driver: String,
    pub paused: bool,
    pub pending_count: u32,
    /// The oldest pending prompt `(tool_name, summary)`; known only from a drive view.
    pub first_pending: Option<(String, String)>,
    pub escalated_reason: Option<String>,
    pub forced_from: Option<String>,
}

pub fn pane_drive(
    a: Option<&WorktreeActivity>,
    s: Option<&WorktreeSession>,
    v: Option<&DriveView>,
) -> Option<PaneDrive>;

/// A driven pane banner's button (`DriveBannerAction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DriveBannerAction { TakeOver, Resume, Release }

impl DriveBannerAction {
    /// `Take over`, `Resume`, `Release`.
    pub fn label(self) -> &'static str;
    /// `take-over`, `resume`, `release` (element ids).
    pub fn id(self) -> &'static str;
    /// The lane-menu action it runs: TakeOver → TakeOver, Resume → ResumeDriver,
    /// Release → Release.
    pub fn menu_item(self) -> DriveMenuItem;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveBannerButton {
    pub action: DriveBannerAction,
    pub disabled: bool,
    /// Set only to explain a disabled button.
    pub title: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingLine { pub lead: String, pub summary: String, pub more: String }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveBannerView {
    pub text: String,
    pub escalated: bool,
    pub deciding: bool,
    pub buttons: Vec<DriveBannerButton>,
    pub pending_line: Option<PendingLine>,
    pub note: Option<String>,
}

pub const BANNER_SUMMARY_MAX: usize = 80;
pub fn drive_banner_view(d: &PaneDrive) -> DriveBannerView;
```

`pane_drive` reads `WorktreeSession.driven_by`, `.brokered`, `.escalated_reason`, `.state`;
`WorktreeActivity.driven_by`, `.drive_paused`, `.pending_prompts`; `DriveView.paused`, `.pending`,
`.forced_from` (the GPUI field names for React's camelCase). The cut counts `char`s. An empty
`escalated_reason` counts as none (React's `!!escalatedReason`), for both the text and `escalated`.
`pending_count` is the view's `pending.len()` whenever a view exists (even empty), else the
activity's count. `paused` is the activity row's flag when there is a row (it always carries one,
so its `false` wins, as in React), else the view's, else `false`.

### 2. Model: transfer phase machine (`gpui/model/src/transfer.rs`, new)

Wire types (in `transfer.rs`, `serde` like the rest of the model): struct fields are camelCase on the
wire (`elapsedMs`, `deadlineMs`, `threadId`, `reasonText`: `#[serde(rename_all = "camelCase")]`),
enum values snake_case (`starting_codex`, the outcome's `tag = "kind"`):

```rust
pub enum TransferPhase { Preflight, StartingCodex, Initializing, Importing,
    AwaitingCompletion, ReadingLedger, Persisting, Cancelling }
pub struct TransferProgress {          // `transfer://progress`
    pub project: String, pub worktree: String, pub phase: TransferPhase,
    pub message: Option<String>, pub elapsed_ms: u64, pub deadline_ms: u64,
}
pub enum TransferOutcome {
    Imported { thread_id: String },
    Fresh { reason_text: String },     // React's `reason` code is not ported (not read by the UI)
    Done,
    Cancelled,
    Switched { from: CliKind, to: CliKind },
}
```

The machine, a line-for-line port of `transferReducer` (keys `transfer_key(project, worktree)` =
`{project}/{worktree}` with the **resolved** project name, the daemon namespace the events carry):

```rust
pub const RESTARTING_BACKSTOP: Duration = Duration::from_secs(120);
pub fn transfer_key(project: &str, worktree: &str) -> String;
pub enum TransferMode { Transfer, Switch }
pub enum EntryPhase { Importing, Restarting }
pub enum TransferResult { Imported, Fresh { reason_text: Option<String> }, Done, Switched }
pub struct TransferEntry {
    pub project: String, pub worktree: String, pub to: CliKind, pub mode: TransferMode,
    pub phase: EntryPhase,
    /// Milliseconds on the caller's clock at `Begin`; the overlay's elapsed clock.
    pub started_at_ms: i64,
    pub progress: Option<TransferProgress>, pub cancelling: bool,
    pub result: Option<TransferResult>,
}
pub type TransferMap = BTreeMap<String, TransferEntry>;
pub enum SpawnResult { Ok, Err(String) }
pub enum TransferEvent {
    Begin { project: String, worktree: String, to: CliKind, now_ms: i64, mode: TransferMode },
    Progress { key: String, progress: TransferProgress },
    CancelRequested { key: String },
    Outcome { key: String, outcome: TransferOutcome },
    Failed { key: String, error: String },
    SpawnSettled { key: String, result: SpawnResult },
    ResumeNotice { key: String, fell_back: bool },
    Backstop { key: String },
}
pub enum TransferEffect {
    Restart { project: String, worktree: String, fresh: bool },
    InjectHandoff { project: String, worktree: String },
    Toast { message: String, kind: ToastTone, diagnostics: bool },
    Settle { project: String, worktree: String },
    Report { project: String, worktree: String, ok: bool, message: String },
}
pub enum ToastTone { Success, Info, Error }
pub struct TransferStep { pub changed: bool, pub effects: Vec<TransferEffect> }

/// Apply `event` to `map` in place; `changed` is false (and `map` untouched) for an unknown key
/// or an entry in the wrong phase, exactly where React returns the same map object.
pub fn transfer_reduce(map: &mut TransferMap, event: TransferEvent) -> TransferStep;
/// React's `sameVisibleEntry`: phase, cancelling, progress phase and message.
pub fn same_visible_entry(a: &TransferEntry, b: &TransferEntry) -> bool;
pub fn result_toast(e: &TransferEntry) -> String;
pub fn fresh_toast_message(reason_text: Option<&str>) -> String;
pub fn backstop_message(e: &TransferEntry) -> String;
pub fn progress_label(p: Option<&TransferProgress>) -> &'static str;
pub fn format_elapsed(ms: i64) -> String;        // `m:ss`, negative reads as 0
pub fn can_cancel(e: &TransferEntry) -> bool;
pub fn blocks_input(e: Option<&TransferEntry>) -> bool;
/// Transfer: `A transfer is already in progress for this worktree.`;
/// switch: `A transfer or switch is already in progress for this worktree.` (React's two texts).
pub fn already_in_flight_message(mode: TransferMode) -> &'static str;
```

**Toast tone** (React has one toast kind): a `finish` with `ok` → `Success`, except a `Fresh` result
(a fallback warning) → `Info`; `Transfer cancelled.` → `Info`; every failure (backend error, spawn
error, backstop) → `Error`. The in-flight refusal is `Info`. `diagnostics` is React's
`diagnostics !== null`, kept so the later task can add the Copy diagnostics action; the app ignores it.

**The overlay view** (pure):

```rust
pub struct TransferOverlayView {
    /// The spinner's accessible label: `Switching` or `Transferring`.
    pub spinner_label: &'static str,
    /// The headline (`.pane-msg`).
    pub title: String,
    /// The progress label (importing only).
    pub progress: Option<&'static str>,
    /// Secondary lines (`.pane-msg-detail`), in order: the progress message (when non-empty),
    /// `Elapsed {m:ss}`, `Input is paused while the conversation is imported.`
    pub details: Vec<String>,
    /// `Some` only for an importing Claude→Codex transfer: (label, enabled).
    pub cancel: Option<(&'static str, bool)>,
    /// The elapsed line ticks: re-render once a second while true (importing only).
    pub ticking: bool,
}
pub fn transfer_overlay_view(e: &TransferEntry, now_ms: i64) -> TransferOverlayView;
```

Not ported (pane restart-signal helpers that need the real restart path): `spawnFailedCopy`,
`restartAfterFailure`, `restartNeedsConfirm`, `restartPlan`, `shouldHonourSignal`, `isMidTurn`,
`midTurnNote`, and the controller's timers (they live in the app store, §6).

### 3. Model: update hint (`gpui/model/src/agent_updates.rs`, extended)

```rust
pub fn update_prompt_hint(cli: CliKind) -> String;
pub fn restart_notice_copy(cli: CliKind, version: Option<&str>) -> String;
pub enum PendingRestartAction { None, Restart, Notice, Drop }
pub fn pending_restart_action(pending: bool, marked_before_mount: bool, status: PaneStatus,
    transferring: bool) -> PendingRestartAction;
```

`PaneStatus` (in `pane_overlays.rs`) is a model-side mirror of
`keitora_terminal::pane_status::Status`: the model crate can't depend on the terminal crate (the
terminal crate depends on the model), so the terminal crate gets `impl From<Status> for
keitora_ui_model::pane_overlays::PaneStatus`, an exhaustive `match`, with a test over
`ALL_STATUSES`. Variants, same names (verified): `Running, Attaching, DetachedAlive, DaemonDown,
Recovering, Suspended, SpawnFailed, Ended, EndedWhileAway, Lost, Terminated`.

### 4. Model: composition (`gpui/model/src/pane_overlays.rs`, new)

```rust
/// What the visible pane shows over its terminal; `is_empty()` → nothing is mounted.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PaneOverlaySpec {
    pub drive: Option<DriveBannerView>,
    pub hint: Option<UpdateHint>,
    pub transfer: Option<TransferEntry>,
    /// The pane is not running: the transfer overlay's backdrop is opaque (see departures).
    pub pane_down: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateHint {
    /// `update_prompt_hint(cli)`; buttons `update {cli}` and `×`.
    Prompt(CliKind),
    /// `restart_notice_copy(cli, version)`; buttons `restart` and `×`.
    Restart { cli: CliKind, version: Option<String> },
}
pub struct PaneOverlayInputs<'a> {
    pub drive: Option<&'a PaneDrive>,
    pub transfer: Option<&'a TransferEntry>,
    pub prompted: Option<CliKind>,
    /// The restart mark and whether it was set before the pane mounted.
    pub restart_mark: Option<(CliKind, bool)>,
    pub version: Option<&'a str>,
    pub status: PaneStatus,
}
pub fn compose(i: &PaneOverlayInputs) -> PaneOverlaySpec;
impl PaneOverlaySpec { pub fn is_empty(&self) -> bool; }
```

Rules (React's conditions): a transfer hides the drive banner and both hints; the drive banner shows
only while `status == Running` (departure, below); the prompt hint only while running; the restart
notice only when `pending_restart_action(...) == Notice` and no prompt hint. `pane_down = status !=
Running`. The spec carries the transfer entry (not its view) because the elapsed line depends on the
clock; the view computes `transfer_overlay_view` at render.

### 5. Backend seam

`gpui/backend/src/backend.rs`:

```rust
pub enum Event {
    …
    /// `transfer://progress` (advisory; every subscriber filters by project/worktree).
    TransferProgress(TransferProgress),
    /// `agent-updates://prompt`: a launch found the CLI on its own update screen.
    AgentUpdatePrompt { project: String, worktree: String, cli: CliKind },
    /// `agent-updates://restart`: restart these sessions onto the updated CLI.
    AgentUpdateRestart { cli: CliKind, keys: Vec<UpdateSession> },
}

// ── Pane overlays ──── (new trait block after "Banners and overlays")
/// `jsonl`: the Claude transcript the user confirmed (React's `confirmedJsonl`); `None` here, the
/// real-flow task fills it. Added now so the signature changes once.
fn transfer_worktree(&self, project: &str, worktree: &str, to: CliKind, jsonl: Option<String>)
    -> BackendFuture<TransferOutcome>;
fn switch_worktree_cli(&self, project: &str, worktree: &str, to: CliKind) -> BackendFuture<TransferOutcome>;
/// `cancel_transfer`: ask an in-flight Claude→Codex import to stop; a no-op once committed.
fn cancel_transfer(&self, project: &str, worktree: &str) -> BackendFuture<()>;
/// `transfer_settled`: the transfer's restart settled; clears the backend's transferring marker.
fn transfer_settled(&self, project: &str, worktree: &str) -> BackendFuture<()>;
/// `inject_handoff_summary`: the Codex→Claude summary, once the restarted session is idle.
/// `true` when one was injected.
fn inject_handoff_summary(&self, project: &str, worktree: &str) -> BackendFuture<bool>;
```

`transfer_worktree` / `switch_worktree_cli` move out of the "Actions" block into the new block, with
their new return type (they were `BackendFuture<()>`). `rail.rs:817-818` no longer calls them (§7).

**Real backend** (`gpui/backend-real/src/real.rs`): the two changed signatures keep their
`not_yet(…)`; the three new methods return `not_yet("cancelling a transfer")`,
`not_yet("settling a transfer")`, `not_yet("injecting the handoff summary")`. Nothing else, and
never a keitora-tasks call.

**MockBackend** (`gpui/backend/src/mock.rs`):
- `ActionKind` gains `CancelTransfer`, `TransferSettled`, `InjectHandoff` (with `Action` variants
  carrying `project`, `worktree`); `TransferWorktree` and `SwitchWorktreeCli` stay.
- **The scripted transfer.** `transfer_worktree` logs the action, honours `fail_next` (an `Err` at
  once, nothing changed), refuses a key already in flight with
  `BackendError::Failed("a transfer or switch is already running for {worktree}")`, then registers a
  `MockTransfer { project, worktree, to, mode, script: TransferScript, at: usize, wait: u32,
  cancelling: bool, reply: oneshot::Sender<BackendResult<TransferOutcome>> }` and returns the reply's
  receiver. Registering sets `st.wake = true` (the driver parks on its wake channel while no script is
  active). `scripts_active()` is true while any transfer still has a scripted step or its end to
  deliver; a hanging transfer (end `None`) whose last progress event is out stays registered (so it
  is refused and can be cancelled) but no longer counts, so the driver parks instead of stepping
  forever. A transfer whose reply receiver was dropped (`reply.is_canceled()`) is unregistered at its
  next step.
  Each `step_script` advances every transfer: when its `wait` reaches zero it emits the next scripted
  `Event::TransferProgress` (with `elapsed_ms = steps × 250`, `deadline_ms = 600_000`), or, past the
  last step, sends the script's end and unregisters. An end of `None` hangs: the reply is never sent
  (demos freeze a phase this way).
- `pub struct TransferScript { pub steps: Vec<(u32, TransferPhase, Option<String>)>, pub end:
  Option<Result<TransferOutcome, String>> }` (`u32` = steps to wait before that progress event).
  Defaults (`TransferScript::default_for(mode, to)`):
  - Claude→Codex: `(1, Preflight)`, `(2, StartingCodex)`, `(2, Initializing)`,
    `(2, Importing, "Imported 12 of 40 turns")`, `(3, AwaitingCompletion)`, `(2, ReadingLedger)`,
    `(2, Persisting)`, end `Ok(Imported { thread_id: "mock-thread-1" })` after 2 more steps.
  - Codex→Claude: no progress events; end `Ok(Done)` after 8 steps.
  - a switch: no progress events; end `Ok(Switched { from, to })` after 2 steps (`from` = the
    worktree's current CLI).
  - Ending `Imported`/`Fresh`/`Done`/`Switched` persists `to` as the worktree's CLI (the worktree
    record's `cli: CliKind` and the activity row's `cli: String`; sessions carry no CLI) and emits
    `WorktreesChanged`.
- `cancel_transfer` logs; for a registered Claude→Codex transfer that has not emitted `Persisting`,
  sets `cancelling` and `st.wake = true`, emits progress `Cancelling`, and on the next step replies
  `Ok(Cancelled)`
  (unregisters, persists nothing). Otherwise a no-op `Ok(())`.
- `switch_worktree_cli` is the same machine with the switch script.
- `transfer_settled` and `inject_handoff_summary` log and resolve (`Ok(())`, `Ok(true)`).
- Hooks: `set_transfer_script(script)` (the next transfer or switch uses it, once),
  `set_drive_session(key, worktree, brokered: bool, escalated_reason: Option<String>)` and
  `update_drive(key, driven, impl FnOnce(&mut DriveView))` (both emit `DrivesChanged` +
  `SessionsChanged`; the escalated and took-over demos need them),
  `agent_update_prompt(project, worktree, cli)` (emits `AgentUpdatePrompt`),
  `transfers_in_flight() -> usize`.
- `agent_update_restart(cli)` also emits `Event::AgentUpdateRestart { cli, keys }` with the keys it
  returns (React's backend emits the event; the call's reply is the toast's count).

Mock tests (`mock_tests.rs`, over `&dyn Backend` + hooks): the default Claude→Codex script emits its
phases in order and resolves `Imported`; cancel mid-import resolves `Cancelled` and persists nothing;
cancel after `Persisting` is a no-op; a second transfer for the same key fails; `fail_next` fails at
once; a hanging script never resolves, stays refused for its key, and lets `scripts_active()` go
false once its steps are out; a switch resolves `Switched` with
the old CLI; the CLI is persisted on success; `agent_update_restart` emits the restart event.
**Ripple:** the `mock_tests.rs` test around lines 620-632 `block_on`s both calls with no driver
running and asserts the snapshot is unchanged and no event went out. Once scripted they would block
forever, emit progress and persist the CLI, so the two calls leave that "only recorded" test and get
their own tests (driven with `step_scripts`). The mock's module doc stops listing them as recorded-only.
- `scripts_active()` now covers transfers too, so `demo.rs`'s `sampler_ready` switches to a new
  `MockBackend::perf_active()` (the perf lease's subscribe landed).

### 6. App: `PaneOverlayStore` (`gpui/app/src/pane_overlay_store.rs`, new)

A global entity, the `UpdatesStore` pattern (`init(backend, cx)` once in `main.rs` and the test
harnesses right after `updates::init`; `store(cx)`). It owns its own event stream (subscribed before
its seed `agent_updates_status`, for the installed versions).

```rust
pub struct PaneOverlayStore {
    backend: Arc<dyn Backend>,
    transfers: TransferMap,
    /// One backstop task per `Restarting` entry (`RESTARTING_BACKSTOP`).
    backstops: HashMap<String, Task<()>>,
    /// Sessions whose launch sits on the CLI's update screen (session key → CLI).
    prompted: HashMap<String, CliKind>,
    /// Restart marks: session key → (CLI, set before the pane mounted).
    restart: HashMap<String, (CliKind, bool)>,
    /// The last status each mounted pane reported.
    statuses: HashMap<String, PaneStatus>,
    /// Sessions with an open pane.
    mounted: HashSet<String>,
    /// Installed versions, for the restart notice.
    versions: ByCli<Option<String>>,
    _events: Task<()>,
}
```

Session key = `transfer_key(resolved, worktree)` everywhere in the store. The elapsed clock is the
rail's `Arc<dyn Clock>` (`init(backend, clock, cx)`; the mock's clock in mock runs; `main.rs` and the
focus and board rigs keep an `Arc::clone` before the clock moves into the rail store, and the focus
rig keeps it on `Rig` so tests can move it; the banners rig has no shell and needs no store), so tests and
screenshots are deterministic. On the mock it moves per tick (2.5 s), so the interactive elapsed line
steps in ticks (departure 8); a real clock ticks by the second.

- **Keys.** `mounted`, `status` and every read take `transfer_key(lane.resolved, lane.worktree)`,
  never the registry lane key (`StageLane.key`, `Held.lane`).
- **Events.** `TransferProgress` → `Progress` (dropped when `same_visible_entry`, React's controller);
  `AgentUpdatePrompt` → `prompted` insert; `AgentUpdateRestart` → for each key, a mark with
  `before_mount = !mounted.contains(key)`, **resolved at once** through `pending_restart_action` with
  the key's last status (a mounted, running pane restarts now, as React's mounted pane does); with no
  status (unmounted) the mark waits;
  `AgentUpdatesStatus` → `versions`. Notify only on change.
- **`begin(resolved, worktree, to, mode, cx)`** — refuses (toast `already_in_flight_message(mode)`, kind
  `Info`) when the key is in flight; else `Begin`, notify, then spawns the backend call
  (`transfer_worktree` or `switch_worktree_cli`) and dispatches `Outcome` or
  `Failed { error: e.message() }` with its result.
- **`cancel(key, cx)`** — `CancelRequested` (notify), then `backend.cancel_transfer` (errors ignored).
- **Effects** (`run_effect`): `Restart` → `backend.session_restart(project, worktree, fresh)`, its
  result dispatched as `SpawnSettled` (`Ok(_)` → `Ok`, `Err(e)` → `Err(e.message())`); `InjectHandoff`
  → `backend.inject_handoff_summary` (result ignored); `Toast` → `toast::show` with the tone's kind;
  `Settle` → `backend.transfer_settled` (errors ignored); `Report` → ignored (out of scope).
- **Backstops**: after each dispatch, a `Restarting` entry without a task gets one
  (`cx.background_executor().timer(RESTARTING_BACKSTOP)` then `Backstop`); tasks of entries no longer
  restarting are dropped.
- **Pane facts** (called by the shell): `mounted(key, on, status)` — `on`: record the status (the
  shell passes `Status::Attaching`, which every new pane starts in: the pane's own first emit fires
  inside `cx.new`, before the subscription exists, and `TerminalPane::status()` is test/perf-only),
  set `before_mount = true` on any existing restart mark (React decides it per mount), then resolve
  it; `!on`: forget the status. `status(key, status)` (a status
  change: a prompt mark is dropped when the pane is neither `Running` nor `Attaching` (React keeps it
  through an attach); a restart mark resolves through
  `pending_restart_action`: `Restart` → take the mark + `session_restart(…, false)` (errors toast
  through `toast::failure`); `Drop` → take the mark), `dismiss_prompt(key)`, `take_restart(key) ->
  bool`.
- Any restart the store issues (transfer or update) also drops that key's prompt mark (React clears it
  at the next spawn).
- `AgentUpdatePrompt` also starts a quiet check (`agent_updates_check(false)`, result ignored), as
  React's provider does.
- **Reads**: `transfer(key)`, `prompted(key)`, `restart_mark(key)`, `version(cli)`, `in_flight(key)`.
- `#[cfg(test)] pub fn reads(&self) -> u64` counts every read the shell makes (the zero-work proof).

### 7. App: rail routing

`rail.rs` `run_action`: `PendingAction::Transfer { to }` / `Switch { to }` first select the lane
(`select_lane(&a.key, &w, cx)`, which emits `LaneSelected` and so shows Focus, as React does), then
call `pane_overlay_store::store(cx).update(cx, |s, cx| s.begin(&a.resolved, &w, to, mode, cx))`. The
rail test rig without the global (rail-only tests) keeps working: `store_opt(cx) -> Option<…>`, and
with none the rail falls back to calling the backend directly and dropping the outcome (today's
behaviour).

`RailEvent::Drive` (new, kept apart from `Focus`): emitted from `RailView::sync` when the focus
lane's `PaneDrive` changed (`last_drive: Option<PaneDrive>` beside `last_focus`, React's per-pane
`paneDrive`). The comparison sits with the focus comparison, **before** `sync`'s
`if ch.is_empty() return`. `sync` also runs on Ctrl presses; the lookup is a few row finds, never on
a per-batch or per-frame path, so it is not gated further. `RailStore` gains `pub fn
pane_drive(&self, lane: &StageLane) -> Option<PaneDrive>`: the session and activity rows of
`lane.worktree` in the active project, and the `DriveView` with `driven == lane.worktree` from
`snap.drives[lane.resolved]` (a `Vec` per resolved name).

`StageLane` gains `pub resolved: String` (the group's `resolved_name`), filled in `stage_lane`.

### 8. App: the pane and the shell

**Pane** (`focus/pane.rs`): `PaneRequest` gains `Status(Status)`; `set_status` emits it inside the
existing `if was != status` branch. Nothing else in the pane changes. `PaneRequest` carries no lane:
the shell knows which pane spoke from its subscription (below).

**Shell** (`focus/mod.rs`):
- New field `pane_overlays: Option<(Entity<PaneOverlays>, Subscription)>` (named apart from the
  pane's own status overlay, `ids::pane_overlay`); `_overlay_store_sub` observes the store with
  `observe_in` (a window, for focus moves).
- **Lane-aware pane events.** `pane_for` takes `window` and subscribes with `cx.subscribe_in(&pane,
  window, …)`, the closure capturing the lane's `key` and `resolved`: `Status` goes to the store for
  *that* session (hidden panes change status too: a stream end, an eviction, the daemon), and only a
  visible pane's status triggers `sync_pane_overlay`. `Launch`/`Retry` keep today's behaviour. `Held`
  gains `resolved`, so eviction and `shutdown` can tell the store `mounted(key, false, …)`.
- `sync_pane_overlay(&mut self, window, cx)`: for the visible lane only (none in board view, the
  stage's error state, or with no lane), read the store and the rail's `pane_drive`, build
  `PaneOverlayInputs`, `compose`. Empty → drop the entity. Non-empty → create the entity when there is
  none **or the visible lane changed** (one entity per shown lane; ids and focus handles are per
  entity), else `set_spec` (notifies only when the spec changed).
- **Focus** is decided by one rule: the *focus key* is `(lane, transfer phase, cancel shown)` of the
  spec's transfer, or `None`. When it changes, and only then: if the keyboard currently sits on the
  overlay or on that lane's pane (or the transfer is newly shown), call
  `take_keyboard(&self.keyboard_owner(cx))`. Never a direct focus: the owner order is diff view, then
  board, then the overlay's transfer (cancel handle, else root), then the pane. So a transfer ending
  while a banner keeps the entity alive gives the keyboard back to the pane, the diff view keeps it
  while it covers the stage, and the help's "previous" handle is re-pointed (`take_keyboard` keeps
  respecting the help and open dialogs).
- Called from `refresh` on every run, at a fixed place: compute `now`, assign `self.visible`, call
  `sync_pane_overlay`, then the existing `if now changed { take_keyboard(keyboard_owner()) }`. Also from
  `show_view`, `open_diff`/`close_diff`, the store observer, `RailEvent::Drive`, and a visible pane's
  `Status`. `server_exited` and `shutdown` have no window: they just set `pane_overlays = None` (the
  entity and its ticker go; the stage shows the error, nothing to focus).
- The focus rule reads `was_on_overlay = root_focus.contains_focused(window, cx)` on the **old**
  entity before composing (after a drop nothing can answer); `contains_focused` reads the last frame's
  dispatch tree, so it covers a Cancel that was just removed. "That lane's pane" is
  `pane.focus_handle().is_focused(window)`.
- `pane_for` tells the store `mounted(key, true, status)`; eviction and `shutdown` tell it
  `mounted(key, false, …)`.
- `keyboard_owner()`: when the overlay shows a transfer, its focus handle (cancel or root) wins over
  the pane's.
- Render: the stage pane div gains `.children(self.pane_overlays.as_ref().map(|(o, _)|
  o.clone().cached(pane_overlays::cached_style())))` after the cached pane. With `None` this is no
  child at all.
- `#[cfg(any(test, feature = "screenshot"))] pub fn pane_overlays(&self) ->
  Option<&Entity<PaneOverlays>>`; `#[cfg(test)] renders: u64` on the shell (bumped in its render) for
  the non-vacuity checks.

### 9. App: the view (`gpui/app/src/focus/pane_overlays.rs`, new)

```rust
pub enum PaneOverlaysEvent { Drive(DriveBannerAction), UpdateNow(CliKind), DismissPrompt,
    RestartNow, DismissRestart, CancelTransfer }
pub struct PaneOverlays {
    lane: String,            // the visible lane key (ids)
    spec: PaneOverlaySpec,
    clock: Arc<dyn Clock>,   // the store's clock: `transfer_overlay_view(e, clock.now_ms())`
    root_focus: FocusHandle,
    cancel_focus: FocusHandle,
    ticker: Option<Task<()>>,  // only while spec.transfer is importing
    #[cfg(test)] renders: u64,
}
pub fn cached_style() -> StyleRefinement;  // absolute, top 0, left 0, size_full
```

The shell subscribes and turns events into store / rail calls (`Drive` → the rail's
`drive_action(resolved, worktree, a.menu_item(), driver)`, made `pub(crate)`; `UpdateNow(cli)` →
`backend.ui_stub(UiStub::AgentUpdate(cli))`; the rest → store).

Layout: a full-size, non-occluding column container (no listeners, so the terminal under it keeps
its clicks, wheel and hover), children in paint order:
1. **Drive banner** (`ids::pane_drive_banner(lane)`, `Role::Status`, `.occlude()`): full width,
   flex-wrap row, the §"What React does" style; text (`ids::pane_drive_text`), buttons
   (`ids::pane_drive_button(lane, action.id())`, `Role::Button`, disabled ones without a click
   handler, at 0.45 opacity, with a `Tooltip` of their title), the pending row (lead, mono summary,
   more) and the note row.
2. **Update hint** (`ids::pane_update_hint(lane)`, `Role::Status`, `.occlude()`): centred, 8px under
   the top edge or under the banner (a flex column with `gap(8)` — departure: React fixes it at 44px),
   buttons `ids::pane_hint_button(lane, "update" | "restart" | "dismiss")`, the dismiss with
   `aria_label("Dismiss")`.
3. **Transfer overlay** (`ids::pane_transfer(lane)`, `Role::Status`, `track_focus(root_focus)`,
   `.occlude()`, absolute inset 0): backdrop `bg0` 82 % over transparent, or opaque `bg0` when
   `pane_down`; `crate::spinner::spinner(ids::pane_transfer_spinner(lane), 22., accent, cx)` with
   `aria_label(spinner_label)`; title 13px; progress 13px; details 12px `tx3`, max width 420; the
   Cancel button (`ids::pane_transfer_cancel(lane)`, `Role::Button`, `track_focus(cancel_focus)`,
   secondary style `tx2` on transparent with a `line` border, hover `bg1`; disabled → no handler,
   0.45 opacity). A keyboard Enter/Space on the focused Cancel clicks it (GPUI's
   `ClickEvent::Keyboard`), so no new binding is needed.
- `test_text` on every text node; `test_support()` on every id'd node.
- The ticker: while `spec.transfer` is importing, one task that sleeps 1 s and `cx.notify()`s itself,
  in a loop; replaced on `set_spec` only when tickingness changes; dropped otherwise.

### 10. Layers and dialogs

`layers.rs` doc gains: the pane overlays are absolute children of the stage pane, painted after the
cached pane (React's z-12 / z-15 inside `.pane`); they are not deferred, so every dialog (`10 + n`),
popup, `MODAL` and `TOAST` paints above them. No constant changes. No flow here opens a dialog.

### 11. The zero-work proof (tests, binding)

In `focus/tests/pane_overlays.rs` (new) on the existing rig (`open(cx, "normal")`, `push_output`,
`catch_up`, `frame`):

Counters are **per entity** (`#[cfg(test)] renders` on the overlay view and the shell, `reads()` on
the store, a status-event count on the shell), never process-global statics: tests run in parallel
threads. Every "batch" below is `push_output` + `catch_up` + `frame()`, so the per-frame path runs.

1. **hidden_overlays_add_nothing_per_batch**: on `main` (not driven, no marks, no transfer): the
   shell's `pane_overlays()` is `None`; sample the store's `reads()`, the shell's `renders`, the pane's
   `renders()` and a `PaneObserver` batch count; 50 batches; then `pane_overlays()` is still `None`,
   `reads()` unchanged, no `Status` event, and — **non-vacuity** — the pane's renders, the shell's
   renders and the observed batches each rose by at least 50 (the shell re-renders per pane frame, so
   its render, the only place an overlay could add work, really ran).
2. **the_eager_kicker_is_unchanged_with_overlays_hidden** (`#[cfg(windows)]`, as the existing eager
   test: `outputs()` exists only there): one `eager.outputs()` per changed batch, exactly as today.
3. **a_shown_overlay_never_re_renders_per_batch**: on `alpha` (driven): the drive banner is mounted;
   50 batches; the overlay's `renders` and the store's `reads()` don't move while the shell's and the
   pane's renders rise by at least 50 (the cached overlay is reused and the pump path is unchanged; on
   Windows the eager kicks still equal the batches).
4. **frames_without_output_touch_nothing**: 10 `frame()`s on either lane → no overlay render, no
   store read.
5. **status_events_fire_only_on_a_change**: a run of batches emits no `Status`; ending the stream
   emits exactly one.

### 12. Other tests

- Model: ports of `drive.test.ts` `paneDrive` + `driveBannerView`; `transferPhase.test.ts`
  `transferReducer`, `transferReducer: switch`, `transfer helpers` (labels, elapsed, cancel, blocks
  input, toasts), the controller's `sameVisibleEntry` filter; `agentUpdates.test.ts` `pane copy` and
  `pendingRestartAction`; `compose` rules (each React condition, the departures); the `PaneStatus`
  mapping is exhaustive (terminal crate, over `ALL_STATUSES`).
- App store (`pane_overlay_store.rs` tests on a `TestAppContext` + mock): a transfer walks importing →
  restarting → done with the success toast and `transfer_settled` logged; cancel → `Transfer
  cancelled.`; a failure toasts the error; a second begin toasts the mode's in-flight message
  (transfer and switch texts); the backstop fires after `RESTARTING_BACKSTOP` with its message; a prompt
  mark survives `Attaching` and drops when the pane is neither running nor attaching;
  a restart mark set while mounted restarts at once, one set before mount becomes a notice.
- Focus (rig): a transfer that ends while the drive banner stays gives the keyboard back to the pane;
  a transfer starting while the diff view is open leaves the keyboard on the diff view; a transfer
  on a hidden lane takes the keyboard when that lane is shown; a hidden pane's status change never
  touches the visible lane's marks.
- Shell/view (rig): the banner shows on `alpha` with the deciding copy and both rows; Take over calls
  `drive_take_over` and toasts; Resume shows only when paused; the hint shows and its buttons work; a
  transfer on `main` covers the pane, takes the keyboard (the terminal stops receiving keys), Cancel by
  click and by Enter; the keyboard returns to the pane when it ends; Ctrl+1..9 still work over it (no
  trap); a transfer on a hidden lane shows when that lane is selected; the transfer hides the banner.

### 13. Screenshots

`cli.rs` `DemoSurface::Overlay` (`overlay`), variants: `drive`, `drive-deciding`, `drive-paused`,
`drive-escalated`, `update-prompt`, `update-restart`, `transfer`, `transfer-restarting`, `switching`,
`stack` (drive banner + prompt hint). The took-over note rides on `drive-paused` (its view gets
`forced_from: "charlie"` through `update_drive`), so no eleventh variant. `demo.rs` seeds through mock
hooks (`set_session`, `set_drive_session`, `update_drive`, `drive_pause`, the drive fixture,
`agent_update_prompt`, `agent_update_restart`, `set_transfer_script`, `delay`) and acts
through the rail and the store (select the lane, begin). 10 demos × dark and light = 20 PNGs under
`gpui/results/screens/overlay-<variant>-<theme>.png`, each looked at and checked against the React
look. Parity notes in `plans/0097-gpui-pane-overlays/parity.md`.

### 14. The `run_root` fix (separate commit)

- `gpui/app/src/focus/drive.rs`: `fn run_root(t: TerminalsChoice) -> PathBuf` — `IsolatedPatched` →
  `std::env::temp_dir().join(keitora_terminal::isolated::PERF_DIR)` (every isolated run's home lives
  there), `Mock` → `scratch_root()`. The report's `run_root` and `write_report`'s scrubber use it
  (`write_report` takes the root).
- `gpui/perf/src/main.rs` `scrubbers`: add the isolated perf root (`[Scrubber; 3]`), since the run
  logs carry the app's raw stdout with isolated paths.
- Tests: `run_root` per choice; a path under an isolated home scrubs to `<run-root>`; the harness's
  scrubbers cover the perf root.
- Commit: `fix(gpui-perf): point the report's run root and scrubbers at the isolated server root`.

## Implementation decisions (singletonized)

Everything below closes a choice an implementer would otherwise have to make. Where it conflicts with
an earlier section, this section wins.

### Model

- `pane_drive`: `driver = s.driven_by.or(a.driven_by)` (non-empty), else `None`. `first_pending` is
  `v.pending.first()`. `escalated_reason` is `Some` only when `s.state == Waiting`, `!s.brokered` and
  the reason is non-empty.
- `drive_banner_view`: `escalated` is `escalated_reason.is_some_and(|r| !r.is_empty())`; the same
  test picks the escalated text.
- `transfer_reduce` mutates in place; `changed` is true exactly when the map was written. `finish`
  removes the entry, then pushes `Toast`, `Settle`, `Report` in that order. `SpawnSettled(Ok)` after
  `Done` pushes `InjectHandoff` after the three.
- Toast `diagnostics`: React's `codexDiagnostics` (transfer to Codex) for failures and backstops; for a
  successful spawn, `true` when the result is `Fresh` or `Imported`; never for a switch.
- `transfer_overlay_view`: `spinner_label` is `Switching` for every switch entry, else `Transferring`.
  The switch's "awaiting outcome" title applies while `mode == Switch && result.is_none()`; importing
  is `phase == Importing` (a transfer); everything else is `Starting {CliTitle}…`. The cancel label is
  `Cancelling…` while `cancelling`, else `Cancel`; enabled is `can_cancel`. Details are only for
  importing.
- `compose`: `transfer` = the entry (cloned). With a transfer, `drive` and `hint` are `None`. Else
  `drive` = `drive_banner_view` when `status == Running`; `hint` = `Prompt(cli)` when prompted and
  running, else `Restart { cli, version }` when `pending_restart_action(true, before_mount, status,
  false) == Notice`. `pane_down = status != Running` (only read with a transfer).

### Backend and mock

- `transfer_worktree`/`switch_worktree_cli` in the mock: `let gate = self.gate(action)`; the future
  awaits the gate (delay, `fail_next`), then registers under the lock (refusing an in-flight key), then
  awaits the oneshot receiver; a cancelled sender maps to `BackendError::Failed("the transfer was
  dropped")`.
- Script stepping: each registered transfer holds `wait` (steps left before its next item) and `at`
  (next item index). A step decrements `wait`; at zero it emits item `at` (setting `wait` to the next
  item's count, or to the end's count of 2) or delivers the end. The default scripts' end waits are: 2
  for Claude→Codex, 8 for Codex→Claude, 2 for a switch.
- The mock's `State` gains `transfers: BTreeMap<String, MockTransfer>` (key `transfer_key`) and
  `next_script: Option<TransferScript>`.

### App

- `PaneOverlayStore` public API (all take `&mut Context<Self>` unless noted):
  `init(backend, clock, cx) -> Entity<_>`, `store(cx)`, `store_opt(cx) -> Option<Entity<_>>`,
  `begin(resolved, worktree, to, mode)`, `cancel(key)`, `mounted(key, on, status)`,
  `status(key, status)`, `dismiss_prompt(key)`, `restart_now(key)` (take the mark, then
  `session_restart(…, false)`), `take_restart(key) -> bool`; reads (`&self`, each bumping the test
  `reads` counter): `transfer(key) -> Option<&TransferEntry>`, `prompted(key) -> Option<CliKind>`,
  `restart_mark(key) -> Option<(CliKind, bool)>`, `version(cli) -> Option<&str>`, `clock()`.
- Shell event map (`PaneOverlaysEvent`): `Drive(a)` → `rail.drive_action(resolved, worktree,
  a.menu_item(), driver)` with `driver` from the current spec's drive (React's fallback `the driver`
  when absent); `UpdateNow(cli)` → `backend.ui_stub(UiStub::AgentUpdate(cli))`; `DismissPrompt` →
  `dismiss_prompt`; `RestartNow` → `restart_now`; `DismissRestart` → `take_restart`;
  `CancelTransfer` → `cancel`.
- Colours (`crate::theme::mix(a, p, b)` = `color-mix(a p%, b)`): banner bg `mix(accent2, 14, bg2)`,
  border-bottom `mix(accent2, 40, line)`; deciding/escalated bg `mix(waiting, 14, bg2)`, border
  `mix(waiting, 55, line)`; hint bg `bg2`, border `mix(accent, 50, line)`, shadow
  `0 2px 8px rgba(0,0,0,.35)`; transfer backdrop `mix(bg0, 82, TRANSPARENT)` (the pane overlay's), opaque
  `bg0` when `pane_down`. The pending summary uses `MONO_FONT`.
- Buttons: `banners.rs`'s `Button` and `tip` become `pub(crate)` and are reused (padding 2px 8px is
  set with a new `Button::padding_x(px)`; React's drive/hint buttons use 8px, the banners' 10px;
  disabled opacity 0.45). The transfer Cancel is its own element (it tracks a focus handle).
- Ids (`ids.rs`, `id_fns!` with the lane key): `pane_drive_banner(lane) => "pane-drive"`,
  `pane_drive_text(lane) => "pane-drive-text"`, `pane_drive_pending(lane) => "pane-drive-pending"`,
  `pane_drive_note(lane) => "pane-drive-note"`, `pane_drive_button(lane, action) => "pane-drive-btn"`,
  `pane_update_hint(lane) => "pane-hint"`, `pane_hint_button(lane, which) => "pane-hint-btn"`,
  `pane_transfer(lane) => "pane-transfer"`, `pane_transfer_spinner(lane) => "pane-transfer-spinner"`,
  `pane_transfer_cancel(lane) => "pane-transfer-cancel"`, `pane_overlays(lane) => "pane-overlays"` (the
  container).
- `focus/tests/pane_overlays.rs` is registered next to the other focus test modules in
  `focus/tests.rs`; helpers it needs (a status-event count, the shell's `renders`) are
  `#[cfg(test)]` accessors.

## Departures (recorded in `parity.md`)

1. The drive banner hides while the pane is not running (React draws it under the status overlay,
   dimmed and inert): GPUI's overlay layer sits above the pane's own status overlay.
2. The transfer overlay's backdrop goes opaque over a non-running pane, instead of React hiding the
   pane's status overlay (that would need a per-render check in the pane).
3. The hint flows under the banner (a column with an 8px gap) instead of React's fixed `top: 44px`.
4. Transfer toasts have tones (success / info / error); React has one kind. No Copy diagnostics yet.
5. "Restart" (transfer restart, update restart) is `Backend::session_restart`; the Scratch pane itself
   is not relaunched.
6. Transfers and switches start unconfirmed (no transcript preview, no switch confirm) until the
   real-flow task.
7. Banner and hint buttons have ids and roles but no tab stops (as the app banners); the transfer
   overlay's Cancel is keyboard reachable (it takes focus).
8. On the mock, the elapsed line steps with the mock clock's ticks (2.5 s), not every second.
9. The in-flight refusal toast is `Info` (React: one plain kind).
10. Two registered projects sharing one resolved name share overlay state (keys are resolved names,
    as the daemon namespaces sessions).
11. `?` typed while the transfer overlay holds the keyboard opens the help (the overlay is not a
    `Terminal` or `Input` context); harmless, and the help hands the keyboard back.
12. React refocuses the overlay on every phase change; here a phase change moves the keyboard only when
    it sits on the overlay or that lane's pane (or the transfer is newly shown), so a user typing in
    the rail or a dialog keeps it.
13. `blocks_input` is ported and tested but unused: the overlay takes the keyboard in every phase. Kept
    for the real-flow task's input gating.

## Dependencies

- gpui-poc at `0babe104`: #96 banners (`updates.rs`, `banners.rs`, `layers.rs`, `app_overlays.rs`,
  the script driver), #98 keymap (no new rows: nothing here needs a chord), #92 dialogs (none
  opened), #118 isolated perf (the `run_root` fix).

## Risks

- **Per-frame cost when shown**: the cached overlay is replayed each frame the shell redraws; the
  transfer spinner animates (requests frames) — React's spinner does too, and `reduce_motion` stops it.
- **Focus churn**: refresh, store notify and status events all call `sync_pane_overlay`; focus moves
  only on a transfer appearing or changing phase / cancel presence, never on drive or hint changes.
- **Rail tests without the global store**: covered by the `store_opt` fallback.
- **Signature change** of `transfer_worktree` / `switch_worktree_cli`: the rail, the mock, the real
  backend and `mock_tests.rs:627-628` (contract tests don't call them).
- **Spinner while shown**: its animation dirties the overlay every frame, which re-renders the shell
  and the rail's root every frame during a transfer (React's spinner animates too).

## Perf

Hidden overlays are proven zero-work by §11. The gated UI hop (`focus-typing-mock`: frame read →
painted p50, key → painted p50) is measured once on a quiet machine if the harness starts within a few
minutes (`pwsh scripts/gpui-perf.ps1 --only focus-typing-mock`, never `--update-baselines`); the
isolated-patched typing suite only through `--live isolated-patched`, with
`scripts/gpui-live-snapshot.ps1` before and after. Otherwise: perf deferred to the orchestrator's quiet
pass.

## Complexity

**Large** (model, backend, mock, real, app store, shell, view, demos; ~20 files). Fracture is skipped:
the plan stays one document, singletonized in place.

## Open questions — settled in refine cycle 1

1. `PaneStatus`: a model mirror with `From<Status>` in the terminal crate (§3).
2. `RailEvent::Drive` stays apart from `Focus` (§7).
3. The store owns the mounted set (§6); the shell reports mounts and unmounts.
4. Ids: `pane_drive_banner`, `pane_drive_text`, `pane_drive_button`, `pane_update_hint`,
   `pane_hint_button`, `pane_transfer`, `pane_transfer_spinner`, `pane_transfer_cancel` (distinct from
   the existing `pane_overlay`). Roles: `Role::Status` and `Role::Button` exist (accesskit 0.24 via
   `gpui::Role`); `.role()`/`.aria_label()` need an `.id` first.

## Refinement history

### Cycle 1 (automated: Sonnet fact-check + Opus adversarial review)

| # | Finding | Source | Resolution |
|---|---|---|---|
| F1 | `pane_request` has no window; `PaneRequest` has no lane, so a hidden pane's status could act on the visible lane's marks | both | lane-capturing `subscribe_in`; `Held.resolved` (§8) |
| F2 | keyboard lost when a transfer ends but the banner keeps the entity | review | one focus rule via `keyboard_owner` on focus-key change (§8) |
| F3 | a restart mark on a mounted running pane never acted on | review | resolve marks on insert (§6) |
| F4 | the transfer overlay could steal focus from the diff view; refresh ordering | review | always `take_keyboard(keyboard_owner())`; sync before the visible-change move (§8) |
| F5 | entity reuse across lanes unspecified | review | recreate on lane change (§8) |
| F6 | global counters race; no frame per batch; vacuous; eager test Windows-only | both | per-entity counters, frame per batch, non-vacuity asserts, `cfg(windows)` (§11) |
| F7 | mock driver wake; `mock_tests.rs:627-628` would hang | both | `st.wake`; that test drives with `step_scripts` (§5) |
| F8 | a hanging script keeps the driver stepping | review | not counted once its steps are out; dropped receivers unregister (§5) |
| F9 | the CLI lives on the worktree record, not sessions | both | persist on worktree + activity, emit `WorktreesChanged` (§5) |
| F10 | two in-flight refusal texts | both | `already_in_flight_message(mode)` (§2) |
| F11 | the prompt hint survives `Attaching` and is cleared at the next spawn | fact-check | §6 status rule; restarts drop the mark |
| F12 | wire field names are camelCase | fact-check | serde camelCase fields (§2) |
| F13 | escalated/took-over demos unseedable | fact-check | `set_drive_session`, `update_drive` hooks (§5) |
| F14 | `snap.drives` is a `Vec` per resolved name; `StageLane.project` is the registry key | fact-check | find by `driven`; `StageLane.resolved` (§7) |
| F15 | `pane_overlay` id/name clash | fact-check | `pane_overlays` field/accessor, distinct ids |
| F16 | an empty escalated reason | fact-check | treated as none (§1) |
| F17 | wall-clock elapsed makes screenshots and tests random | review | rail `Clock` (§6), departure 8 |
| F18 | `Fresh` as success; the refusal's tone | review | `Fresh` → Info; departure 9 |
| F19 | add `jsonl` now to avoid a second signature change | review | §5 |
| F20 | `RailEvent::Drive` placement and Ctrl-press syncs | review | before the early return; ungated, documented (§7) |
| F21 | resolved-name collisions, `?` over the overlay, spinner cost | review | departures 10–11, Risks |
| F22 | the model can't depend on the terminal crate | self | `From<Status>` lives in the terminal crate (§3) |

### Cycle 2 (automated: Opus verification of cycle 1)

No blockers. Every F1–F22 resolution was checked against the code; F1 (`pane_for` only from
`refresh`), `observe_in`, `contains_focused`, the shell as window root (so the ≥ 50 shell-render
check is real) and the camelCase wire were confirmed.

| # | Finding | Resolution |
|---|---|---|
| V1 | `server_exited`/`shutdown` have no window | they drop `pane_overlays` without a focus move (§8) |
| V2 | where the sync sits inside `refresh` | after `self.visible` is assigned, before the move (§8) |
| V3 | focus must be read before the entity is dropped | `was_on_overlay` from the old entity (§8) |
| V4 | the pane's first `Status` fires before the subscription; `status()` is test-only | `mounted(…, Attaching)` seeded by the shell (§6) |
| V5 | marks for unmounted keys; per-mount `markedBeforeMount` | marks wait without a status; remount sets `before_mount` (§6) |
| V6 | clock plumbing in `main.rs` and the rigs | `Arc::clone` before the move; `Rig` keeps it (§6) |
| V7 | the view has no clock | `PaneOverlays.clock` (§9) |
| V8 | one missed `pane_overlay` rename | fixed (§8) |
| V9 | store keys vs registry lane keys | spelled out (§6) |
| V10 | the `mock_tests.rs` "only recorded" test asserts no change | the two calls leave it, get their own tests (§5) |
| V11 | `sampler_ready` reads `scripts_active` | `perf_active()` (§5) |
| V12 | `paused` precedence | the activity row's flag wins when present (§1) |
| V13 | React section vs §6 on attaching | reworded |
| V14 | refocus only when the keyboard is there | departure 12 |
| P1 | the prompt's quiet check | `agent_updates_check(false)` (§6) |
| P2 | `blocks_input` unused | departure 13 |

