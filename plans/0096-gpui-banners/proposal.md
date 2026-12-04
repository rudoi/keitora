# 0096 — GPUI port: app banners and overlays

## Goal

Give the GPUI app (`gpui/app`) the React app's app-level banners and overlays, at parity:

- the **app update banner** (`UpdateBanner.tsx`)
- the **agent update banner** (`AgentUpdateBanner.tsx`)
- the **recovery banner** (`RecoveryBanner.tsx`)
- the **perf overlay** (`PerfOverlay.tsx`)
- the **keybinding help** (`KeybindingHelp.tsx`)

All of it runs on the mock backend (ADR 0001, P5). It builds on the toast layer from the toasts task
(`gpui/app/src/toast.rs`) for every toast these surfaces raise. It leaves clear seams for the
self-updater, the full keymap, the app shell's close guard and the dialog framework. Today the rail's
`perf` and `shortcuts` footer buttons are recorded `UiStub`s (`gpui/app/src/rail.rs:1036-1044`,
`UiStub::TogglePerf` / `UiStub::OpenShortcuts` in `gpui/backend/src/backend.rs:139-140`), and the app
has no banners at all.

**How to read this document.** "What React does" is the parity target. "Technical design" is the
contract: file names, type names, signatures, strings and numbers there are decisions, not
suggestions. Strings in `code` are exact, including the Unicode ellipsis `…` (U+2026), the em dash
`—` (U+2014), the en dash `–` (U+2013) and the minus `−` (U+2212). `{x}` is an interpolation.

## What React does (the parity target)

### Placement and layering

`App.tsx:1462-1620` mounts, in order: `TopBar`, then `RecoveryBanner`, `UpdateBanner` and
`AgentUpdateBanner` as **in-flow strips** under the title chrome (they push the body down), then
`.body` (rail + stage). Inside `.body`, `PerfOverlay` floats over the stage at `z-index: 50`. Outside
`.body`, `KeybindingHelp` is a full-window backdrop at `--z-modal` (1500). The layer scale is in
`App.css:30-37` and `src/lib/layers.ts`:

| Layer | React | Notes |
|---|---|---|
| in-pane overlays, rail drop line | ≤ 15 | pane overlays are the pane-overlays task |
| app chrome: DiffView, perf overlay, font HUD | 40–100 | perf overlay is 50 |
| Radix menus | 50 | |
| `--z-modal` | 1500 | every dialog, drawer **and the shortcut cheatsheet** |
| `--z-switch` | 2000 | project-switch blocker |
| `--z-toast` | 2500 | above dialogs |
| `--z-quit` | 3000 | quit confirmation, topmost |

### App update banner (`UpdateBanner.tsx`, `lib/updates.ts`, `UpdatesProvider.tsx`)

- **State:** `UpdatesState` (`status`, `phase`, `progress`, `checking`, `installing`, `error`,
  `dismissedVersion`, `currentVersion`) reduced by `updatesReducer` from the `update_status` seed plus
  `updater://status` and `updater://progress` events. A seed never overwrites fresher event state.
- **Shows** when `status.type == "available"` and that version isn't dismissed (`bannerOf`).
- **Text:** `Keitora {v} is available. Your sessions keep running.`; after a failed install
  `Update failed: {error}`, with the error tone.
- **Buttons:** `Release notes` (opens `release_url`; failure toasts `Could not open release notes: …`),
  then the primary install button, labelled by `installLabel`: `Install & restart` / `Downloading…` /
  `Downloading {pct}%…` / `Downloading {bytes}…` / `Restarting…` / `Retry`. It shows a spinner and is
  disabled while busy. `Dismiss` shows only when not busy.
- **Dismissal:** per version, for the session. A manual check that finds an available version clears
  the dismissal.
- **Install:** download, then apply (`installUpdate`). One install at a time (`installingRef`). A
  failure lands in `error`. In Tauri, apply installs and relaunches the process.
- **Toasts:** the provider toasts `toastFor(event)` for every status event; only manual checks produce
  one, and manual checks come from settings, not the banner.
- **Style:** `.update-banner` (`App.css:1469-1515`): flex, items centred, gap 8, `padding: 6px 16px`,
  12 px `tx-1`, background `accent` at 14 %, bottom border `accent` at 40 %. Error tone: `urgent` at
  15 % / 40 %. The text span is `flex: 1; min-width: 0` (buttons sit at the right). `.update-banner-btn`:
  inline-flex, gap 5, 11.5 px weight 600, `2px 10px`, radius 6, 1 px `line` border, `tx-1` text,
  hover background `tx-1` at 10 %, disabled opacity 0.7. Primary has an `accent` border (`urgent` in
  error tone). The busy spinner is 11 px.
- **ARIA:** `role=alert` in error tone, else `status`, `aria-live=polite`.

### Agent update banner (`AgentUpdateBanner.tsx`, `lib/agentUpdates.ts`, `AgentUpdatesProvider.tsx`)

- **Hidden entirely while the app update banner shows** (`bannerOf(keitoraUpdate) !== null`).
- **State:** `AgentUpdatesSnapshot` from `agent_updates_status` plus `agent-updates://status`, this
  run's `later` map (CLI → version put off), the latest `runResult` (`agent-updates://run`, with a
  `seq`), and `outcomeDismissed` (reset to `false` on every run event).
- **Rows:**
  - First, an **outcome row** while `runResult.outcome.type == "updated"` and not dismissed:
    `runOutcomeCopy` text (`{Cli} updated to {to} — running sessions keep the old version until
    restarted`), with `restart {cli} sessions` (primary) and `dismiss`. `{cli}` is the wire id
    (`claude`, `codex`, `antigravity`), `{Cli}` the title (`Claude`, `Codex`, `Antigravity`).
  - Then one row per CLI from `bannerRows`, in provider order (claude, codex, antigravity):
    `{Cli} {latest} is available (you have {installed})`. When the `available` state has no `command`,
    the row adds, inside the text span, a guidance note (`Run this in your own terminal:`, or
    `Keitora couldn't tell how {Cli} was installed. Run this in your own terminal:` when `install_kind`
    is `unknown` or absent), the `guidance` command in a code chip, and a copy icon button titled
    `Copy the command`. Copy toasts `Copied` or `Could not copy: {e}`.
- **Row buttons:**
  - `update` (primary) opens the AgentUpdate dialog. Disabled with a tooltip from
    `updateDisabledReason`: `Keitora can't update this {Cli} install itself` (no command), else
    `Wait for session recovery to finish` (recovery not `Healthy`). Enabled, its tooltip is
    `Update {Cli} in a terminal pane`.
  - `skip this version` calls `agent_update_skip(cli, latest)`, the reply replacing the snapshot
    (failure toasts `Could not skip: {e}`).
  - `later` sets `later[cli] = latest` (only while that CLI's state is `available`); the row hides
    until a newer `latest` appears.
- **Restart sessions:** sets `outcomeDismissed`, calls `agent_update_restart(cli)` and toasts
  `No {cli} sessions to restart` or `Restarting {n} {cli} session` / `…sessions` (plural when
  `n != 1`); failure toasts `Could not restart: {e}`. The Tauri command **never restarts anything
  itself**: it emits `agent-updates://restart` with the stopped plus live sessions of that CLI across
  every project and returns those keys; the panes restart themselves on that event
  (`src-tauri/src/agent_updates/commands.rs:136-148`, `mod.rs:572-595`).
- **Style:** same strip as the update banner (info tone). Disabled buttons in an agent row at
  opacity 0.45 (not 0.7). Guidance: inline-flex, gap 6, margin-left 10, `tx-2`. Code chip: mono
  11 px, `1px 6px`, radius 4, background `tx-1` at 8 %, `tx-1` text. Copy button: 11 px copy icon,
  padding 3, radius 4, `tx-2`, hover `tx-1` on `tx-1` at 10 % (`App.css:1516-1547`).

### Recovery banner (`RecoveryBanner.tsx`, `lib/recovery.ts`)

- **State:** `RecoveryInfo` (`daemon_recovery` plus `daemon://recovery`). The GPUI rail store already
  holds it (`gpui/app/src/store.rs:110,172,839`, `DaemonRecovery` in `gpui/model/src/types.rs:448`),
  and the mock already drives a Restarting → Resuming → Healthy cycle (`gpui/backend/src/mock.rs:641,
  968-1032`), with `reason` and `reason_code` cleared to `None` when a restart starts
  (`mock.rs:642-643`). Paused, AwaitHeadroom, Down and Reconciling are left alone by the tick
  (`mock.rs:1032`, `_ => false`).
- **Shows** (`bannerVisible`, `recovery.ts:69-72`): never when `reason_code == "herdr_not_found"`;
  otherwise while the phase isn't `Healthy`, or any queue item is `suspended`.
- **Content, in order:**
  - a 12 px spinner in Restarting, Reconciling and Resuming
  - the `reason` text (`{info.reason}`; a `null` reason renders nothing), `flex: 1`
  - `{resumed + failed} / {total}` while Resuming (`bannerCount`), `tx-2`, tabular numbers
  - when `can_resume_now`, a button labelled by `bannerResumeLabel`: `Resume now (ignore memory
    check)` when `reason_code == "headroom_cap"` or the phase is AwaitHeadroom, else `Resume all`
    when Healthy, else `Resume now`. It calls `recovery_resume_now`; a failure toasts
    `Resume failed: {e}`.
- **Style** (`App.css:1422-1467`): same strip geometry, `warn` at 15 % background and 40 % bottom
  border; button `2px 10px`, 11.5 px/600, radius 6, 1 px `warn` border, `tx-1`, hover `warn` at 25 %.
  Paused: solid `warn` background, `on-accent` text, weight 650; buttons bordered and lettered in
  `on-accent`, hover `on-accent` at 20 %. `role=alert` when Paused.
- **Order:** the recovery strip comes first, then update, then agent update.

### Perf overlay (`PerfOverlay.tsx`, `lib/perf.ts`, `lib/usePerfSnapshot.ts`, `lib/perfLease.ts`)

- **Toggle:** the rail's `perf` button (`aria-pressed` while open) and `Cmd/Ctrl+Shift+P`
  (`perf.toggle`, a **global** chord that bypasses the terminal). It is mounted only while open, so
  sort and expansion reset on close. A worktree click does not close it.
- **Data:** a backend sampling **lease**. Subscribe on open, renew (subscribe again) every 4 s (the
  backend lease is 10 s, `src-tauri/src/perf/mod.rs:48`), release on close. `perfLease.ts` serialises
  the lease calls in one module-level chain whose failures are swallowed, so a release never
  overtakes the next open's subscribe. `usePerfSnapshot` reads `perf_snapshot` once on mount and again
  on every payload-less `perf://snapshot`. The backend samples every 2 s (5 s with low headroom), the
  first sample 1 s after start; a release stops the sampler at once and clears the cached snapshot
  (`perf/mod.rs:42-50,206-290`). `PerfSnapshot { at_ms, machine, rows }`. Rows are `project |
  worktree | keitora | herdr | other`, keyed `project:{p}`, `worktree:{p}/{w}`, `keitora`, `herdr`,
  `other`, with CPU, memory, disk read/write, process counts, a 150-sample history and the top
  processes.
- **View:**
  - **Header:** an activity icon (14 px, `accent-2`), `Performance` (13 px/650 `tx-1`), and a close
    button (✕ icon 14 px in a 22×22 box, radius 6, `tx-3`, hover `tx-1` on `bg-3`, label `Close`).
    Then the machine stats (11 px, column gap 14, wrap): `CPU {formatCpu}`; `Mem {used}` + dim
    ` / {total}`; `Disk ↓ {read} ↑ {write}` (rates); and, pushed right, `Attributed {n}%` (rounded)
    when `attributedShare` is not null, titled `Share of CPU attributed to a known owner (not
    Other)`. Labels 10 px `tx-3`, values `tx-1`.
  - **Body:** `Sampling…` (`tx-3`, padding `18px 12px`) until there is a snapshot. Then a table with
    the columns `Name`, `CPU`, `Mem`, `IO` (header buttons 10.5 px/650 uppercase, 1 px tracking,
    `tx-3`, active or hovered `tx-1`; the active one carries `▲` (asc) or `▼` (desc) in
    `accent-text` at 7 px; CPU, Mem and IO headers right-aligned; Name indented 22 px).
    Sorting: the same key flips direction; a new key starts descending, or ascending for Name; the
    default is CPU descending.
  - **Groups:** one per project row, open by default; its chevron (`Collapse {name}` / `Expand
    {name}`) toggles it, and while collapsed the project row shows its worktree count. Worktree rows
    (indent 16) have a chevron (`Show processes for {w}` / `Hide processes for {w}`) and a name button
    titled `Focus {project} / {w}`; a click focuses that Session, switching project when needed
    (`App.tsx:1149-1155`: `railGroups.find((x) => x.resolvedName === project)` then
    `selectLane(g, wt)`; no group → nothing). A resolving worktree shows `resolving…` (10.5 px italic
    `tx-3`). `No sessions running` (italic `tx-3`) when there are no groups.
  - **Processes** (indent 54, 22 px rows, 11 px): `{name}` (mono, `tx-2`) titled `{name} (pid
    {pid})`, the pid (10.5 px `tx-3`), and an `inferred` badge titled `attributed by path, not by
    pane`; `no processes` (italic) when the list is empty.
  - **Pinned rows** last, after a `line` rule with 8 px above and 6 px inside: `Keitora`, `herdr`,
    `Other`, in that order, never sorted, labels weight 600 `tx-2` (`Other` in `tx-3`). Only Other
    has a chevron (`Show top processes` / `Hide top processes`); the others keep a 16 px spacer.
  - **Row titles:** `{n} process` / `{n} processes`, plus `, {m} attributed by path` when
    `inferred_count > 0`.
- **Cells:** CPU and Mem are a 64×18 sparkline (stroke 1.5, `currentColor`: `accent-2` for CPU,
  `accent-text` for Mem; CPU scale floor 5 %, Mem floor 0), the value (right-aligned `tx-1`), and a
  2 px bar under both (track `bg-3`, fill `accent-2` / `accent-text`, width = fraction clamped to
  0..1: CPU `cpu/100`, Mem `mem/total`). Process rows have an empty sparkline slot, 16 px tall, and no
  bar. IO is `formatRate(read + write)`, or `—` when the sum is 0, in `tx-2`, titled `read {rate} ·
  write {rate}`. Worktree values are `tx-2`; process values `tx-3`; pinned values `tx-2`.
- **Scrolling:** the **whole panel** scrolls (`.perf-overlay { overflow: auto }`, `App.css:2429`):
  the title row and machine stats (`.perf-head`) scroll away, and only the column header is sticky
  (`.perf-table thead { position: sticky; top: 0 }`, `App.css:2549-2557`).
- **Style:** absolute at top 12 / right 12, width 560, max `100% - 24px` both ways, `bg-1`, 1 px
  `line`, radius 10, shadow `0 16px 48px rgba(0,0,0,.45)`, 12 px `tx-2`, line height 1.3, tabular
  numbers. Head padding `10px 12px 9px`, gap 6, bottom `line` border. Table padding `0 6px 8px`. Rows
  are a 4-column grid (`minmax(0,1fr) 118 118 64`, column gap 10, padding `0 6px`, radius 6), 28 px
  tall (project rows 32, header 26, process 22), hover `bg-2`; project names 650 `tx-1`. Metric cells
  are a `64px 1fr` grid, column gap 6, rows `18px 2px`, row gap 2. The full CSS is in
  `App.css:2416-2780`.

### Keybinding help (`KeybindingHelp.tsx`)

- **Toggle:** `?` (`help.toggle`, **not** global: typed into a focused terminal or input, it goes
  there) and the rail's `shortcuts` button. It closes on `Esc`, a second `?`, a backdrop click or ✕.
  **React does not move focus into the help:** the focused element keeps focus and the overlay catches
  `Esc` through a window key listener.
- **Content:** sourced from `DEFAULT_BINDINGS`, in **table order**, so it can't drift. Groups `Global`
  then `Board` (an empty group is not drawn). The title is `Keyboard shortcuts` with a `✕` close
  button labelled `Close` (`KeybindingHelp.tsx:52-54`). The nine `worktree.select.N` rows collapse into
  one row, at `worktree.select.1`'s position, whose keys are `<mod>` `1` `–` `9` (three chips and a
  dash) and whose label is `Select worktree (1–9)` (`KeybindingHelp.tsx:58-87`). Non-chord rows are
  listed too: `terminal.scrollUp` (Shift+PageUp), `terminal.scrollDown` (Shift+PageDown),
  `terminal.scrollToLive` (End) (`keybindings.ts:227-254`). Keys are split on `+` into `<kbd>` chips
  with the symbol map `Cmd` → `⌘` on macOS / `Ctrl` elsewhere, `Up`/`Down`/`Left`/`Right` →
  `↑`/`↓`/`←`/`→`, `Plus` → `+`, `Minus` → `−`. The footer reads `Press ? or Esc to close`, with `?`
  and `Esc` as chips.
- **Style:** backdrop `rgba(10,12,16,0.62)` with a 2 px blur, card centred. Card `min(480px, 90vw)`,
  max 80 vh, scrolls, `bg-2`, 1 px `line`, radius 10, shadow `0 16px 48px rgba(0,0,0,.5)`, padding
  `16 18 12`, `tx-1`. Head margin-bottom 10; title 14 px/650; ✕ 13 px `tx-3`, padding `2px 6px`,
  radius 4, hover `tx-1`. Group: margin-bottom 12; label 10.5 px uppercase `tx-3`, 0.06em tracking,
  margin-bottom 4. Rows: padding 4 0; keys column 130 px; label 12.5 px `tx-2`. Chips: gap 3, min
  width 18, 11 px, line height 1.4, `tx-1` on `bg-3`, 1 px `line` border with a 2 px bottom border,
  radius 4, padding `1px 5px`. Footer: `line` top rule, margin-top 4, padding-top 8, 11 px `tx-3`.
  CSS: `App.css:1066-1162`.

### React tests to port

There are no component tests for these surfaces. The pure helpers are tested (counts are `it(` blocks):

| File | Port here, and where | Stays for later |
|---|---|---|
| `lib/updates.test.ts` (27) | `updatesReducer` (10), `bannerOf` (6), after a failed apply (2), `installLabel` (1), `formatProgress` (2), `installUpdate` (3), `toastFor` (2) → `gpui/model/src/updates.rs` | `statusLine` (1): the settings task |
| `lib/agentUpdates.test.ts` (26) | `bannerRows` (5), `updateDisabledReason` (2), `runOutcomeCopy` (3) → `gpui/model/src/agent_updates.rs` | pane copy, key sets, `pendingRestartAction`, `closeInterruptsRun`, `shouldAskToStop`, settings helpers: pane-overlays, settings, flows |
| `lib/recovery.test.ts` (23) | `bannerVisible` (2), `bannerResumeLabel` (1), `bannerCount` (1) → `gpui/model/src/recovery.rs` (`canRestartNow` and `showRailRestart` are already there) | `paneRecoveryState`, `recoveryPaneMessage`, `recoveryItem`: pane-overlays. `restartOutcome`: settings. The subscription test: covered by the banner's GPUI tests |
| `lib/perf.test.ts` (16) | all of it → `gpui/model/src/perf.rs` | — |
| `lib/perfLease.test.ts` (2) | both → `gpui/app/src/perf_lease.rs` tests (ordering behind an earlier release; the chain continues after a failure) | — |
| `lib/keybindings.test.ts` (46) | the `perf.toggle binding` block (2) → `gpui/app/src/focus/tests.rs` (the chord resolves to `TogglePerf` in `FocusShell`; dispatching it toggles the overlay) | everything else: the full keymap task |

Each ported test keeps its TS name in snake case (`it("dismisses the available version only")` →
`fn dismisses_the_available_version_only()`), prefixed by its `describe` when two blocks share a name.

## Scope

**In:**
- Pure models in `keitora-ui-model`: the updates reducer and banner, the agent update banner rows, the
  recovery banner helpers, the perf view model, and the help-row rules, with the tests above ported.
- Backend seam: new `Backend` methods and `Event`s for the updater, agent updates, the recovery
  resume and perf sampling, in **one new block at the end of the trait**, with a scripted `MockBackend`
  implementation, a mock **script driver** for the perf sampler (the mock has no executor of its own),
  mock hooks, and a `recovering` fixture.
- An app-level `UpdatesStore` (the single owner of updater state), and a banner stack in the shell
  (recovery, update, agent update) that observes it, with every button wired. Release notes open
  through the existing `LinkOpeners`, drained the way the pane drains them. Guidance is copied to the
  clipboard. Toasts go through `toast::show` / `toast::failure`.
- An app-level serial perf lease, and the perf overlay over it with sorting, collapse and expansion,
  sparklines, and focus-on-click.
- The keybinding help modal over a `help_rows()` provider fed by a **provisional** binding table of
  what the GPUI app handles today (the full keymap task replaces or owns it).
- A shared paint-layer module (`layers.rs`) for our own overlays, documenting gpui-component's real
  priorities.
- Replacing the rail's `TogglePerf` / `OpenShortcuts` stubs with real toggles. The perf button shows
  its pressed state.
- Headless GPUI tests, one `--demo <surface>:<variant>` screenshot flag (dark and light), a parity
  file, render-count tests and a perf check.

**Out (each with its seam):**
- **The self-updater:** the manifest, download, minisign verification, install and relaunch. This task
  defines the trait surface the banner drives, the `UpdatesStore`, the `quit_for_update` seam and a
  scripted mock. The self-updater task implements the methods for real and fills the quit seam.
- **The full keymap:** every binding in `keybindings.ts` and its 46 tests, the `Global`/`Board`
  content, `isGlobalAppChord`, and generating `bind_keys` from the table. This task ships the help
  overlay over `help_rows()` and a provisional table module shaped so the keymap task can take it over
  (see Keybinding help).
- **Dialogs:** the AgentUpdate dialog that the agent banner's `update` button opens belongs to the
  settings task, which also owns DepsUpgrade. Until it lands, `update` records
  `UiStub::AgentUpdate(cli)`, the same pattern the rail uses for unported surfaces. The help overlay
  doesn't depend on the dialog framework (Open Question 1).
- **The settings Updates section**, `statusLine`, the manual check UI: the settings task, through
  `UpdatesStore::check`. `update_check` and `agent_updates_check(force)` are added to the trait as
  that task's seam; **no UI in this task calls them**.
- **Restarting agent sessions:** the panes restart themselves on `agent-updates://restart` in Tauri.
  The pane side belongs to the pane-overlays task and the flows task. In this task the banner's
  restart is a **recorded action with no pane effect** (see Agent update banner).
- **Pane-level overlays:** the DriveBanner, the agent update hint (`updatePromptHint`), the transfer
  overlay, pane recovery overlays (`paneRecoveryState`), and the pending-restart marks
  (`agent-updates://stop|restart|prompt`). All of these belong to the pane-overlays task.
- **The close guard:** the app shell task owns it; the self-updater adds its "applying" rule, reading
  `UpdatesStore`.
- **The font-size HUD** already exists (`ids::ZOOM_HUD`). The Inspector is its own task. The attention
  banners were done as toasts in the toasts task.
- **The real backend's** perf sampler, updater and agent-update probe: the extraction slices (deps and
  agent updates), the updater (self-updater) and perf (a later slice). The P5 contract suite doesn't
  exist yet (the RealBackend task creates it); the mock tests below are written over `&dyn Backend`
  plus mock hooks so that task can lift them into it.
- **Accessibility roles** (`alert`/`status`, `aria-pressed`, `aria-sort`, `aria-expanded`): the
  accessibility task. Ids and `test_text` are given here so that task can attach roles.

## Architecture

```
gpui/model/src  (keitora_ui_model)
  updates.rs         UpdateStatus, UpdatePhase, UpdateProgress, UpdateSnapshot, UpdateStatusEvent,
                     UpdateProgressEvent (Serialize + Deserialize, Tauri wire); UpdatesState,
                     UpdatesAction, reduce(), is_busy(), UpdateBanner, banner_of(), install_label(),
                     format_progress(), toast_for(), install_update()
  agent_updates.rs   InstallKind, AgentUpdateState, AgentUpdateEntry, UpdateSession, StoppedSession,
                     AgentUpdatesSnapshot { agents, checked_at, stopped, running }, RunOutcome,
                     AgentRunEvent (all Serialize + Deserialize; the Tauri types are Serialize-only);
                     LaterMap, AgentBannerRow, banner_rows(), update_disabled_reason(), OutcomeCopy,
                     run_outcome_copy()
  recovery.rs        + HERDR_NOT_FOUND, banner_visible(), banner_resume_label(), banner_count()
  perf.rs            PerfSnapshot, PerfMachine, PerfRowKind, PerfRow, PerfHistory, PerfProc
                     (Serialize + Deserialize); PerfSortKey, PerfSortDir, PerfSort, next_sort(),
                     io_of(), name_of(), name_cmp(), mem_fraction(), PerfGroup, PerfPinned, PerfView,
                     build_perf_view(), toggle_in_set(), sparkline_points()
  keymap.rs          HelpGroup, HelpEntry, Chip, HelpRow, HelpSection, help_rows(), key_chips()
  lib.rs             + pub mod agent_updates, keymap, perf, updates

gpui/backend
  src/backend.rs     + one "Banners and overlays" block at the END of the trait (after subscribe);
                     Event::{UpdateStatus, UpdateProgress, AgentUpdatesStatus, AgentUpdateRun,
                     PerfSnapshot}; UiStub::{AgentUpdate(CliKind), QuitForUpdate};
                     UiStub::{TogglePerf, OpenShortcuts} removed
  src/mock.rs        updater state machine, agent-update state, resume-now, leased perf sampler;
                     MockBackend::scripts(timer) driver + step_scripts(n) + scripts_active();
                     hooks (below); new Action/ActionKind variants
  src/scenario.rs    SCENARIOS [&str; 4] → [&str; 5] (+ "recovering"), FIXTURES [..; 3] → [..; 4]
  fixtures/recovering.json   (gpui/backend/fixtures/, next to offline.json)

gpui/app/src
  layers.rs          MODAL, TOAST + gpui-component's priorities, documented; toast::LAYER_PRIORITY
                     becomes `pub use crate::layers::TOAST as LAYER_PRIORITY`
  updates.rs         UpdatesStore (entity) in the UpdatesCenter Global
  shell_quit.rs      quit_for_update(backend, cx) seam (or shell/ if the app shell has landed)
  perf_lease.rs      PerfLease (Global) + PerfLeaseGuard
  spinner.rs         spinner(id, size, color, cx) with a reduce_motion guard
  banners.rs         BannerStack entity (cached)
  perf_overlay.rs    PerfOverlay entity (cached)
  help.rs            HelpOverlay entity (deferred modal at layers::MODAL)
  keymap.rs          PROVISIONAL help table: HelpBinding, Handled, HELP_BINDINGS, help_entries()
  focus/app_overlays.rs   AppOverlays { perf, help }, body_overlays(), window_overlays()
                     (named apart from the existing focus/overlay.rs, the pane status overlay)
  focus/mod.rs       banners under the TopBar, the two overlay calls, actions and rail events,
                     perf focus-on-click
  store.rs           route_event ignores the new events; RailStore::key_for_resolved()
  rail.rs            footer perf/shortcuts emit RailEvent::{TogglePerf, OpenHelp};
                     RailView::set_perf_open()
  ids.rs, cli.rs, screenshot.rs, main.rs   ids, the --demo flag, demos, spawning the script driver
```

**Data flow.** `UpdatesStore` is the only owner of updater state: it holds its own
`backend.subscribe()` stream (every subscriber sees every event, `backend.rs:232-233`), the
`UpdatesState` (which carries the dismissed version) and the `installing` guard. It lives in a GPUI
`Global` so the settings task (Updates section), the app shell's close guard and the self-updater read
the same state; `BannerStack` only observes it (`cx.observe`). `BannerStack` keeps its own stream for
the agent update and recovery events. The perf overlay re-reads `perf_snapshot` on `Event::PerfSnapshot`
through its own stream. The rail store's `route_event` (`store.rs:146`) is an exhaustive match: it gets
one arm returning `(vec![], vec![])` for the five new variants. Recovery is read straight from the
stream (`daemon_recovery()` seed + `Event::DaemonRecovery`) rather than from the rail store, so the
banner doesn't re-render on rail changes and the rail doesn't change. This follows React, where
`useRecovery()` is separate from the rail.

**Rendering cost (P8).** The banner stack and the perf overlay are both `.cached()` child views that
re-render only when their own state changes. A cached view's root needs a style refinement so it can
grow: the banner view is cached as `.cached(StyleRefinement::default().w_full())` (no height), so an
empty stack lays out at zero height and a strip grows it. With nothing to show the shell's layout and
the default perf suites don't change: no scenario has an update, and `normal`, `large` and `cold` have a
healthy recovery (the fixtures omit it, so it defaults to `DaemonRecovery::healthy()`). The perf overlay
exists only while open: closed means no entity, no lease held, and the lease task and the script driver
idle on their channels. Open, it re-renders once per sample (2 s). The help modal exists only while open.
Typing into a pane must not re-render either cached view (render-count tests).

## Technical design

### Layers (`gpui/app/src/layers.rs`)

GPUI has no z-index. Elements paint in tree order, and `deferred(..).with_priority(n)` lifts one above
everything with a lower priority (FRICTION "Toasts"). gpui-component already uses fixed priorities,
which `layers.rs` documents as reference constants (not values we pick):

```rust
/// gpui-component's dialogs: `10 + n` for the n-th open dialog (root.rs:188-213).
pub const GPUI_COMPONENT_DIALOG_BASE: usize = 10;
/// gpui-component's notification stack: `11 + open dialogs`.
pub const GPUI_COMPONENT_NOTIFICATION_BASE: usize = 11;
/// gpui-component's popups and menus (`gpui_base::POPUP_PRIORITY`); submenus add 1 per level.
pub const GPUI_COMPONENT_POPUP: usize = 100;
/// Our modal overlays (the keybinding help): above popups.
pub const MODAL: usize = 500;
/// Our toasts: above every modal.
pub const TOAST: usize = 1_000;
```

`toast.rs:35` becomes `pub use crate::layers::TOAST as LAYER_PRIORITY;` so nothing else moves. `SWITCH`
is not defined until a task needs it. The quit confirmation is a **rule** written in the module doc,
not a constant: "the quit confirmation paints above every other layer, toasts included". The app shell
task plans a native prompt (`window.prompt`), which satisfies it for free; the dialog task, if it moves
the quit prompt onto gpui-component `Dialog` (priority `10 + n`, below our toasts), must lift it above
`TOAST` itself. A gpui-component dialog sits below our help modal and toasts; the help never opens over
a dialog, because a dialog takes focus out of `FocusShell`, so `?` doesn't reach `ToggleHelp`.

The banners are in-flow and need no layer. The perf overlay is an `absolute` child of the body row,
painted after the stage, at React's z-50 rank: above the stage and board, below menus, modals and
toasts. It `occlude`s so clicks and scrolls don't reach the pane beneath. The help modal is
`deferred(..).with_priority(layers::MODAL)`.

### App update banner

**Model (`gpui/model/src/updates.rs`)** — a straight port of `lib/updates.ts`. Wire types, matching
`src-tauri/src/updater/mod.rs:34-115` field for field:

```rust
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UpdateStatus {
    Unchecked,
    UpToDate,
    Available { version: String, notes: String, release_url: String, published_at: Option<String> },
    Failed { message: String },
    Unsupported,
}
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePhase { Idle, Downloading, Ready, Applying }          // Tauri's PhaseKind
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateProgress { pub downloaded: u64, pub total: Option<u64> }
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UpdateSnapshot {                                            // Tauri's StatusSnapshot
    pub status: UpdateStatus, pub phase: UpdatePhase,
    pub progress: Option<UpdateProgress>, pub current_version: String,
}
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UpdateStatusEvent {                                         // Tauri's StatusEvent
    #[serde(flatten)] pub status: UpdateStatus, pub manual: bool,
}
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateProgressEvent { pub phase: UpdatePhase, pub downloaded: u64, pub total: Option<u64> }
```

State and helpers:

```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdatesState {
    pub status: UpdateStatus, pub phase: UpdatePhase, pub progress: Option<UpdateProgress>,
    pub checking: bool, pub installing: bool, pub error: Option<String>,
    pub dismissed_version: Option<String>, pub current_version: String,
}
impl Default for UpdatesState { /* Unchecked, Idle, None, false, false, None, None, "" */ }
pub enum UpdatesAction {
    Seed(UpdateSnapshot), Status(UpdateStatusEvent), Progress(UpdateProgressEvent),
    CheckStart, CheckEnd, InstallStart, InstallEnd { error: Option<String> }, Dismiss,
}
pub fn reduce(state: &UpdatesState, action: UpdatesAction) -> UpdatesState;
pub fn is_busy(state: &UpdatesState) -> bool;           // installing || Downloading || Applying
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum BannerTone { Info, Error }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateBanner {
    pub version: String, pub text: String, pub tone: BannerTone, pub button_label: String,
    pub busy: bool, pub can_dismiss: bool, pub release_url: String,
}
pub fn banner_of(state: &UpdatesState) -> Option<UpdateBanner>;
pub fn install_label(state: &UpdatesState) -> String;
pub fn format_progress(downloaded: u64, total: Option<u64>) -> String;  // uses format::format_bytes
pub fn toast_for(event: &UpdateStatusEvent) -> Option<String>;
pub async fn install_update<D, A, F, E>(download: D, apply: A) -> Result<(), String>
where D: Future<Output = Result<(), E>>, A: FnOnce() -> F, F: Future<Output = Result<(), E>>, E: Display;
```

`install_update` awaits `download`, and only on success calls `apply()` and awaits it; the first error
is returned as `e.to_string()`. The store maps each backend future's error to
`BackendError::message().to_string()` before the call (so `E = String`), because `BackendError`'s
`Display` prefixes the kind (`failed: …`); the banner then reads `Update failed: {message}`, as React's
`errorText`.
Reducer rules, copied from `updates.ts:47-97`:

- `Seed`: set `current_version`; take the snapshot's status only if the state's status is still
  `Unchecked`; take its phase and progress only if the phase is `Idle` and progress is `None`.
- `Status`: take the status; when `manual` and the status is `Available`, clear `dismissed_version`.
- `Progress`: unchanged state if the phase is the same and (phase `Idle` and progress `None`, or the
  same downloaded and total); else set phase, and progress `None` when `Idle`, else
  `Some { downloaded, total }`.
- `CheckStart`/`CheckEnd` set `checking`; `InstallStart` sets `installing` and clears `error`;
  `InstallEnd` clears `installing` and sets `error`; `Dismiss` sets `dismissed_version` to the
  available version, and does nothing otherwise.

Strings, exact: banner `Keitora {version} is available. Your sessions keep running.` / `Update failed:
{error}`; labels `Restarting…` (phase Applying, or Ready while installing), else while Downloading or
installing `format_progress(..)` when there is progress or `Downloading…`, else `Retry` when there is an
error, else `Install & restart`; progress `Downloading {pct}%…` with `pct = min(100, floor(downloaded *
100 / total))` when `total > 0`, else `Downloading {format_bytes(downloaded)}…`; toasts (only when
`manual`): `Keitora is up to date.`, `Update check failed: {message}`, `Updates aren't available on
this platform.`.

**Backend** (in the new block):

```rust
/// `update_status`: the seed.
fn update_status(&self) -> BackendFuture<UpdateSnapshot>;
/// `update_check`: a manual check; also emits `Event::UpdateStatus` with `manual: true`.
/// The settings task's seam: nothing in this task calls it.
fn update_check(&self) -> BackendFuture<UpdateStatus>;
/// `update_download`: download and verify; progress arrives as `Event::UpdateProgress`. Resolves
/// when the phase is `Ready`. A no-op in `Ready` (a retry after a failed apply).
fn update_download(&self) -> BackendFuture<()>;
/// `update_apply`: stage the downloaded update. `Ok` means ready to relaunch; it never exits the
/// process (the app quits through `quit_for_update`). A failure leaves the phase `Ready`.
fn update_apply(&self) -> BackendFuture<()>;
```

Events: `Event::UpdateStatus(UpdateStatusEvent)` (`updater://status`) and
`Event::UpdateProgress(UpdateProgressEvent)` (`updater://progress`).

**Mock updater** (`mock.rs`), constants `MOCK_CURRENT_VERSION = "0.1.0"`, `DOWNLOAD_TOTAL: u64 =
40_000_000`, `DOWNLOAD_STEP = Duration::from_millis(250)`, `DOWNLOAD_STEPS: u64 = 4`. State machine
(mirrors `src-tauri/src/updater/mod.rs:327-435`):

| Phase | `update_download` | `update_apply` |
|---|---|---|
| Idle | → Downloading, emits `{Downloading, 0, Some(total)}`; then 4 times: wait `DOWNLOAD_STEP` on the mock's `Timer` inside the returned future and emit `{Downloading, k × 10 MB, Some(total)}`; then → Ready, emit `{Ready, total, Some(total)}`, resolve `Ok` | `Err(Invalid("No update has been downloaded."))` |
| Downloading | `Err(Invalid("The update is already downloading."))` | `Err(Invalid("The update is still downloading."))` |
| Ready | `Ok(())` at once, nothing emitted | → Applying, emit `{Applying, total, Some(total)}`, resolve `Ok` |
| Applying | `Err(Invalid("The update is already being applied."))` | `Err(Invalid("The update is already being applied."))` |

- `update_download` and `update_apply` log `Action::UpdateDownload` / `Action::UpdateApply` and honour
  `fail_next` and `delay` through `act` (`mock.rs:1320`). An injected failure changes no state and
  emits nothing, so a failed download stays `Idle` and a failed apply stays `Ready`, as Tauri does. The
  error text is `injected failure: UpdateDownload` (resp. `UpdateApply`).
- The download's steps run inside its own future on the mock's `Timer` (like `delay`), not on the
  script driver: it advances exactly while someone awaits it.
- `update_status()` returns `{ status, phase, progress, current_version: MOCK_CURRENT_VERSION }`;
  default status `Unchecked`, phase `Idle`, progress `None`.
- `update_check()` logs `Action::UpdateCheck`, emits `UpdateStatus { status, manual: true }` with the
  current status, and returns it.
- Hooks: `set_update_available(version: &str, release_url: &str)` sets `Available { version, notes:
  "", release_url, published_at: None }` and emits it with `manual: false`;
  `set_update_status(status: UpdateStatus, manual: bool)` sets and emits any status (tests of the
  `toast_for` path); `set_update_phase(phase: UpdatePhase, progress: Option<UpdateProgress>)` sets and
  emits a progress event (screenshots of the busy state).

**Store (`gpui/app/src/updates.rs`):**

```rust
pub struct UpdatesStore {
    backend: Arc<dyn Backend>,
    state: UpdatesState,
    _events: Task<()>,
}
struct UpdatesCenter(Entity<UpdatesStore>);
impl Global for UpdatesCenter {}
/// Create the store and set the global. Called once in main.rs, screenshot.rs and the test
/// harnesses, right after the toast layer, before the shell is built.
pub fn init(backend: Arc<dyn Backend>, cx: &mut App) -> Entity<UpdatesStore>;
/// The app's store; panics if `init` was not called.
pub fn store(cx: &App) -> Entity<UpdatesStore>;
impl UpdatesStore {
    pub fn state(&self) -> &UpdatesState;
    pub fn banner(&self) -> Option<UpdateBanner>;          // banner_of(&self.state)
    pub fn install(&mut self, cx: &mut Context<Self>);
    pub fn dismiss(&mut self, cx: &mut Context<Self>);     // reduce(Dismiss), notify
    pub fn check(&mut self, cx: &mut Context<Self>);       // the settings task's entry point
}
```

- **Startup:** `subscribe()` first, then `update_status()`; each event and the seed go through
  `reduce`, then `cx.notify()` only if the state changed. On `Event::UpdateStatus(e)`, after reducing,
  `toast_for(&e)` is shown: `Toast::error` for `Failed`, `Toast::info` otherwise (React's provider
  toasts here; on the mock only `set_update_status(_, true)` and `update_check` reach it).
- **`install`:** if `state.installing`, return (one install at a time: the state's flag is the guard,
  as `installingRef` is). Else reduce `InstallStart`, notify, and spawn: `install_update(download,
  apply)` with errors mapped to `BackendError::message()`; then reduce `InstallEnd { error }`, notify;
  on `Ok`, call `shell_quit::quit_for_update(&*backend, cx)`.
- **`check`:** reduce `CheckStart`, call `update_check()`, on error toast `Update check failed: {msg}`,
  then reduce `CheckEnd`. No caller in this task; a unit test covers it.

**Update banner state machine** (derived from `UpdatesState` by `banner_of`; the store owns the
transitions):

| From | Trigger | To | Strip |
|---|---|---|---|
| Hidden | status `Available(v)`, `v` not dismissed | Offered | info, `Keitora {v} is available. …`, `Release notes`, `Install & restart`, `Dismiss` |
| Offered | `Dismiss` | Hidden (until another version, or a manual check finds one) | — |
| Offered / Failed | `install` | Downloading | info, button disabled with spinner, `Downloading…` then `Downloading {pct}%…`, no `Dismiss` |
| Downloading | download `Err(e)` | Failed | error tone, `Update failed: {e}`, `Retry`, `Dismiss` |
| Downloading | phase `Ready` → apply starts | Restarting | info, `Restarting…`, disabled |
| Restarting | apply `Err(e)` | Failed (phase stays `Ready`; Retry skips the download) | as Failed |
| Restarting | apply `Ok` | Applying → `quit_for_update` | `Restarting…` disabled; on the mock it stays here for the run |

**Quit seam (`gpui/app/src/shell_quit.rs`):**

```rust
/// Quit so a staged update can install: through the app shell's `quitting` latch and close guard
/// (no prompt), never `cx.quit()` directly. Until the self-updater fills it, it records
/// `UiStub::QuitForUpdate` and quits nothing.
pub fn quit_for_update(backend: &dyn Backend, cx: &mut App);
```

The app shell's plan (`plans/0105-gpui-app-shell.md`, on the app-shell task's branch, not yet on
`gpui-poc`: "#111 updater: … `quitting` latch (no prompt) and block close while applying") owns the
latch. **Check at sequencing:** if the app shell has landed on `gpui-poc`, the function goes in its
`shell/` module, sets the latch, and still doesn't quit on the mock; otherwise `shell_quit.rs` is added
and the app shell folds it in.

**Release notes:** the banner stack holds a clone of the shell's `LinkOpeners`
(`gpui/app/src/focus/links.rs:26`, passed in `BannerStack::new`). On click: `let opener =
PaneLinkOpener::new(&self.links, None); let r = opener.open_url(&banner.release_url);` then drain
`opener.take()`, handing each `Request::Url(url)` to `cx.open_url(&url)` (as
`focus/pane/pointer.rs:468-480`). A recording run records the URL in `links.recording` and collects
nothing. On `Err(e)`, `toast::error(cx, format!("Could not open release notes: {e}"))`.

### Spinner (`gpui/app/src/spinner.rs`)

There is no reusable spinner today: the pane draws an inline `svg()` with `with_animation` and its own
`reduce_motion` branch (`focus/pane.rs:1694-1704`). The render-budget task (#91, D3) moves that
spinner to `svg().with_timed_transformation(..)` at 30 fps, scene-animated so it doesn't re-render its
view. **#91 has not landed on `gpui-poc`** (checked: its branch is 6 commits ahead and 57 behind). So
this task adds:

```rust
/// A `loader-circle` icon of `size` px in `color`: static under `cx.reduce_motion()`, else a
/// 900 ms repeating rotation (`with_animation`, id `id`).
pub fn spinner(id: impl Into<ElementId>, size: f32, color: Hsla, cx: &App) -> AnyElement;
```

The pane is **not** changed to use it (#91 is editing that overlay). At sequencing: if #91 has landed,
rebase first and build the spinner on its sprite approach; if not, #91 may replace this function's body
(one place to change). Until then a busy banner re-renders its cached view per frame while the spinner
turns; the render-count tests use non-busy banners and this is recorded in parity.

### Agent update banner

**Model (`gpui/model/src/agent_updates.rs`)** — wire types matching `src-tauri/src/agent_updates/
mod.rs:49-133,182-187` and `model.rs:19-71`, each deriving `Serialize, Deserialize, Clone, Debug,
PartialEq, Eq`:

```rust
#[serde(rename_all = "snake_case")] pub enum InstallKind { Npm, Brew, Native, Unknown }
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentUpdateState {
    Unchecked, NotInstalled, Unknown, UpToDate,
    Available { installed: String, latest: String, command: Option<String> },
    Skipped { latest: String },
}
pub struct AgentUpdateEntry {
    pub cli: CliKind, pub state: AgentUpdateState,
    pub installed: Option<String>, pub latest: Option<String>, pub exe: Option<String>,
    pub install_kind: Option<InstallKind>, pub command: Option<String>, pub guidance: Option<String>,
}                                       // Tauri's `run` is serde(skip): not mirrored
pub struct UpdateSession { pub project: String, pub worktree: String }
pub struct StoppedSession { #[serde(flatten)] pub session: UpdateSession, pub cli: CliKind }
pub struct AgentUpdatesSnapshot {
    pub agents: BTreeMap<CliKind, AgentUpdateEntry>,   // one entry per provider
    pub checked_at: Option<String>, pub stopped: Vec<StoppedSession>, pub running: Option<CliKind>,
}
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunOutcome {
    Updated { from: Option<String>, to: String }, Unchanged { version: Option<String> },
    Failed { code: i32, hint: Option<String> }, TimedOut,
}
pub struct AgentRunEvent { pub cli: CliKind, pub outcome: RunOutcome }
```

`AgentUpdatesSnapshot::default()` has one `Unchecked` entry per CLI (all other fields `None`/empty).
Helpers:

```rust
pub type LaterMap = ByCli<Option<String>>;           // keitora_ui_model::providers::ByCli
pub struct AgentBannerRow {
    pub cli: CliKind, pub latest: String, pub text: String, pub can_run: bool,
    pub guidance: Option<String>, pub guidance_note: Option<String>,
}
pub fn banner_rows(snapshot: Option<&AgentUpdatesSnapshot>, later: &LaterMap) -> Vec<AgentBannerRow>;
pub fn update_disabled_reason(row: &AgentBannerRow, recovery: RecoveryPhase) -> Option<String>;
pub struct OutcomeCopy { pub text: String, pub tone: BannerTone, pub can_restart: bool }
pub fn run_outcome_copy(cli: CliKind, outcome: &RunOutcome) -> OutcomeCopy;
```

`banner_rows` walks `CLI_KINDS` (claude, codex, antigravity), skips CLIs with no entry, non-`Available`
states and `later[cli] == Some(latest)`; text `{cli_title} {latest} is available (you have
{installed})`; `can_run = command.is_some()`; when it can't run, `guidance = entry.guidance` and
`guidance_note` per the React strings above. `run_outcome_copy` strings (`agentUpdates.ts:110-139`):
`{Cli} updated to {to} — running sessions keep the old version until restarted` (info, restart);
`The update finished but {Cli} is still {v}` / `The update finished but {Cli}'s version didn't change`;
`The update failed (exit {code}): {hint}` / `The update failed (exit {code})`; `The update never
reported back — check the terminal` (the last three error tone, no restart). `BannerTone` is the one
from `updates.rs`.

**Backend:**

```rust
/// `agent_updates_status`: the seed.
fn agent_updates_status(&self) -> BackendFuture<AgentUpdatesSnapshot>;
/// `agent_updates_check(force)`. The settings task's seam: nothing in this task calls it.
fn agent_updates_check(&self, force: bool) -> BackendFuture<AgentUpdatesSnapshot>;
/// `agent_update_skip`: skip `version` of `cli`; the reply is the new snapshot.
fn agent_update_skip(&self, cli: CliKind, version: &str) -> BackendFuture<AgentUpdatesSnapshot>;
/// `agent_update_restart`: ask the panes to restart `cli`'s sessions; returns their keys.
/// Restarts nothing itself.
fn agent_update_restart(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>;
```

Events: `Event::AgentUpdatesStatus(AgentUpdatesSnapshot)` (`agent-updates://status`) and
`Event::AgentUpdateRun(AgentRunEvent)` (`agent-updates://run`).

**Mock:**
- Default snapshot: every CLI `UpToDate` with `installed`/`latest` `Some("1.0.0")`, `checked_at:
  Some(format_utc(now_ms))`, no stopped, `running: None`.
- `agent_updates_check(force)` logs `Action::AgentUpdatesCheck { force }` and returns the snapshot.
- `agent_update_skip(cli, version)` logs `Action::AgentUpdateSkip { cli, version }`; if that CLI is
  `Available` with `latest == version` it becomes `Skipped { latest }`; emits
  `AgentUpdatesStatus` and returns the snapshot.
- `agent_update_restart(cli)` logs `Action::AgentUpdateRestart { cli }` and returns, like Tauri
  (`mod.rs:572-595`), the snapshot's `stopped` entries for `cli` (removed from `stopped`) followed by
  every live session running `cli` in every project (registry order, then fixture order; live = session
  state not `Offline`; its CLI = the worktree's `WorktreeInfo.cli`), without duplicates, as
  `UpdateSession { project: resolved name, worktree }`. It changes no session.
- Hooks: `set_agent_update(entry: AgentUpdateEntry)` replaces `agents[entry.cli]` and emits
  `AgentUpdatesStatus`; `finish_agent_run(cli: CliKind, outcome: RunOutcome)` emits
  `AgentUpdateRun(AgentRunEvent { cli, outcome })`.

**Store (inside `BannerStack`):** `agent: Option<AgentUpdatesSnapshot>` (seeded from
`agent_updates_status()` only if no status event arrived first, as React's `cur ?? s`), `later:
LaterMap`, `run: Option<(AgentRunEvent, u64)>` (the `u64` is a per-stack sequence number bumped on each
run event), `outcome_dismissed: bool` (set `false` on each run event).

**Interactions:**
- `update` → `backend.ui_stub(UiStub::AgentUpdate(cli))` until the settings task's dialog lands.
  Disabled when `update_disabled_reason(row, recovery.phase)` is `Some(reason)`, with a `Tooltip` of
  that reason; enabled, a `Tooltip` `Update {Cli} in a terminal pane`.
- `skip this version` → `agent_update_skip(cli, &row.latest)`; `Ok(s)` replaces the snapshot; `Err(e)`
  → `toast::failure(cx, Some("Could not skip"), &e)`.
- `later` → if `agents[cli].state` is `Available { latest, .. }`, `later[cli] = Some(latest)`.
- copy (`Copy the command` tooltip) → `cx.write_to_clipboard(ClipboardItem::new_string(guidance))`,
  then `toast::show(cx, Toast::success("Copied"))`. GPUI's clipboard write cannot fail, so `Could not
  copy: …` has no trigger here; recorded in parity.
- outcome `restart {cli} sessions` → set `outcome_dismissed = true`, then `agent_update_restart(cli)`.
  **In this task the restart is a recorded action with no pane effect** until the pane-overlays and
  flows tasks wire the panes' restart. The toast is honest about it: zero keys →
  `Toast::info("No {cli} sessions to restart")` (React's text); `n > 0` keys →
  `Toast::info("{n} {cli} session will restart once pane restarts are ported")`, `sessions` when
  `n != 1`, instead of React's `Restarting {n} {cli} sessions`, because nothing restarts. React's
  string returns when the pane side lands (recorded in parity as a temporary departure). `Err(e)` →
  `toast::failure(cx, Some("Could not restart"), &e)`.
- outcome `dismiss` → `outcome_dismissed = true`.

**Toast kinds:** classified per the toasts task's D3: `Copied` is `Success`, the restart toasts are
`Info`, failures are `Error`. Recorded in parity as the same deliberate departure the toasts task made.

### Recovery banner

**Model (`gpui/model/src/recovery.rs`)**, next to the existing rail helpers:

```rust
pub const HERDR_NOT_FOUND: &str = "herdr_not_found";
pub fn banner_visible(info: &DaemonRecovery) -> bool;
pub fn banner_resume_label(info: &DaemonRecovery) -> &'static str;
pub fn banner_count(info: &DaemonRecovery) -> Option<String>;   // "{resumed + failed} / {total}"
pub fn banner_busy(phase: RecoveryPhase) -> bool;               // Restarting | Reconciling | Resuming
```

with the 4 ported tests plus one for `banner_busy`.

**Backend:**

```rust
/// `recovery_resume_now`: resume suspended and waiting sessions now, ignoring the memory check.
fn recovery_resume_now(&self) -> BackendFuture<()>;
```

**Mock:** logs `Action::RecoveryResumeNow`. If the queue has any item: every `Queued` or `Suspended`
item becomes `Resuming`, the phase becomes `Resuming`, `can_resume_now = false`, `seq += 1`, and
`Event::DaemonRecovery` is emitted; the existing tick's Resuming arm (`mock.rs:989-1023`) then finishes
them into Healthy. With an empty queue it does nothing. Hook: `set_recovery(r: DaemonRecovery)` stores
`r` with `seq = max(r.seq, previous seq + 1)` and emits `Event::DaemonRecovery`, so tests and demos
reach Paused and AwaitHeadroom (which the tick leaves alone) as well as the ticker's own cycle.

**Reason text:** `reason` is `Option<String>`. The banner draws the reason when present and an empty
`flex_1` spacer when not (the count and button still show), as React's `{info.reason}`. The mock's own
restart cycle clears `reason` (`mock.rs:642-643`), so the scripted states set one explicitly.

**Fixture `gpui/backend/fixtures/recovering.json`:** a copy of `normal.json`'s projects with
`"recovery": { "phase": "Paused", "reason": "Recovery paused after repeated failures", "reason_code":
"resume_failed", "queue": [ { "project": "proj", "worktree": "alpha", "state": "suspended" } ],
"total": 1, "can_resume_now": true, "seq": 1 }`. Adding it changes `SCENARIOS: [&str; 4]` to
`[&str; 5]` (`"recovering"` appended) and `FIXTURES: [(&str, &str); 3]` to `4`
(`gpui/backend/src/scenario.rs:19-27`); the scenario tests that loop over both
(`scenario.rs:527,554,643`) cover it, and the CLI accepts it through `SCENARIOS`
(`gpui/app/src/cli.rs:406`). No perf suite uses it.

**The `offline` scenario now shows the banner.** `fixtures/offline.json:12-19` is `Down` /
`server_exited` with the reason `herdr server exited` and `can_resume_now`, so the shell shows the strip
there with `Resume now`. The committed `gpui/results/screens/offline-{dark,light}.png` are rail-root
captures (304×900, from the rail task) and **don't change**. The one shell test that opens `offline`
(`focus/tests.rs:700-723`) asserts `contains` on texts and keeps passing; it gains an assertion that
`herdr server exited` and `Resume now` show. The rail tests that open `offline` use the rail as root
and have no banner. No perf suite uses `offline`.

**View:** a strip per the React style, colours from the theme: `warn` is `RailTheme.busy`
(`gpui/app/src/theme.rs:61`), `on-accent` is `RailTheme::of(cx).derived().board.on_accent`
(`theme.rs:163,219`). The spinner is `spinner(ids::RECOVERY_SPINNER, 12., tx1, cx)` while
`banner_busy`. Resume → `recovery_resume_now()`; `Err(e)` → `toast::failure(cx, Some("Resume
failed"), &e)`.

**Recovery banner state machine** (purely derived from the latest `DaemonRecovery`):

| Condition (first match wins) | Strip |
|---|---|
| `reason_code == "herdr_not_found"` | hidden |
| `phase == Healthy` and no `suspended` item | hidden |
| `phase == Paused` | solid warn, `on_accent` text weight 650, reason, button if `can_resume_now` (`Resume now`, or the headroom label when `reason_code == "headroom_cap"`), outlined in `on_accent` |
| `phase` in Restarting, Reconciling | tinted, spinner, reason, button if `can_resume_now` |
| `phase == Resuming` | tinted, spinner, reason, `{done} / {total}`, button if `can_resume_now` |
| `phase == AwaitHeadroom` | tinted, reason, button if `can_resume_now`: `Resume now (ignore memory check)` |
| `phase == Down` | tinted, reason, button if `can_resume_now` (`Resume now`, or the headroom label) |
| `phase == Healthy` with a suspended item | tinted, reason, button if `can_resume_now`: `Resume all` |

### Perf overlay

**Model (`gpui/model/src/perf.rs`)** — wire types matching `src-tauri/src/perf/mod.rs:58-133`, each
deriving `Serialize, Deserialize, Clone, Debug, PartialEq`:

```rust
pub struct PerfSnapshot { pub at_ms: u64, pub machine: PerfMachine, pub rows: Vec<PerfRow> }
pub struct PerfMachine {
    pub cpu_percent: f32, pub mem_used: u64, pub mem_total: u64,
    pub disk_read_bps: u64, pub disk_write_bps: u64,
}
#[serde(rename_all = "snake_case")] pub enum PerfRowKind { Project, Worktree, Keitora, Herdr, Other }
pub struct PerfRow {
    pub key: String, pub kind: PerfRowKind, pub project: Option<String>, pub worktree: Option<String>,
    pub resolving: bool, pub cpu_percent: f32, pub mem_bytes: u64,
    pub disk_read_bps: u64, pub disk_write_bps: u64, pub proc_count: u32, pub inferred_count: u32,
    pub history: PerfHistory, pub top_procs: Vec<PerfProc>,
}
pub struct PerfHistory { pub cpu: Vec<f32>, pub mem: Vec<u64> }
pub struct PerfProc {
    pub pid: u32, pub name: String, pub cpu_percent: f32, pub mem_bytes: u64,
    pub disk_read_bps: u64, pub disk_write_bps: u64, pub inferred: bool,
}
pub const HISTORY_LEN: usize = 150;
```

View model:

```rust
pub enum PerfSortKey { Cpu, Mem, Io, Name }
pub enum PerfSortDir { Asc, Desc }
pub struct PerfSort { pub key: PerfSortKey, pub dir: PerfSortDir }
pub const DEFAULT_PERF_SORT: PerfSort = PerfSort { key: PerfSortKey::Cpu, dir: PerfSortDir::Desc };
pub fn next_sort(current: PerfSort, key: PerfSortKey) -> PerfSort;
pub fn io_of(row: &PerfRow) -> u64;
pub fn name_of(row: &PerfRow) -> &str;     // worktree ?? key for worktrees, project ?? key otherwise
pub fn name_cmp(a: &str, b: &str) -> Ordering;
pub fn mem_fraction(bytes: u64, machine: &PerfMachine) -> f32;   // 0 when mem_total == 0
pub struct PerfGroup { pub project: PerfRow, pub worktrees: Vec<PerfRow> }
pub struct PerfPinned { pub row: PerfRow, pub label: &'static str }   // "Keitora", "herdr", "Other"
pub struct PerfView { pub groups: Vec<PerfGroup>, pub pinned: Vec<PerfPinned>, pub attributed_share: Option<f32> }
pub fn build_perf_view(rows: &[PerfRow], sort: PerfSort) -> PerfView;
pub fn toggle_in_set(set: &BTreeSet<String>, key: &str) -> BTreeSet<String>;
pub fn sparkline_points(values: &[f32], width: f32, height: f32, max: f32, slots: usize) -> Vec<(f32, f32)>;
```

- `build_perf_view` follows `perf.ts:83-112` exactly: the comparator compares the metric and breaks
  ties by `name_cmp` ascending regardless of direction; worktrees group under the project row whose
  `project` field matches; `attributed_share` sums every non-project row's CPU into the total and every
  row but `other` into the attributed part, `None` when the total is below 0.05.
- `name_cmp` stands in for `new Intl.Collator()` (default options: not numeric, case-insensitive at
  the first level, lowercase before uppercase on a tie): compare `a.to_lowercase()` with
  `b.to_lowercase()`; on equality, the string whose first differing character is lowercase sorts first;
  then `a.cmp(b)`. There is no existing natural compare in the model to reuse (the rail sorts by
  registry order). Recorded in parity if any fixture orders differently from React.
- `sparkline_points`: sample `i` of `n` at `x = (slots - n + i) / (slots - 1) × width`, `y = height -
  v / max(max, 1e-9) × height`. The string form is dropped; the ported tests compare the coordinates
  to 2 decimals. `slots` is always `HISTORY_LEN` at call sites. Mem history is converted with `as f32`.

**Backend:**

```rust
/// `perf_subscribe`: start sampling, or renew the 10 s lease while sampling.
fn perf_subscribe(&self) -> BackendFuture<()>;
/// `perf_unsubscribe`: release the lease; sampling stops at once and the snapshot clears.
fn perf_unsubscribe(&self) -> BackendFuture<()>;
/// `perf_snapshot`: the latest sample; `None` while not sampling or before the first sample.
fn perf_snapshot(&self) -> BackendFuture<Option<PerfSnapshot>>;
```

Event: `Event::PerfSnapshot` (payload-less, `perf://snapshot`).

**Mock script driver.** `MockBackend` has no executor; its only clock is the app-spawned `ticker`
future (`gpui/app/src/main.rs:187-190`, `mock.ticker(timer, period)`, `mock.rs:1201`). The perf
sampler runs on a second future of the same shape:

```rust
pub const SCRIPT_STEP: Duration = Duration::from_millis(250);
/// The scripted behaviour's driver: while a script is active, waits `SCRIPT_STEP` on `timer` and
/// runs one step, in a loop; while none is, awaits a wake signal and schedules no timer. Ends when
/// the backend is dropped.
pub fn scripts(&self, timer: Arc<dyn Timer>) -> BoxFuture<'static, ()>;
/// Run `n` steps now (backend unit tests and screenshot demos).
pub fn step_scripts(&self, n: u32);
/// Whether any script is active (tests assert "no timer left").
pub fn scripts_active(&self) -> bool;
```

- The driver keeps its own step counter (`script_steps: u64`); every script time is a whole number of
  steps. The `Timer` trait only offers `after(d)`, so a fixed step is the one clock that stays exact
  when a wake arrives mid-wait.
- The wake signal is an unbounded channel of `()` held in `Inner`; `perf_subscribe` sends one when it
  activates the sampler.
- `main.rs` spawns `mock.scripts(timer)` on the background executor next to the ticker, unconditionally
  (including offscreen, `--live-perf`, `--board-perf` and the perf runs, where the ticker may not run),
  and detaches it. Test harnesses spawn it on the test executor (manual clock).

**Mock sampler**, constants `PERF_FIRST_SAMPLE_STEPS = 4` (1 s), `PERF_SAMPLE_STEPS = 8` (2 s),
`PERF_LEASE_STEPS = 40` (10 s):

- `perf_subscribe` logs `Action::PerfSubscribe` and sets `lease_until = script_steps +
  PERF_LEASE_STEPS`. If the sampler isn't active, it activates it with `next_sample = script_steps +
  PERF_FIRST_SAMPLE_STEPS` and wakes the driver.
- Each step: if `script_steps >= lease_until`, stop (as below). Else if `script_steps >= next_sample`,
  sample: build a snapshot, push `Event::PerfSnapshot`, `next_sample += PERF_SAMPLE_STEPS`.
- `perf_unsubscribe` logs `Action::PerfUnsubscribe` and stops: sampler inactive, `latest = None`,
  histories cleared, `lease_until = 0`. With nothing else active, the driver goes back to awaiting the
  wake signal.
- `perf_snapshot` returns `latest.clone()` (a read, not logged).
- Hook for screenshots: `perf_sample_now(samples: usize)` runs that many samples at once (only while the
  sampler is active), so a demo gets a full sparkline without waiting.
- **Rows** (deterministic; a xorshift32 generator seeded `0x9E37_79B9` at activation, one draw per
  value in the order below):
  - one `worktree:{resolved}/{w}` row per session whose state isn't `Offline`, in every project
    (registry order, then fixture order): CPU `0.5 + (r % 40) as f32 / 2.0` (0.5–20 %), memory
    `(80 + r % 320) MiB`, disk read and write each `0` when `r % 3 == 0` else `(r % 2048) KiB/s`;
    `project`/`worktree` set; `top_procs`: `2 + i % 3` processes (`i` = row index within its project)
    named from `["node", "claude", "git", "cargo"]` cycling, pids from `9_000` up, values drawn the same
    way and scaled so they sum to the row; the project's first worktree's second process is
    `inferred: true`; `proc_count = top_procs.len()`, `inferred_count` = inferred processes;
    `resolving: true` on the last worktree row of the first project;
  - one `project:{resolved}` row per project that has a worktree row: the sums of its worktree rows,
    `project` set, no processes, `proc_count` the sum;
  - `keitora` (CPU 1–4 %, memory 120 MiB ± 8), `herdr` (CPU 0.5–2 %, 60 MiB ± 4), `other` (CPU
    5–25 %, 2 GiB ± 64 MiB, 3 processes named `system`, `browser`, `indexer`);
  - machine: `mem_total` 32 GiB, `mem_used` 12 GiB + every row's memory except projects, CPU = the
    non-project rows' CPU + 3, disk = the sums;
  - each row's history appends its CPU and memory, keeping the last `HISTORY_LEN`; `at_ms` =
    `now_ms`.

**Lease (`gpui/app/src/perf_lease.rs`):**

```rust
pub const LEASE_RENEW: Duration = Duration::from_secs(4);
pub struct PerfLease { tx: UnboundedSender<LeaseOp>, held: Rc<Cell<usize>>, _task: Task<()> }
impl Global for PerfLease {}
pub struct PerfLeaseGuard { tx: UnboundedSender<LeaseOp>, held: Rc<Cell<usize>> }
enum LeaseOp { Acquire, Release }
/// Install the global (main.rs, screenshot.rs, test harnesses, next to `updates::init`).
pub fn init(backend: Arc<dyn Backend>, cx: &mut App);
impl PerfLease {
    /// Hold the lease: the first holder sends `Acquire`.
    pub fn acquire(cx: &App) -> PerfLeaseGuard;
}
impl Drop for PerfLeaseGuard { /* held -= 1; the last holder sends `Release` */ }
```

One task, spawned in `init` for the app's life (module-level, like `perfLease.ts`), consumes the ops in
order and awaits each backend call before the next, so a release never overtakes the next open's
subscribe; call failures are ignored (React's `.catch(() => {})`). On `Acquire`: `perf_subscribe()`,
then loop: race the next op against `cx.background_executor().timer(LEASE_RENEW)`; the timer →
`perf_subscribe()` (a renewal is a subscribe, as React's); `Release` → `perf_unsubscribe()` and leave
the loop; another `Acquire` → `perf_subscribe()`. Outside the loop it awaits the channel with no timer.
The guard is a refcount plus a sender because `Drop` has no context.

**Entity (`gpui/app/src/perf_overlay.rs`):**

```rust
pub struct PerfOverlay {
    backend: Arc<dyn Backend>,
    _lease: PerfLeaseGuard,
    snapshot: Option<PerfSnapshot>,
    sort: PerfSort,                          // DEFAULT_PERF_SORT
    collapsed: BTreeSet<String>,             // project row keys; empty = all open
    expanded: BTreeSet<String>,              // worktree and `other` row keys; empty = none
    scroll: ScrollHandle,
    _events: Task<()>,
    #[cfg(test)] renders: u64,
}
pub enum PerfOverlayEvent { Close, FocusSession { project: String, worktree: String } }
impl PerfOverlay { pub fn new(backend: Arc<dyn Backend>, cx: &mut Context<Self>) -> Self; }
```

`new` acquires the lease, subscribes to events, then reads `perf_snapshot()` once (React's mount read);
each `Event::PerfSnapshot` reads it again, stores it and notifies. Created on open and dropped on close
(React's "mounted only while open"), so dropping the entity drops the guard and releases the lease.

**Rendering:**
- **Rows:** a flex row per tree row, with fixed column widths (`flex_1` + `min_w_0`, then 118, 118,
  64 px, gap 10) so columns line up; project, worktree, process and pinned rows; chevrons
  (`chevron-right`, 12 px, rotated 90° when open, no transition); badges.
- **Scrolling and the sticky header:** GPUI has no `position: sticky`. **Departure, recorded:** the
  title row, the machine stats and the column header are drawn **outside** the scrolling body and stay
  put; only the rows scroll (`overflow_y_scroll` with `track_scroll(&self.scroll)`). Matching React
  would need a hand-placed header tracking the scroll offset; the fixed head costs about 50 px of row
  space at the overlay's max height and keeps the close button reachable. Recorded in parity and
  FRICTION.
- **Sparklines:** a 64×18 `canvas` (16 px tall in process rows, which have none) that strokes a
  `PathBuilder::stroke(px(1.5))` polyline through `sparkline_points` in the cell's colour, with
  `max = history.max().max(floor)` (CPU floor 5.0, Mem 0.0). Fewer than two points draw nothing.
- **Bars:** a 2 px track with a fill sized by the clamped fraction (non-finite → 0).
- **Tooltips:** row titles, the IO read/write split, the process title, `inferred`, `Attributed`,
  focus and chevron labels, all through gpui-component's `Tooltip`, as the rail uses.

**Interactions:**
- header click → `sort = next_sort(sort, key)`; collapse a project → `collapsed = toggle_in_set(..)`;
  expand a worktree or Other → `expanded = toggle_in_set(..)`; each notifies.
- ✕ → `cx.emit(PerfOverlayEvent::Close)`.
- worktree name click (only when `row.project` is `Some`) → `cx.emit(FocusSession { project,
  worktree: name_of(row) })`. The shell handles it: `rail.read(cx).store().key_for_resolved(&project)`
  (new `RailStore::key_for_resolved(&self, resolved: &str) -> Option<String>`: the first group key in
  display order whose `GroupModel.resolved_name == resolved`, unit-tested), then
  `rail.update(cx, |r, cx| r.select_lane(&key, &worktree, cx))` (`rail.rs:700-709`, which switches
  project when needed). No match → nothing, as React. The overlay stays open.
- The footer button, ✕ and Ctrl/Cmd+Shift+P all toggle it.

**Key binding:** `TogglePerf` is bound **once**, to `chord!("shift-p")` (`ctrl-shift-p`, `cmd-shift-p`
on macOS) in the `FocusShell` context, next to the zoom chords in `focus::bind_keys`
(`focus/mod.rs:108-127`). Shell-level bindings already match while a pane is focused: the zoom and lane
chords are bound the same way and work "wherever focus is", because the pane's `Terminal` context sits
inside the shell's. The pane re-binds Tab, Shift+Tab and Ctrl+C only to override the **window root's**
focus-traversal and copy bindings (`focus/pane.rs:153-168`), which doesn't apply here. A test checks the
chord opens the overlay with a pane focused.

### Keybinding help

- **Loop order and the seam.** `plans/gpui-poc-completion.md` ("Suggested loop order", items 3 and 4)
  puts the full keymap (#98) **before** banners. The help overlay renders rows only from a
  `help_rows()` provider. This task ships a **provisional** table module that #98 replaces or takes
  over. **Check at sequencing:** if #98 has landed on `gpui-poc`, the overlay consumes #98's table and
  this task adds no table of its own (only `perf.toggle` and `help.toggle` rows, if #98 lacks them).
- **Model (`gpui/model/src/keymap.rs`):**

  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum HelpGroup { Global, Board }
  pub const HELP_GROUPS: [HelpGroup; 2] = [HelpGroup::Global, HelpGroup::Board];
  impl HelpGroup { pub fn label(self) -> &'static str }   // "Global", "Board"
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub struct HelpEntry { pub id: &'static str, pub keys: &'static str, pub label: &'static str, pub group: HelpGroup }
  #[derive(Clone, Debug, PartialEq, Eq)] pub enum Chip { Key(String), Dash }
  #[derive(Clone, Debug, PartialEq, Eq)] pub struct HelpRow { pub id: &'static str, pub chips: Vec<Chip>, pub label: String }
  #[derive(Clone, Debug, PartialEq, Eq)] pub struct HelpSection { pub group: HelpGroup, pub rows: Vec<HelpRow> }
  /// Sections in HELP_GROUPS order, rows in table order; worktree.select.2..9 dropped and
  /// worktree.select.1 drawn as [mod, 1, –, 9] / "Select worktree (1–9)"; empty groups dropped.
  pub fn help_rows(entries: &[HelpEntry], mac: bool) -> Vec<HelpSection>;
  /// `keys` split on '+', trimmed, through the symbol map; `Cmd` → "⌘" when mac, else "Ctrl".
  pub fn key_chips(keys: &str, mac: bool) -> Vec<Chip>;
  ```

  `keys` uses React's notation (`Cmd+Shift+P`). The app passes `mac = cfg!(target_os = "macos")`.
- **Provisional table (`gpui/app/src/keymap.rs`):**

  ```rust
  pub enum Handled { Binding, Directly }
  pub struct HelpBinding {
      pub entry: HelpEntry,
      /// The GPUI keystroke the coverage test resolves (Ctrl on Windows/Linux, Cmd on macOS).
      pub keystroke: &'static str,
      /// The GPUI context predicate the binding lives in.
      pub context: &'static str,
      /// The action, for `Handled::Binding` rows; `None` for `Handled::Directly`.
      pub action: Option<fn() -> Box<dyn Action>>,
      pub handled: Handled,
  }
  pub fn help_bindings() -> Vec<HelpBinding>;
  pub fn help_entries() -> Vec<HelpEntry>;   // help_bindings().map(|b| b.entry)
  ```

  The `keystroke` + `context` + `action` triple is what #98 needs to generate `bind_keys` from the
  table. Rows, **only what the GPUI app handles today**, in `DEFAULT_BINDINGS` order, ids, keys and
  labels verbatim from `keybindings.ts:173-350`, all `HelpGroup::Global`:

  | id | keys | label | keystroke (Windows) | context | action / handled |
  |---|---|---|---|---|---|
  | `search.open` | `Cmd+F` | `Terminal search` | `ctrl-f` | `Terminal` | `OpenSearch` (`focus/pane/search.rs:82`) |
  | `terminal.scrollUp` | `Shift+PageUp` | `Scroll terminal history up a page` | `shift-pageup` | `Terminal` | Directly (`focus/pane.rs:1298`) |
  | `terminal.scrollDown` | `Shift+PageDown` | `Scroll terminal history down a page` | `shift-pagedown` | `Terminal` | Directly |
  | `terminal.scrollToLive` | `End` | `Back to the live output (while scrolled into history)` | `end` | `Terminal` | Directly, while the live pill shows (`focus/pane.rs:1291`) |
  | `font.increase` | `Cmd+Plus` | `Increase font size` | `ctrl-=` (and `ctrl-+`) | `FocusShell` | `ZoomIn` |
  | `font.decrease` | `Cmd+Minus` | `Decrease font size` | `ctrl--` | `FocusShell` | `ZoomOut` |
  | `font.reset` | `Cmd+0` | `Reset font size` | `ctrl-0` | `FocusShell` | `ZoomReset` |
  | `perf.toggle` | `Cmd+Shift+P` | `Performance overlay` | `ctrl-shift-p` | `FocusShell` | `TogglePerf` |
  | `help.toggle` | `?` | `Show keybinding help` | `?` | `FocusShell && !Terminal && !Input` | `ToggleHelp` |
  | `worktree.select.1` … `.9` | `Cmd+1` … `Cmd+9` | `Select worktree 1` … `9` | `ctrl-1` … `ctrl-9` | `FocusShell` | `SelectLane1` … `SelectLane9` (`crate::rail`) |

  Not listed, because the GPUI app doesn't handle them yet: `worktree.prev`/`next`, `diff.open`,
  `project.prev`/`next`, `board.dispatch` (the board binds only the tag filter's Escape,
  `board/lane.rs:64-70`). So only `Global` is drawn, in this order: `Ctrl` `F`; `Shift` `PageUp`;
  `Shift` `PageDown`; `End`; `Ctrl` `+`; `Ctrl` `−`; `Ctrl` `0`; `Ctrl` `Shift` `P`; `?`; `Ctrl` `1`
  `–` `9`.
- **Coverage tests:** every `Handled::Binding` row's action has a binding for its `keystroke` in its
  context (`Window::bindings_for_action`, filtered by the keystroke), and every `Handled::Directly` row
  has a key-press test (Shift+PageUp scrolls the history; End returns to live while the pill shows), so
  the help can't list a key that does nothing.
- **Actions** (`gpui/app/src/focus/mod.rs`): `gpui_kit::actions!(focus, [ZoomIn, ZoomOut, ZoomReset,
  TogglePerf, ToggleHelp, CloseHelp])`, re-exported for `keymap.rs`.
- **Overlay (`gpui/app/src/help.rs`):**

  ```rust
  pub struct HelpOverlay { focus: FocusHandle, previous: Option<WeakFocusHandle>, sections: Vec<HelpSection> }
  pub enum HelpEvent { Close }
  impl HelpOverlay { pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self; }
  pub const KEY_CONTEXT: &str = "KeybindingHelp";
  ```

  `new` builds `sections = help_rows(&help_entries(), cfg!(target_os = "macos"))`, remembers
  `window.focused(cx).map(|h| h.downgrade())`, and focuses its own handle. The view draws a full-window
  backdrop (`rgba(10,12,16,.62)`, `occlude`; GPUI has no backdrop blur, so it is skipped and recorded)
  centring the card, inside `deferred(..).with_priority(layers::MODAL)`. Card per the React style:
  width `min(480, 90% of the window)`, max height 80 % with `overflow_y_scroll`; title `Keyboard
  shortcuts`; a `✕` button with the tooltip and `test_text` `Close`; per section the group label and
  rows (keys column 130 px of chips, `Chip::Dash` drawn as a plain `–`); the footer `Press ` `?` ` or `
  `Esc` ` to close`. A backdrop click emits `Close`; the card's mouse-down stops propagation.
- **Focus (departure, recorded):** React leaves focus where it is and catches `Esc` with a window
  listener. The GPUI help **takes focus** in its `KeybindingHelp` key context, because GPUI routes keys
  through the focused element's context chain and a window-level listener would also see keys meant
  for the pane. On close the shell restores focus: if `previous.upgrade()` is `Some(h)` and the shell's
  own handle `contains(&h, window)` (a pane closed meanwhile fails this), `window.focus(&h)`, else
  `window.focus(&shell.focus)`.
- **Keys:**
  - `?` → `ToggleHelp`, bound as `"?"` in `FocusShell && !Terminal && !Input`. No `shift-/` fallback:
    GPUI's `Keystroke::should_match` tries the typed `key_char` first, and on Windows a keystroke with
    a `key_char` matches a binding for that character with no modifiers
    (`gpui-pre-0.3.14/src/platform/keystroke.rs:82-112`). The `!Terminal`/`!Input` parts work because
    `Not` evaluates against every prefix of the context stack, so it is false if `Terminal` is
    anywhere on the focused path (`gpui-pre-0.3.14/src/keymap/context.rs:288-295`).
  - In the `KeybindingHelp` context, `escape` and `?` → `CloseHelp` (deeper than `FocusShell`, so it
    wins over `ToggleHelp` while the help has focus).
  - The footer's `shortcuts` button opens it (`RailEvent::OpenHelp`; a second click while open does
    nothing, since the backdrop covers the rail).

### Rail changes

- `FooterButton::Perf` and `FooterButton::Shortcuts` emit `RailEvent::TogglePerf` and
  `RailEvent::OpenHelp` instead of calling `ui_stub` (`rail.rs:1036-1044`); `Settings` keeps its stub.
  With the rail as the window's root (`--view rail`), nothing listens, so those buttons do nothing:
  banners and overlays are shell-level, as in React.
- `RailEvent` gains `TogglePerf` and `OpenHelp`. `UiStub::TogglePerf` and `UiStub::OpenShortcuts` are
  removed.
- `RailView::set_perf_open(&mut self, open: bool, cx)` stores the flag and notifies when it changes.
  The perf button renders pressed as `.rail-perf[aria-pressed=true]` (`App.css:245`): label and icon in
  `accent-text` (`RailTheme.accent_text`), no background change.
- `rail_tests.rs:1286-1299` changes from asserting the two stubs to asserting `Settings` and
  `AddProject` stubs only, plus a new test that the two buttons emit the two events
  (`cx.subscribe` on the rail view).

### Shell changes (`gpui/app/src/focus/mod.rs`, `focus/app_overlays.rs`)

To keep merges with the diff viewer and the app shell small, the overlays go through **one module and
one field**:

```rust
// focus/app_overlays.rs
#[derive(Default)]
pub struct AppOverlays {
    pub perf: Option<(Entity<PerfOverlay>, Subscription)>,
    pub help: Option<(Entity<HelpOverlay>, Subscription)>,
}
impl AppOverlays {
    /// Absolute children of the body row, painted after the stage: the perf overlay. The diff
    /// viewer's overlay joins here, ordered before (below) the perf overlay (React z-40 < z-50).
    pub fn body_overlays(&self) -> impl Iterator<Item = AnyElement> + '_;
    /// Deferred, window-wide children: the help modal.
    pub fn window_overlays(&self) -> impl Iterator<Item = AnyElement> + '_;
}
```

- `FocusShell` (`focus/mod.rs:247-297`) gains `overlays: AppOverlays` and `banners: Entity<BannerStack>`.
- `render`: `topbar` → `self.banners.clone().cached(StyleRefinement::default().w_full())` → the body
  row (now `.relative()`; rail, stage or board, then `body_overlays()`) → `window_overlays()` →
  toasts.
- Actions on the root: `TogglePerf` → `toggle_perf`; `ToggleHelp` → `toggle_help`; `CloseHelp` →
  `close_help`. Rail events: `TogglePerf` → `toggle_perf`, `OpenHelp` → `open_help`.
- `toggle_perf`: open → `cx.new(|cx| PerfOverlay::new(backend, cx))` with a subscription mapping
  `Close` → `toggle_perf` and `FocusSession` → the lane select above; close → drop it. Either way
  `rail.set_perf_open(self.overlays.perf.is_some())` and notify.
- `open_help` / `toggle_help` / `close_help`: create (taking focus) / drop (restoring focus as above).
- `BannerStack::new(backend, links, cx)` is created in `FocusShell::new` after `updates::init` has run.

### BannerStack (`gpui/app/src/banners.rs`)

```rust
pub struct BannerStack {
    backend: Arc<dyn Backend>,
    links: LinkOpeners,
    updates: Entity<UpdatesStore>,
    recovery: DaemonRecovery,                 // healthy until the seed
    agent: Option<AgentUpdatesSnapshot>,
    later: LaterMap,
    run: Option<(AgentRunEvent, u64)>,
    run_seq: u64,
    outcome_dismissed: bool,
    _observe: Subscription,                   // cx.observe(&updates, |_, _, cx| cx.notify())
    _events: Task<()>,
    #[cfg(test)] renders: u64,
}
```

It subscribes first, then reads `daemon_recovery()` and `agent_updates_status()` (each applied only
if no event of its kind arrived first). Events: `DaemonRecovery(r)` → `recovery = r`;
`AgentUpdatesStatus(s)` → `agent = Some(s)`; `AgentUpdateRun(e)` → `run_seq += 1; run = Some((e,
run_seq)); outcome_dismissed = false`; others ignored. Each applied change notifies. Render, top to
bottom: the recovery strip if `banner_visible`; the update strip if `updates.banner()` is `Some`; and
only when it is `None`, the outcome row (if `run` is `Updated` and not dismissed) then
`banner_rows(agent.as_ref(), &later)`. Agent rows' `update` disabled reason reads `recovery.phase`.

**Ids** (`gpui/app/src/ids.rs`): `RECOVERY_BANNER`, `RECOVERY_SPINNER`, `RECOVERY_RESUME`,
`UPDATE_BANNER`, `UPDATE_NOTES`, `UPDATE_INSTALL`, `UPDATE_DISMISS`, `AGENT_OUTCOME`,
`AGENT_OUTCOME_RESTART`, `AGENT_OUTCOME_DISMISS`, `agent_banner(cli)`, `agent_update(cli)`,
`agent_skip(cli)`, `agent_later(cli)`, `agent_copy(cli)`, `PERF_OVERLAY`, `PERF_CLOSE`,
`perf_sort(key)`, `perf_chevron(row_key)`, `perf_focus(row_key)`, `HELP_BACKDROP`, `HELP_CARD`,
`HELP_CLOSE` (string ids, `cli` the wire id, `key` `name`/`cpu`/`mem`/`io`). Every strip, button,
label and row carries `test_support()` and `test_text` of its visible text.

### Tests

All new logic ships with tests (AGENTS.md); no live herdr is touched.

- **Model** (`#[cfg(test)]` in each module): every ported TS test in the table above, names kept;
  plus `help_rows` (`collapses_worktree_select_into_one_row_at_its_position`,
  `keeps_table_order`, `drops_an_empty_group`), `key_chips` (`maps_symbols`,
  `uses_the_platform_modifier`), `name_cmp` (`is_case_insensitive_with_lowercase_first`,
  `is_not_numeric`), `banner_busy`, and wire round-trips: each wire type parses JSON shaped exactly like
  the Tauri serializer's test fixtures (`updater/mod.rs:976-1030`, `perf/mod.rs:349-399`) and
  re-serializes to the same value.
- **Backend (mock)** (`gpui/backend/src/mock_tests.rs`, written against `&dyn Backend` plus hooks):
  - `update_download_steps_progress_then_parks_ready` (5 progress events, phase Ready) on a
    `ManualTimer`; `a_download_in_ready_is_a_no_op`; `apply_moves_to_applying`;
    `a_failed_download_stays_idle`; `a_failed_apply_stays_ready`; `apply_before_download_is_refused`;
    `update_status_seeds_the_current_state`; `update_check_emits_a_manual_status`
  - `skip_marks_the_version_skipped_and_emits`; `restart_returns_stopped_then_live_keys_across_projects_and_changes_nothing`;
    `finish_agent_run_emits_the_run`
  - `resume_now_releases_the_queue_into_resuming_and_the_tick_finishes_it`;
    `set_recovery_reaches_paused_and_await_headroom_and_the_tick_leaves_them`
  - perf: `no_samples_without_a_lease`; `first_sample_after_one_second_then_every_two`;
    `sampling_stops_when_the_lease_lapses`; `a_renewal_extends_the_lease`;
    `release_stops_at_once_and_clears_the_snapshot`; `scripts_active_is_false_after_a_lapse`;
    `rows_follow_the_sessions_with_resolved_project_names`; `history_keeps_150_samples`
  - `the_recovering_scenario_loads` (via the existing scenario loops)
- **App units:** `RailStore::key_for_resolved` (match, no match, first in display order);
  `perf_lease.rs`: the two ported `perfLease.test.ts` tests over a recording fake backend
  (`a_subscribe_waits_for_the_earlier_release`, `the_chain_continues_after_a_failed_call`), plus
  `renews_every_four_seconds_while_held` and `nothing_scheduled_without_a_holder`.
- **Headless GPUI** (`gpui/app/src/banners_tests.rs`, `perf_overlay_tests.rs`, `help_tests.rs`, and
  additions to `focus/tests.rs`; MockBackend with the script driver on the test executor, the manual
  clock, an activated window per the toasts friction note, frame callbacks through
  `window.simulate_next_frame` (FRICTION "Tests have no frame loop")):
  - **Banners:**
    - `no_banner_by_default`
    - `strips_stack_recovery_then_update_then_agent` (the agent row hidden while the update shows)
    - `the_agent_banner_returns_once_the_update_is_dismissed`
    - `install_downloads_then_applies_then_asks_to_quit` (action log `UpdateDownload`, `UpdateApply`,
      `Stub(QuitForUpdate)`; labels `Downloading 25%…` … `Restarting…`; the install button disabled,
      `Dismiss` absent while busy)
    - `a_failed_download_shows_the_error_tone_and_retry` (`Update failed: injected failure:
      UpdateDownload`), `retry_after_a_failed_apply_skips_the_download`
    - `dismiss_hides_only_that_version` (a newer version shows again; a manual `Available` clears it)
    - `updates_store_is_the_one_owner` (a second `UpdatesStore` reader sees the same state; a second
      `install` while installing logs nothing)
    - `a_manual_status_toasts` (`Keitora is up to date.` info; `Update check failed: …` error)
    - `release_notes_are_recorded_by_the_opener`
    - `a_failed_release_notes_open_toasts` (`Could not open release notes: …` as an error toast; a
      test `LinkOpeners` whose opener fails, or, if the recording opener cannot fail, the same text
      through the click handler's error path)
    - `agent_update_is_disabled_while_recovering_or_without_a_command` (tooltip text on hover via
      `gpui_kit::test::TestWindowExt::hover`), else records `UiStub::AgentUpdate(Claude)`
    - `skip_replaces_the_snapshot`, `a_failed_skip_toasts`, `later_hides_until_a_newer_release`
    - `copy_writes_the_guidance_and_toasts_copied`
    - `the_outcome_row_restarts_with_an_honest_toast` (zero-key and N-key texts; the row hides),
      `a_new_run_brings_the_outcome_row_back`
    - recovery: `each_phase_has_its_copy_spinner_count_and_label` (table-driven over the state machine
      above), `a_missing_reason_still_shows_count_and_button`, `paused_uses_the_solid_style` (reads
      the strip's background colour), `resume_calls_the_backend`, `a_failed_resume_toasts`,
      `herdr_not_found_hides_the_strip`; in `focus/tests.rs`, the offline test's new assertion
    - `a_banner_appearing_causes_at_most_one_pane_resize` (driven by `simulate_next_frame`; the
      pane's `FitStabilizer` commits only after two stable frames, `focus/pane.rs:1174-1180`, and a
      ~30 px strip may change no cell count)
  - **Perf:**
    - `opens_from_the_footer_and_the_chord_even_with_a_pane_focused`; `closes_from_x_footer_and_chord`
    - `the_footer_button_shows_pressed_while_open`
    - `samples_then_rows` (`Sampling…`, then rows after 1 s)
    - `the_lease_subscribes_renews_and_releases` (subscribe on open, renew at 4 s, release on close;
      close → reopen logs `PerfSubscribe`, `PerfUnsubscribe`, `PerfSubscribe`; afterwards
      `scripts_active()` is false and no GPUI timer is pending)
    - `sort_flips_and_new_keys_start_at_their_direction`; `a_collapsed_project_shows_its_count`;
      `worktree_and_other_rows_expand_to_processes`
    - `a_worktree_click_selects_its_lane` (and switches project for a non-active one);
      `an_unknown_project_does_nothing`
    - `reopening_resets_sort_and_expansion`
    - the ported `perf.toggle binding` pair: `perf_toggle_is_bound_to_ctrl_shift_p_in_the_shell`,
      `perf_toggle_toggles_the_overlay`
  - **Render counts** (a test-only `renders` counter on `BannerStack` and `PerfOverlay`, the pattern of
    `focus/pane.rs:424` and `board/row.rs:107`): with a non-busy update banner showing and the perf
    overlay open, typing ten keys into the focused pane and receiving its output doesn't re-render
    either; the overlay re-renders once per sample.
  - **Help:**
    - `opens_from_question_mark_with_the_rail_focused_and_from_the_footer`
    - `question_mark_in_a_pane_reaches_the_pane` (the pane's mock terminal receives `?`; no help)
    - `closes_on_escape_question_mark_backdrop_and_x`
    - `focus_returns_to_the_remembered_handle_or_the_shell`
    - `shows_the_title_close_label_and_rows_in_order` (the rows listed under the table)
    - `every_binding_row_is_bound_in_its_context`; `scroll_rows_work_by_key`
  - **Layers:** `help_paints_above_perf_and_below_a_toast`: with all three open, a click at a point
    covered by all three hits the toast; with the toast dismissed, the help card.

### Screenshots

One screenshot-only flag, `--demo <surface>:<variant>` (parsed in `cli.rs` into `Demo { surface,
variant }` enums, applied in `screenshot.rs` like `--toast-demo`, `cli.rs:442`, which stays as it is).
Every capture runs `--scenario normal --view focus --width 1280 --height 800 --theme {dark,light}
--demo <d> --screenshot gpui/results/screens/<surface>-<variant>-<theme>.png`, 13 demos × 2 themes =
26 files, each inspected against the React app's look. Demo setups (through mock hooks and the stores,
then `settle`):

| `--demo` | Setup |
|---|---|
| `banner:update` | `set_update_available("0.6.0", "https://example.com/releases/0.6.0")` |
| `banner:update-busy` | the above + `set_update_phase(Downloading, Some({20_000_000, Some(40_000_000)}))` + `UpdatesStore::install` with `delay(UpdateDownload, 1 h)` → `Downloading 50%…` |
| `banner:update-error` | the above setup without the phase, `fail_next(UpdateDownload)`, `install` |
| `banner:agent` | `set_agent_update` claude `Available { installed: "2.0.9", latest: "2.1.0", command: Some("claude update") }` |
| `banner:agent-guidance` | codex `Available { installed: "0.40.0", latest: "0.41.0", command: None }`, `install_kind: Some(Unknown)`, `guidance: Some("npm install -g codex@latest")` |
| `banner:agent-outcome` | `finish_agent_run(Claude, Updated { from: Some("2.0.9"), to: "2.1.0" })` |
| `banner:recovery` | `set_recovery` Resuming, reason `herdr server exited`, total 3, resumed 1 → spinner static, `1 / 3` |
| `banner:recovery-paused` | Paused, reason `Recovery paused after repeated failures`, one suspended item, `can_resume_now` |
| `banner:recovery-headroom` | AwaitHeadroom, reason `Waiting for memory headroom`, `can_resume_now` |
| `banner:stack` | `banner:recovery` + `banner:update` + `banner:agent` (shows the order and the hidden agent row) |
| `perf:open` | open the overlay, `perf_sample_now(40)` |
| `perf:expanded` | the above + collapse the second project, expand the first worktree and Other |
| `help:open` | open the help with the rail focused |

Checks that only a screenshot can make, each against a named capture:

| Check | Capture |
|---|---|
| sparklines stroke in the cell colour at 64×18, CPU floor | `perf:expanded` |
| bars, badges, the IO `—`, `resolving…` | `perf:expanded` |
| the fixed head (title, machine stats, column header) | `perf:open` |
| backdrop colour with the blur skipped | `help:open` |
| chips, the `Ctrl 1 – 9` row, row order | `help:open` |
| solid Paused style (`busy` fill, `on_accent` text, outlined buttons) | `banner:recovery-paused` |
| error tone, Retry | `banner:update-error` |
| guidance chip and copy button | `banner:agent-guidance` |
| strip order | `banner:stack` |
| the static spinner glyph (screenshots always run with reduced motion, `main.rs:171`) | `banner:update-busy`, `banner:recovery` |

They go in a parity file, `plans/0096-gpui-banners/parity.md`, written during implementation, along
with the recorded departures: fixed perf head, help takes focus, no blur, honest restart toast, toast
kinds, no copy-failure toast, `name_cmp` for `Intl.Collator`, busy spinner re-render until #91.

### Perf

Run `pwsh scripts/gpui-perf.ps1 --runs 3` before landing. No banner or overlay shows in any gated
suite, so the expected result is flat. A regression would mean the empty banner stack, the idle lease
task or the idle script driver costs something. Two **info-only** measurements, recorded in the parity
file, not gated: the perf overlay open in `large` (draw time per sample, idle CPU while open), and one
typing-suite run with a banner showing and the perf overlay open (the keystroke numbers should match
the plain run, which the render-count tests predict).

## Dependencies

- **The toasts task** (landed): `toast::show`, `toast::error`, `toast::failure`, `Toast::{info,
  success, error}`.
- **Loop order:** dialogs (#92, item 1) and the full keymap (#98, item 3) come before this task (item
  4). Checked at sequencing: #98 → see the help-rows seam; #92 → no change (our modal stays; if #92
  wraps the window in gpui-component's `Root`, Risk 5 applies).
- **No hard dependency on the dialog framework or the self-updater.** Each has a seam.
- **In-flight siblings (checked against their branches):**
  - **render budget (#91)** touches `toast.rs`, the shell's render and the pane spinner; if it lands
    first, rebase onto it **before building the spinner** and use its sprite approach
  - **diff viewer (#94)** adds a body-level overlay (`FocusShell.diff`, its D6); it joins
    `body_overlays()`, below the perf overlay (React z-40 < z-50); whichever lands second does the
    ordering
  - **app shell (#105)** owns the close guard and the quitting latch (`shell/close.rs`); the
    self-updater's "applying" guard reads `UpdatesStore`; `quit_for_update` lives in its `shell/`
    module if it has landed
  - **dialog framework (#92)** inherits the quit-ordering rule from `layers.rs`
- **Conflict minimisation:** the new trait methods sit in their own block at the end of the
  `Backend` trait (after `subscribe`, `backend.rs:233`); the shell gets one `overlays` field, the
  `banners` field and two calls; the CLI gets one `--demo` flag.

## Risks

1. **`?` on non-US layouts.** GPUI matches the typed `key_char`, so `?` works wherever the layout
   types `?`. On a layout whose `?` needs AltGr, Windows sets ctrl+alt modifiers; the Windows
   `key_char` path requires the binding to have no modifiers, which still matches. Recorded in FRICTION
   only if a layout fails in practice. Fallback if a layout does fail: match
   `key_char == "?"` in an `on_key_down` on the shell, guarded by focus (the cycle-0 alternative).
2. **Banner height changes resize the pane.** A banner appearing shrinks the stage, so the pane may
   resize. React does the same. The lazy sizing, the `FitStabilizer` and the resize-settle snapshot path
   (`88ec49ca`, `dc185367`) already handle it; the test asserts at most one resize.
3. **Duplicate recovery reads.** The banner reads `daemon_recovery` alongside the rail. On the real
   backend the two could disagree for one event. Both converge on the next event, which is acceptable
   for a status strip.
4. **Sparkline paint cost.** About 30 rows × 2 paths every 2 s is small. If the info measurement
   shows otherwise, cache each row's points by `at_ms`.
5. **Deferred help modal versus gpui-component `Root`.** If the dialog framework wraps the window in
   `Root`, a deferred element still paints by priority (the toasts friction note), and our 500 sits
   above Root's dialogs (`10 + n`) and popups (100).
6. **The spinner re-renders its banner while busy** until #91's sprite approach replaces it. Busy
   phases are short (a download, a restart); the render-count tests and the typing run use non-busy
   states.
7. **Script driver idle cost.** The driver waits a 250 ms step only while the sampler is active (the
   overlay open, or within 10 s of its lease); otherwise it awaits its channel. If it leaked a timer,
   the gated suites would show it; the `scripts_active()` tests guard it.

## Open questions (resolved)

1. **The help overlay: our own modal, or gpui-component `Dialog`?** *Decided: our own small modal at
   `layers::MODAL`.* React's cheatsheet isn't a Radix Dialog either (a custom `.kbd-backdrop`,
   `KeybindingHelp.tsx`), so parity points to a plain overlay, and the dialog framework is not a
   prerequisite of #96 in the completion plan (row #96 depends on toasts only,
   `gpui-poc-completion.md:66`).
2. **Where does updater state live?** *Decided: `Backend` trait methods for the wire (ADR 0001: one
   seam, mock and real adapters, a shared contract suite; P5), and one app-level `UpdatesStore` for the
   state* (refine finding R2), read by the banner, settings (#95), the close guard (#105) and the
   self-updater (#111). The wire types stay serde-compatible with today's updater (ADR 0002).
3. **How does an applied update quit?** *Decided: `update_apply` prepares and returns `Ok(())`; the
   app quits through `quit_for_update`, which goes through #105's quitting latch* (the app shell plan on
   its branch, "quit through the `quitting` latch (no prompt)"). This task records it and quits nothing.
4. **What does the agent banner's `update` do before the AgentUpdate dialog exists?** *Decided: record
   `UiStub::AgentUpdate(cli)`, with the disabled rule fully ported* — the rail's pattern for unported
   surfaces (`backend.rs:121-124`); the dialog belongs to #95 (`gpui-poc-completion.md:65`).
5. **What does `restart {cli} sessions` do before panes can restart?** *Decided: a recorded action
   with an honest toast*, because Tauri's command only emits `agent-updates://restart` and the panes
   restart themselves (`src-tauri/src/agent_updates/commands.rs:136-148`); the pane side is #97/#104
   (`gpui-poc-completion.md:67,90`).
6. **Where does the help's content come from?** *Decided: `help_rows()` over a provisional table that
   #98 replaces or owns; consume #98's table instead if it has landed* (loop order item 3 before 4,
   `gpui-poc-completion.md:166-167`; row #98 "plus a help overlay": #98 keeps this overlay rather than
   building a second one).
7. **Bind `TogglePerf` twice so a pane doesn't swallow it?** *Decided: no, once in `FocusShell`*
   (`focus/mod.rs:108-127`; the pane's re-binds exist to override the window root, `focus/pane.rs:
   153-168`).
8. **Bind `?` as `shift-/` too?** *Decided: no* (`keystroke.rs:82-112`, `keymap/context.rs:288-295`).
9. **Should the perf overlay get a gated perf suite?** *Decided: no; two info-only measurements.* The
   overlay is opt-in, and the P8 budgets are judged with every surface loaded but not every overlay
   open; the harness's 10 % gate stays on the default suites (`gpui-poc-completion.md:143`).
10. **The banner's text on the Preview channel?** *Decided: keep React's text.* ADR 0002 keeps the
    preview identity separate in the id and channel, not in the product name; a different string is a
    cutover-time decision for the user (P1, P7).
11. **Does the recovery banner read the rail store or its own subscription?** *Decided: its own
    subscription*, matching React's separate `useRecovery()`; the rail doesn't change (Risk 3).
12. **Banners and overlays with the rail as the window's root (`--view rail`)?** *Decided: no.* They
    are shell-level in React (`App.tsx:1462-1620`); the footer events have no listener there.
13. **The perf overlay's sticky header?** *Decided: a fixed head (title, machine stats, column
    header) outside the scrolling rows*, a recorded departure from React's scroll-away head
    (`App.css:2429,2549-2557`).

Nothing is left open, and nothing needs a `/prototype`: every remaining unknown (the `?` keystroke,
shell bindings under a focused pane, deferred priorities, the resize count) is settled by a test this
plan already lists.

## Complexity

**Medium, upper end (re-assessed after refine cycle 2).** About 24–28 files across three crates
(`model`: 5 modules; `backend`: the trait block, mock, the script driver, the fixture and scenario
table, tests; `app`: about 10 new or changed modules — `layers`, `updates`, `perf_lease`, `spinner`,
`banners`, `perf_overlay`, `help`, `keymap`, `focus/app_overlays`, the quit seam — plus the shell, rail,
store, ids, CLI, screenshots and tests). The work is still mostly ports with exact strings. It doesn't
reach "high": no new cross-crate system, no new rendering technique.

- **Skip Fracture.** The proposal is one surface family, and the stage files can follow its sections
  directly (models → backend + driver → stores and lease → banners → perf overlay → help → rail and
  shell → screenshots and perf).
- **Singletonize done in place** (refine cycle 2).
- **Keep a light Loss check** (a checklist pass against this proposal and both refine records).

## Refine cycle 1

Each finding from the fact-check (F) and the adversarial review (R), with the decision folded into the
design above. (Superseded details are marked → C*n*, see cycle 2.)

| # | Finding | Decision |
|---|---|---|
| F1 | A second Ctrl+Shift+P binding in `Terminal` is unneeded: shell bindings match with a pane focused (`focus/mod.rs:107-126`); the pane re-binds Tab/Ctrl+C only to override the window root (`focus/pane.rs:153-156`). | One binding in `FocusShell`; test that it works with a pane focused. Perf overlay "Key binding", OQ7. |
| F2 | `?` binds as `"?"` (`Keystroke::should_match` tries `key_char` first, `keystroke.rs:82-112`); `shift-/` is unneeded; `!Terminal && !Input` works because `Not` scans the whole stack (`keymap/context.rs:288-295`). | `"?"` only, fallback dropped; test that `?` in a focused pane reaches the pane. Help "Keys", Risk 1, OQ8. |
| F3 | Banner→resize can't promise exactly one resize: `FitStabilizer` commits after two stable frames and a 30 px strip may change nothing; tests need `simulate_next_frame`. | Test asserts "at most one resize", driven by `simulate_next_frame`. Tests, Risk 2. |
| F4 | `on_accent` is in `BoardColors`, not `RailTheme`; the warn colour is `RailTheme.busy`. | Recovery "View" (→ C20 for the accessor). |
| F5 | No reusable spinner exists (inline at `focus/pane.rs:1694-1704`). | #91 not on `gpui-poc` (checked); extract `spinner.rs` with a `reduce_motion` guard, pane untouched; #91 may replace its body; rebase first if #91 lands. "Spinner" section, Risk 6. |
| F6 | Who drains `LinkOpeners` requests? | The banner stack drains its own `PaneLinkOpener::take()` into `cx.open_url`, as `focus/pane/pointer.rs:468-480` does. |
| F7 | Help id is `search.open` (`keybindings.ts:213`); Ctrl+F is `Terminal`-only (`focus/pane/search.rs:82`). | Table row renamed and given the `Terminal` context. |
| F8 | Wrong P9 citation (P9 is vendored patch sets). | Removed from OQ1. |
| F9 | Loop order puts keymap (#98) before banners. | `help_rows()` provider seam; provisional table #98 replaces or owns; consume #98's if landed (checked at sequencing). |
| F10 | `MockBackend` has no executor. | A `MockBackend::scripts(timer)` driver spawned like the ticker (→ C13 for its clock and scope). |
| F11 | Mock recovery `reason = None`. | `set_recovery` scripts reasons and reaches Paused and AwaitHeadroom; `None` renders empty, as React's `{info.reason}`. |
| F12 | A `recovering` fixture changes `FIXTURES: [..; 3]` (`scenario.rs:22`). | Planned: `FIXTURES` → 4, `SCENARIOS` → 5. |
| F13 | Agent wire types: snapshot has `checked_at`, `stopped`, `running`; `guidance`/`install_kind` on the entry; `command` inside `Available`; GPUI needs `Deserialize`. | Model mirrors them with `Deserialize`; hook is `set_agent_update(entry)` (→ C1 for the map's name). |
| F14 | `agent_update_restart` only emits an event; panes restart themselves. | Recorded action, no pane effect until #97/#104; honest toast. OQ5 (→ C11 for the keys). |
| F15 | `select_lane` takes a registry key (`rail.rs:700-709`); React maps the resolved name (`App.tsx:1149`). | Shell maps resolved name → group → registry key; unknown name is a no-op; tested. |
| F16 | Help card details. | Title `Keyboard shortcuts`, `✕` with label `Close`, `<mod> 1 – 9` row, scroll/End rows included. |
| F17 | React's header: column header sticky, machine stats scroll away. | Departure recorded: fixed head. OQ13. |
| F18 | A `.cached()` zero-height view needs a style refinement to grow. | Cached with a full-width, auto-height `StyleRefinement`. |
| R1 | `layers.rs` must reflect gpui-component's real priorities. | Documented: dialogs `10 + n`, notifications `11 + n`, popups 100; `MODAL`/`TOAST` for our overlays only; QUIT becomes a rule for #92. |
| R2 | Updater state shouldn't live in `BannerStack`. | `UpdatesStore` (entity in a `Global`) owns the subscription and `installing`; banner observes. |
| R3 | `update_apply` must not quit by itself. | Prepares; quit via the quit seam through #105's latch; mock records `UiStub::QuitForUpdate` (→ C15, C18). |
| R4 | The lease must be app-level and serial. | `PerfLease` Global, one queue for the app's life (→ C14 for its shape). |
| R5 | Render cost of banners and the overlay. | Both `.cached()`; render-count tests while typing; one info-only typing run. |
| R6 | Help rows for directly handled keys; table shape for #98. | `Handled::Directly` rows with key-press tests; entries carry `context` and `action` (→ C9 for order, C22 for `keystroke`). |
| R7 | The GPUI help takes focus; React doesn't. | Departure recorded; focus returns to the remembered handle only if live, else the shell. |
| R8 | `offline.json` is Down/`server_exited`: the banner shows there. | → C4: no committed screenshot changes. |
| R9 | Conflict minimisation. | One overlays module and field (→ C2 for its name); trait block at the end; one `--demo` flag. |
| R10 | (covered by F5) | — |
| R11 | Test-plan gaps for screenshot-only checks and disabled tooltips. | Screenshot table maps each check to a `--demo` capture; tooltips via `TestWindowExt::hover`. |
| R12 | `update_check` / `agent_updates_check(force)` have no caller. | Kept on the trait, labelled as #95's seam. |

## Refine cycle 2

An adversarial verification of the cycle-1 revision against the code (every cited path and line
re-read) plus the Singletonize pass. C = a correction or clarification folded into the body; **D** =
a design change, with its justification. None is material: no scope, crate boundary or seam moved.

| # | Finding | Decision |
|---|---|---|
| C1 | The agent snapshot's map is `agents: BTreeMap<CliKind, AgentUpdateEntry>` (`agent_updates/mod.rs:126-133`, `ipc.ts:1629-1637`), not `entries`. | Architecture and model fixed; every wire type written out. |
| C2 | `focus/overlays.rs` would sit next to the existing `focus/overlay.rs` (the pane status overlay), an easy mix-up. | Renamed `focus/app_overlays.rs`, type `AppOverlays`. |
| C3 | The perf button's pressed style is `color: var(--accent-text)` with no background (`App.css:245-247`), not `tx-1` plus a background. | Rail changes fixed. |
| C4 | The committed `offline-{dark,light}.png` are rail-root captures (304×900) and don't change; the one shell test that opens `offline` asserts `contains` and keeps passing. | "Refresh the offline screenshots and shell tests" removed from scope; the test gains an assertion. |
| C5 | `plans/0105-gpui-app-shell.md` is on the app-shell branch, not on `gpui-poc`. | Cited with its branch. |
| C6 | Fixtures live in `gpui/backend/fixtures/`, not under `src/`; the scenario tests already loop over `FIXTURES`/`SCENARIOS`, and the CLI reads `SCENARIOS` (the cited CLI test doesn't count them). | Paths and the test list fixed. |
| C7 | `perf.test.ts` has 16 tests, not 17; `perfLease.test.ts` (2) was missing from the port table. | Counts fixed; both lease tests ported into `perf_lease.rs`. |
| C8 | Cycle 1 said name sorting would "match what the rail already uses"; the rail has no name collation. | `name_cmp` defined to match `new Intl.Collator()` defaults; tested; parity note. |
| C9 | The provisional help table listed `worktree.select` first; React renders in `DEFAULT_BINDINGS` order. | Table order fixed and the drawn order spelled out. |
| C10 | `UpdatesStore::dismiss(version)` didn't match React's `dismiss()` (the reducer dismisses the shown version). | `dismiss()`. |
| C11 | Tauri's restart returns the stopped plus live sessions of that CLI across every project (`mod.rs:572-595`), not the active project's. | Mock mirrors it. |
| C12 | The mock updater's phase rules were unstated. | State table copied from Tauri (`updater/mod.rs:327-435`): download in Ready is a no-op, a failed download stays Idle, a failed apply stays Ready. |
| **D13** | The cycle-1 driver kept a deadline queue and awaited a wake when empty, but `Timer` only offers `after(d)`: woken mid-wait, it can't know how much time passed, so lease and sample deadlines would drift. The updater's download also doesn't need it. | The driver advances in fixed 250 ms steps **only while the sampler is active** (all perf timings are whole steps) and awaits its channel otherwise; idle cost is unchanged. The download's 4 steps run in its own future on the mock's `Timer`, like `delay`. `scheduled_scripts()` becomes `scripts_active()`; a `perf_sample_now(n)` hook serves screenshots. |
| **D14** | The cycle-1 `PerfLease` had a separate renew timer cancelled by the last guard's drop, but `Drop` has no GPUI context to cancel a task. | One consumer task owns both the op queue and the 4 s renewal; the guard is a refcount plus a channel sender. A renewal is a subscribe, as in React. |
| C15 | `ApplyReady` carried no data. | `update_apply` returns `Ok(())`; `Ok` means staged. |
| C16 | React's provider toasts `toastFor` on every status event; cycle 1 left that to settings. | `UpdatesStore` toasts it, so the owner is complete; settings adds only UI. |
| C17 | `usePerfSnapshot` reads once on mount, and Tauri clears the snapshot when the sampler stops. | The overlay reads on open and on each event; the mock's release clears the snapshot and histories. |
| C18 | `quit_for_update(window, cx)` couldn't be called from the store, which has no window. | `quit_for_update(backend: &dyn Backend, cx: &mut App)`. |
| C19 | Dialogs (#92) also come before banners in the loop order. | Added to the sequencing checks; the design doesn't change. |
| C20 | `RailTheme` has `urgent` too, and `BoardColors` is reached through `RailTheme::derived().board`. | Accessors named. |
| C21 | The P5 contract suite doesn't exist yet. | Mock tests are written over `&dyn Backend` plus hooks, so the RealBackend task can lift them. |
| C22 | Coverage tests need the GPUI keystroke, which React's `keys` notation doesn't give. | `HelpBinding.keystroke` added. |
| C23 | GPUI's clipboard write cannot fail, so `Could not copy: …` has no trigger. | Dropped, recorded in parity. |
| C24 | Vague spots: no signatures for the Backend block, events, stores or entities; no mock numbers; no row generator; no demo setups; no test names. | All pinned in the body: signatures, constants, the row generator, a demo table (13 demos × 2 themes, file names) and test names per component. |
