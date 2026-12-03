# 0095 — GPUI port: the settings drawer

## Goal

Give the GPUI app (`gpui/app`) the React app's settings drawer (`src/components/SettingsDrawer.tsx`
and the sections it mounts) at parity, on the mock backend first (ADR 0001, P5), together with the
two dialogs that belong to it:

- **Appearance:** every theme the React app offers (`THEME_MODES`: System, Dark, Light and the eight
  named palettes), the terminal palette that follows the theme, and the terminal font size.
- **Providers:** the per-provider groups (paths, autonomy, the dispatch ritual) and the User
  section's default CLI.
- **Dependencies:** the doctor rows with install, upgrade, browse, restart-to-finish, re-check and
  the pinned herdr path; the **DepsUpgrade** dialog (and its "Replace existing herdr?" question);
  the **AgentUpdate** dialog.
- **Health:** the self-diagnostics panel.
- **The dispatch-step editor.**

Because the React drawer is one surface with one save path (the Project section's Save carries the
provider paths and the dispatch steps), the drawer is ported whole: Project, Appearance, User,
providers, the restart prompt, Daemon, Updates, Agent CLI updates, Dependencies, Health. The parity
file (`parity.md`) lists every element and its status.

**How to read this document.** "What React does" is the parity target. "Technical design" is the
contract. Strings in `code` are exact (the ellipsis is `…`, U+2026; the em dash `—`, U+2014).

## What React does (the parity target)

### The drawer (`SettingsDrawer.tsx`)

- A Radix `Dialog` drawn as a **left-anchored, full-height drawer**: `w-[420px] max-w-[92vw]`,
  `bg-bg-1`, a right border, shadow `8px 0 30px rgba(0,0,0,.4)`, over the modal backdrop
  (`MODAL_OVERLAY_CLS`, `bg-black/55`) at `--z-modal`. Escape and a backdrop click close it; the
  header has the title `Settings` (15 px, semibold) and a ✕ (`aria-label="Close settings"`).
- Opened from the rail's footer settings button, and from a lane's health glyph (which also
  scrolls to the Health section: `requestHealthSettings` / `takeHealthFocus`).
- **Seeding:** every open re-reads `get_settings` and seeds both form sections. A save re-reads and
  re-seeds only its own section, so unsaved edits in the other survive. `Loading…` before the first
  snapshot; a load error shows in the urgent tone.
- **Body order:** Project · Appearance · User · one group per provider (`CLI_KINDS`: Claude, Codex,
  Antigravity) · the shared restart prompt · Daemon · Updates · Agent CLI updates · Dependencies ·
  Health. Sections after the first have a top border and `pt-6`; titles use `sectionTitle`
  (12 px semibold uppercase, `tx-2`); field labels are 10.5 px uppercase `tx-3`; inputs are
  `bg-bg-3`, a line border, chip radius, 13 px.

### Project section

Read-only Name, Task DB path, Worktrees (`a, b` or `—`); `Re-discover worktrees` (opens the
WorktreePicker over the drawer; on done the project section re-seeds); an editable Worktrees
directory with a warning while it differs from the saved value; Archive days and Log retention days
(whole numbers ≥ 1, else the toast `Archive days and log retention must be whole numbers ≥ 1.`);
the project Diff base (kind select Auto / Upstream / Ref tip… / Fork point of…, plus a text field for
the last two; `buildDiffBase` turns an empty text into Auto); `Save project` (`Saving…`), toast
`Project settings saved.`; the commit-to-file box (`Commit to project file` / `Update project file`
/ `Committing…`, toast `Settings committed to keitora.toml.`).

### Appearance

A Theme select over `THEME_MODES` with `themeLabel` (`System`, `Dark`, `Light`, `Ayu`,
`Catppuccin`, `Gruvbox`, `Hacker`, `Nord`, `Solarized`, `SynthWave '84`, `Tokyo Night`) and the note
`System follows your OS light/dark setting. The named palettes are all dark.` The choice persists in
`localStorage["keitora.theme"]` (default `system`) and applies at once: the CSS tokens
(`themes.css` for a palette) and the terminal's ANSI palette (`TERMINAL_THEMES[themeKey]`, swapped
live in every pane). The terminal font size is **not** in React's drawer: it is the `Ctrl =` / `Ctrl -`
/ `Ctrl 0` shortcuts with a HUD (`fontSize.ts`: default 13, 8..=32).

### User

Default CLI buttons (`defaultCliButtons`: unavailable ones disabled with the title `{Title} not
found`, the selected one pressed even when unavailable), the note, `Save user` (`Saving…`, toast
`User settings saved.`); the Active project select (`(none)` placeholder when the active project
isn't listed); Registered projects rows (name, `active` chip, root; `Remove` disabled on the active
one with the title `Switch to another project first`, an inline Confirm/Cancel, toast
`Removed {name} from the registry.`); `Add project…` (the add-project flow).

### Providers (`ProviderSettingsGroup.tsx`)

Per provider: the not-found hint (`notFoundCopy`); `{Title} path (user default)`; `{Title} path
(project override)` (read-only without a committed `keitora.toml`, with the commit note); the
Dispatch ritual (the editor when the provider is available, else `Using Keitora's built-in dispatch
prompt.` / `{n} step(s) configured.`); the autonomy toggle (`Enabled`/`Disabled`, disabled when
unavailable) with its warning (`PROVIDER_COPY`), and the project-forces warning when the project's
file forces autonomy. A toggle persists at once (`set_skip_permissions`) and raises the shared
restart prompt when the persisted value differs from the seeded one (`Restart daemon` / `Later`).

### Dispatch-step editor (`DispatchStepsEditor.tsx`)

Ordered single-line inputs (placeholder `/clear, /workflow #{task_number}, …`), each with a drag
grip (`Drag to reorder`, pointer after 6 px, or the keyboard sensor) and a remove ✕ (`Remove line`);
`+ Add line`; the placeholders line. Empty list: `Using Keitora's built-in dispatch prompt.` The
editor re-seeds only when the steps from outside differ from what it last emitted. Saving trims and
drops blank steps (`buildProviderSaves`).

### Daemon, Updates, Agent CLI updates

- **Daemon:** `Reveal log in Finder` (when `log_path`), `Restart daemon` (the RestartDaemon confirm,
  then `Restarting…` until `restartOutcome` says success, failure or the 120 s fallback; toasts
  `Daemon restarted` / `Daemon restart failed: {reason}` / `Daemon restart is taking longer than
  expected`), `Stop daemon` with an inline confirm (`Confirm stop — {n} session(s) will be lost`).
- **Updates:** `Keitora {version}`, the auto-check toggle, `Check now` / `Checking…`, the status line,
  the install button with notes when available.
- **Agent CLI updates:** per CLI the status line (`entryStatusLine`), `installed · latest · via`
  (`installKindLabel`), the check interval (`parseCheckHours`, saved on blur or Enter), `check now`,
  `last checked …`.

### Dependencies (`DepsSection.tsx`, `deps.ts` `settingsModel`)

Rows from `deps_doctor` (herdr, git, each CLI): title, detail in its tone, the action button
(Install / Upgrade / Browse… / Restart to finish / Resolve), Browse… beside herdr, the path, the
install hint for a missing CLI; the running line; the failure with `Try direct download` and
`Copy details`; the manual commands; the herdr path with `Clear (use discovery)`; `Re-check`.
Rows reload when the run type, the pin or the floor type changes.

### DepsUpgrade dialog (`DepsUpgradeDialog.tsx`, `dialogModel`)

Opens on the backend's upgrade prompt or an Upgrade button; hard prompts have no Later; external
installs show the package manager's command; live sessions ask first (`upgradeConfirmCopy`, the
restart confirm). Install goes through DepsProvider's install, which first asks "Replace existing
herdr?" when `overwrite_target` is set (Replace / Keep it, install a copy / Cancel).

### AgentUpdate dialog (`AgentUpdateDialog.tsx`)

Steps preparing → (Windows, live sessions) ask → stopping → running → outcome, or error. Running
shows `Running <command>` and an embedded **TerminalPane** on the reserved update session; the
outcome comes from `agent-updates://run`; `restart {cli} sessions` on success; closing mid-run asks
(`interruptRunCopy`, `keep running` / `close anyway`); Escape belongs to the terminal while running.

### Health (`HealthSection.tsx`, `health.ts`)

Active findings grouped by project then worktree (`groupFindings`, `projectLabel`,
`worktreeLabel`), each row a severity dot, the check id, the message, `first seen … · last seen …
ago · Nx` (+ `· cleared …`), `fixed by: …`; `no issues` when none; a collapsed `recently cleared
(n)` group; `copy as JSON` (`statusJson`, toast `Copied health findings`). Ages re-render every 30 s.

## Architecture

```
gpui/model (keitora-ui-model)          pure rules + wire types, ported with their tests
  theme_mode.rs     ThemeMode, labels, resolve → ThemeKey
  settings.rs       SettingsSnapshot & save payloads (wire), form seed/save, provider copy,
                    build_diff_base, pos_int, default-CLI buttons
  dispatch_steps.rs the editor's row list (ids, edit/add/remove/move, reseed rule)
  deps.rs           + DepsStatus full snapshot, DoctorRow, settings_model, dialog_model,
                    overwrite_install, upgrade_confirm_copy, run_view
  health.rs         + group_findings, labels, status_json, clock_text, age_text
  agent_updates.rs  + entry_status_line, install_kind_label, parse_check_hours, the dialog rules
  recovery.rs       + restart_outcome, RESTART_FALLBACK
gpui/backend        Backend: settings/deps/daemon/agent-update methods + events; mock world
gpui/backend-real   not_yet for each new call (settings and deps are the deps/agent-updates
                    slice); health_list already real
gpui/app
  theme.rs          RailTheme per ThemeKey (palettes from themes.css), AppTheme global
  settings/         the drawer entity and one module per section, the dispatch editor
  dialog/deps_upgrade.rs, dialog/agent_update.rs, dialog/overwrite (in deps_upgrade)
  state_file.rs     + "theme", "updates.auto_check"
```

## Technical design

### D1. The drawer is an app overlay at its own layer

- `gpui/app/src/settings/mod.rs`: `SettingsDrawer` entity, created on open and dropped on close
  (React mounts the content only while open), held by the shell in `AppOverlays.settings` next to
  the help overlay, emitting `SettingsEvent::Close`.
- It paints as `deferred(..).with_priority(layers::DRAWER)` with `DRAWER = 5`: above the stage, the
  banners and the perf overlay, **below** gpui-component's dialogs (`10 + n`), so the dialogs it
  opens (restart confirm, DepsUpgrade, the worktree picker, add project) sit on top of it, as in
  React where they share `--z-modal` but mount later. The layer test gains `DRAWER` in its order.
- Layout: full-window backdrop (`rgba(0,0,0,.55)`, a click closes), a left panel 420 px wide
  (`min(420, 92% of the window)`), full height, `bg-1`, a right `line` border, the shadow; header
  row, then a vertical scroll body (`ScrollHandle`) with 20 px side padding.
- Keyboard: the drawer takes focus in its key context `SettingsDrawer` (Escape closes it) and the
  shell gives focus back on close, as the help overlay does. Escape inside an `Input` reaches the
  drawer (inputs never set `clean_on_escape`). The focus shell's guard that keeps backend events
  from moving the keyboard while a dialog is open also holds while the drawer is open.
- Opening: the rail emits `RailEvent::OpenSettings(SettingsSection)` instead of recording
  `UiStub::OpenSettings` (footer → `General`, health glyph → `Health`, which scrolls the Health
  section into view once its snapshot is drawn). A second open while open only re-targets the
  section. A rail-only window (no shell) keeps recording the stub.

### D2. The theme system covers every mode

- Model `theme_mode.rs`: `ThemeMode { System, Dark, Light, Palette(Palette) }`, `Palette` the eight
  names in React's order, `THEME_MODES` in React's order, `label`, `as_str`/`parse` over React's
  stored values (`"system"`, `"tokyonight"`, …), `ThemeKey { Dark, Light, Palette(Palette) }`,
  `resolve_key(mode, os_dark)`, `is_dark(key)` (every palette is dark), `terminal_key(key)` (the
  `TERMINAL_THEMES` key). Ports `theme.test.ts`.
- App `theme.rs`: `RailTheme::for_key(ThemeKey)` returns a `&'static` token set per key: Dark and
  Light as today; each palette is the dark set with `themes.css`'s overrides (bg0..bg3, line, tx1..3,
  accent, accent-dim, accent-2, accent-text, idle, busy, waiting, offline, urgent, plus the board's
  done/high/normal/low where `BoardColors` reads them) and the dark `.rail` selection tokens
  re-derived from the palette's accent (they are `var(--accent)` mixes in CSS). `derived()`,
  `diff()` and the board colours cache per key, not per `dark`.
- `AppTheme` global (`mode`, `key`): `RailTheme::of(cx)` reads it (falls back to gpui-component's
  mode when unset, so tests and the rail-only paths keep working). Applying a key sets the global,
  calls `Theme::change(dark|light)` for gpui-component, re-runs `dialog::init`'s overlay, and
  refreshes every window.
- System follows the OS: the shell observes the window appearance and re-resolves.
- Terminal palette: a pane resolves `terminal_key(key)` unless `--terminal-theme` pinned one; on a
  key change every pane swaps its resolved palette and repaints (no re-attach), as React's
  `TerminalPane` swaps `term.options.theme`.
- Persistence: `state.json` key `"theme"` (React's stored values), default `system`. `--theme`
  accepts every mode name and overrides the stored one for that run without saving (screenshots and
  perf runs stay deterministic). Today's `--theme dark|light` keep their meaning.

### D3. Font size in Appearance (a departure: an addition)

The Appearance section gains a `Terminal font size` row: `−`, the size in px, `+`, `Reset`, driving
the same state the zoom shortcuts drive (`termFontSize`, 8..=32, default 13). React has no such row
(only the shortcuts and HUD); the task row asks for font size here, so it is an addition, recorded
in `parity.md`.

### D4. The backend seam

New `Backend` methods, each mirroring a Tauri command (snake_case wire shapes from `settings.ts` /
`ipc.ts`):

| Method | Tauri command | Returns |
|---|---|---|
| `get_settings()` | `get_settings` | `SettingsSnapshot` |
| `save_project_settings(ProjectSettingsSave)` | same | `()`; emits `ProjectChanged` |
| `save_user_settings(UserSettingsSave)` | same | `()`; emits `ProjectChanged` |
| `set_skip_permissions(cli, bool)` | same | `()` |
| `set_agent_update_check_hours(u32)` | same | `()` (0 or clamped 1..=168) |
| `commit_settings_to_project()` | same | `()`; emits `ProjectChanged` |
| `daemon_shutdown()` | same | `()` |
| `reveal_daemon_log(path)` | the opener | `()` |
| `deps_doctor()` | same | `Vec<DoctorRow>` |
| `deps_recheck()` | same | `DepsStatus` |
| `deps_set_herdr_bin(Option<String>)` | same | `DepsStatus` |
| `deps_install(Option<DepsTier>, confirm_overwrite)` | same | `()`; progress by events |
| `deps_snooze_upgrade()` | same | `()` |
| `browse_for_herdr()` | the file dialog + `deps_set_herdr_bin` | `Option<String>` |
| `agent_update_live_sessions(cli)` | same | `Vec<UpdateSession>` |
| `agent_update_run(cli)` | same | `RunPlan { command, cwd }` |
| `agent_update_stop(cli)` | same | `()` |
| `agent_update_close()` | same | `()` |

Events: `Event::DepsStatus(DepsStatus)` (`deps://status`) and `Event::DepsProgress(DepsProgressEvent)`
(`deps://progress`); the store folds `DepsStatus` into its `Deps` slot (the rail's deps line already
reads it). `DepsStatus` grows the full snapshot's fields (`pinned_bin`, `prompt`, `live_sessions`,
`route`, `overwrite_target`, `manual`) with `#[serde(default)]`, so today's readers keep working.

- **Mock:** a settings world seeded per scenario (placeholder names), saves applied in memory and
  recorded as `Action`s; a scripted install run (stages on the mock timer, progress events, a
  scenario that fails with `Network` → `TryDirect`); the doctor rows derived from the world;
  `agent_update_run` answers a plan and, after a scripted delay, an `AgentUpdateRun` outcome.
- **Real:** every new method is `not_yet(..)` (settings, deps and agent updates are the
  deps/agent-updates slice; reveal and shutdown follow it). The drawer shows the load error
  (`unavailable: …`) in place of the form, and the Health section still works since it reads the
  shell's health store, not `get_settings`. Nothing on the real side writes any file.
- **Contract suite:** the new reads round-trip the mock's world; on the real adapter they answer
  `Unavailable`. A contract case asserts that.

### D5. The app's own settings

Only the app's own preferences live in its state file (ADR 0002's data folder, injected path, temp
dirs in tests): `"theme"` (new), `"termFontSize"` (existing), and `"updates.auto_check"` (the key
the self-updater task reads; the drawer writes it). Project and user config (keitora.toml, the
registry) only ever go through the backend seam, never a file the app opens itself.

The Updates section reads the updater through today's `Backend::update_status` / `update_check`
(the app's `updates.rs` store). The self-updater task moves those calls to an `Updates` seam; the
section talks to the app's store, not the backend, so that move touches one module.

### D6. Dialogs on the dialog framework

- **DepsUpgrade** (`dialog/deps_upgrade.rs`): `dialog_model(snapshot, forced, progress)`; opened by
  the app when the backend's prompt appears (once per prompt key, re-opened by `forced`), by the
  rail deps line's Upgrade (replacing `UiStub::Deps("upgrade")`) and the settings row. Hide/Later,
  Re-check, Copy details, Retry / Try direct download. Under live sessions the restart confirm with
  `upgrade_confirm_copy` opens first (queued behind it by the host).
- **Replace existing herdr?** (`confirm.rs`'s choice dialog): when `overwrite_target` is set, every
  install asks first; `overwrite_install` maps the answer.
- **AgentUpdate** (`dialog/agent_update.rs`): the step machine (`AgentUpdateStep`), ask on Windows
  only (`should_ask_to_stop`), outcome from `Event::AgentUpdateRun` newer than the run's start,
  `restart {cli} sessions`, the interrupt confirm. **Departure:** in place of the embedded terminal
  pane, a panel shows `Running <command>` and the outcome; embedding a live pane on the reserved
  update session belongs to the transfer/drive/agent-update flows task with the real terminals.
  Opened by the agent update banner's `update` (replacing `UiStub::AgentUpdate`).
- The drawer's `Re-discover worktrees` and `Add project…` open the existing picker and add-project
  dialogs; the Daemon section's restart uses `ConfirmOptions::restart`.

### D7. The dispatch-step editor

Model `dispatch_steps.rs`: `StepRows { rows: Vec<(u64 id, String)>, next_id, last_emitted }` with
`seed`, `reseed_if_changed(steps)`, `edit(i, text)`, `add()`, `remove(i)`, `move_row(from, to)`,
`texts()`; `trimmed(steps)` for the save. App: one `Input` per row (entity per row, keyed by id),
the grip drags the row with GPUI's `on_drag`/`on_drop` (a drop line between rows), and
`Alt+Up`/`Alt+Down` in a row's input moves it (the keyboard path React's sensor gives).

### D8. Health

Model: `group_findings`, `project_label` (`app`), `worktree_label` (`project-wide`), `status_json`
(what `keitora status --json` prints), `clock_text`, `age_text`, ported with `health.test.ts`.
App: the section reads the shell's health store (no extra backend read), ticks ages every 30 s only
while the drawer is open, `recently cleared (n)` toggles, `copy as JSON` writes the clipboard and
toasts.

### D9. Tests

- Model: ports of `settingsForm.test.ts`, `ProviderSettingsGroup.test.ts`,
  `SettingsDrawer.diffBase.test.ts`, `settings.test.ts` (wire shapes), `theme.test.ts`, the settings
  and dialog parts of `deps.test.ts`, the section parts of `health.test.ts` and `agentUpdates.test.ts`,
  `restartOutcome` from `recovery.test.ts`.
- Backend: mock tests for every new method; contract cases.
- App: rig tests (the focus rig): open from the footer and the glyph, Escape/backdrop/✕ close,
  focus restored; seed and save each section (recorded actions); theme switch changes
  `RailTheme::of` and the pane palette; the editor's add/remove/move/drag; deps actions and both
  dialogs' flows; health grouping and copy.
- Screenshots: `--settings-demo [general|health|deps]` with `--screenshot`, in dark, light and one
  palette; `--dialog-demo deps-upgrade|agent-update`.

## Scope

**In:** everything above. **Out:** the real backend's settings, deps and agent-update calls (the
deps/agent-updates slice); the live terminal inside the AgentUpdate dialog (the flows task);
accessibility names beyond what the dialog framework gives (the accessibility task); the onboarding
deps step (`DepsStep`'s onboarding use).

## Dependencies

The dialog framework (`gpui/dialogs.md`), the banners (agent update banner, updates store), the
keymap (zoom actions), the toasts. The self-updater task's seam (in flight): see D5.

## Risks

- **Theme plumbing is wide:** `RailTheme::of` is read everywhere; caches keyed by `dark` must move to
  the key, or a palette would draw with Dark's cached mixes. Mitigation: one test per cache.
- **Perf:** the theme global adds a lookup per render; the drawer exists only while open. Rail, board
  and focus suites run if the harness is free.
- **Input-heavy UI** in GPUI (many `Input`s): focus order and Escape routing need rig tests.

## Open questions (with recommendations, settled at refine)

- Q1. Port the whole drawer or only the listed sections? → Whole (one save path; parity reference).
- Q2. Where does the theme persist? → `state.json` `"theme"` (ADR 0002 data folder).
- Q3. Drawer as gpui-component `Sheet` or our own overlay? → Our own (D1): the host's one-dialog
  rule would make every dialog opened from the drawer close it.
- Q4. AgentUpdate's terminal → a command/outcome panel now; the live pane with the flows task.
- Q5. Font size in the drawer → yes, as an addition (D3).

## Refine cycle 1 — binding revisions

A read-only fact check and an adversarial review ran against this proposal and the code. Every
real finding is folded in below; **where this section and the sections above disagree, this
section wins.**

### Corrections of fact

- F1. `agent_update_stop(cli)` returns `Vec<UpdateSession>` (the sessions it stopped).
- F2. `Copy details` calls `deps_details` (a text blob) and toasts `Details copied`; added to the seam.
- F3. `daemon_restart`, `deps_restart_to_finish`, `agent_update_restart` already exist on `Backend`;
  they are reused, not added.
- F4. React's Stop daemon is `daemon_shutdown`; `Backend::stop_all_sessions` is the same
  `client.shutdown()`. The drawer reuses `stop_all_sessions`; no `daemon_shutdown` is added.
- F5. `worktree_label("")` is `project`; a named worktree is `@name`. `status_json` serialises the
  active findings only.
- F6. On the real backend `health_list` answers an empty list today (not real data); the Health
  section reads the shell's health store and so shows `no issues` there until a later slice.
  Recorded in `parity.md`.
- F7. Palettes also override `on-accent`, `warn`, `high`, `normal`, `low`, `done`, `line-2` and the
  scrollbar colours. `BoardColors` hardcodes the priority bars and `on_accent` today. `RailTheme`
  gains `on_accent`, `high`, `normal`, `low` (dark/light values equal today's hardcoded ones, so
  nothing changes for Dark and Light) and `BoardColors` reads them. `DiffColors` (`--diff-*`,
  `.tok-*`) has no palette override in CSS: a palette uses Dark's diff colours, as React does.
- F8. The selection tokens (`--sel-*`) for a palette are the dark `.rail` ones over the palette's
  accent (tint 10 %, edge accent 35 %), since palettes set `data-theme="dark"`.
- F9. The rail-only window has no shell; it keeps recording `UiStub::OpenSettings`.
- F10. The task row's "9 themes" is React's `THEME_MODES`: 11 modes (System + 10 looks). All are
  ported; `parity.md` says so.
- F11. The exact strings the proposal left out are taken from the React sources verbatim (diff base
  options `Auto (origin/main → main)`, `Upstream (@{upstream})`, `Ref tip…`, `Fork point of…`,
  placeholders `origin/release-5.2` / `develop`; `Restarting herdr — sessions will resume`;
  `Daemon not connected`; `Stop daemon — {n} session(s) will be lost`; `Checking…`; `herdr path`;
  `Found automatically`; `Restart herdr to finish?`; `Automatically check for updates`;
  `check every (hours, 0 = app start only)` with default 6). Section titles render uppercase.

### Design revisions

- R1. **No dialog opens from inside a dialog.** The host queues a second dialog behind the open one,
  so DepsUpgrade's live-session confirm and its "Replace existing herdr?" question are **steps
  inside the DepsUpgrade frame** (`DepsUpgradeStep::{Main, ConfirmRestart, ConfirmOverwrite}`),
  as AgentUpdate's interrupt confirm is inline. An install started where no dialog is open (the
  settings row, the rail's deps line) asks through `confirm.rs` (the overwrite choice, then the
  live-session restart confirm) in turn. A rig test drives each path.
- R2. **The real backend never stops a server.** Stop daemon uses `stop_all_sessions`, which the
  real backend already refuses with `no_private_server()`; the drawer toasts the refusal.
- R3. **Focus while the drawer is open.** The shell's `take_keyboard` checks the drawer first
  (before the dialog check): a backend event never moves focus out of it, and
  `keyboard_after_dialogs` hands the keyboard back to the drawer while it is open. Rig test: drawer
  → dialog → backend event → dialog closes → the drawer has focus, not a pane.
- R4. **Live palette swap.** `TerminalPane::set_theme(&'static TerminalTheme)` replaces `theme` and
  `resolved`, clears the reused snapshot, bumps the version and calls `changed()`, like
  `set_font_size`. The pump and the eager-present contract are untouched. The shell keeps the
  current terminal theme for new panes. A test asserts no row keeps the old palette.
- R5. **Caches by key.** `RailTheme` gains `key: ThemeKey`; `for_key` statics, `derived()`,
  `diff()` and `GroupView`'s cache (`group.rs`, today keyed by `dark`) all key on it. `.dark` stays
  for light/dark-only decisions. A test walks every pair of keys.
- R6. **gpui-component follows.** `theme::apply(key, cx)` sets `AppTheme`, calls
  `Theme::change(dark|light)`, then maps the palette onto the gpui-component colours our widgets
  show (background, foreground, border, input border, accent, muted, selection, popover, list
  hover, scrollbar), re-runs `dialog::init`'s overlay and refreshes windows; a no-op when the key
  is unchanged.
- R7. **Deterministic runs.** A run without a state file (screenshots, perf, tests) defaults to Dark
  unless `--theme` says otherwise; only a persisting run defaults to `system`. The OS appearance is
  injected (`os_dark`) so System is testable; the app observes it and re-applies. `theme` is read in
  the same state-file read as `termFontSize`.
- R8. **State that outlives the drawer lives in the shell.** A shell-owned `DepsController` entity
  holds the deps snapshot (fed by the store's `Deps` slot and `Event::DepsStatus`), the progress,
  the doctor rows, the install flow and DepsUpgrade's auto-open; the rail's deps line, the dialog
  and the drawer all use it (replacing `UiStub::Deps`). The daemon-restart tracking
  (`restart_outcome`, the 120 s fallback) and the agent-update dialog's opener also live in the
  shell. Saves run detached and toast through the toast host, so closing the drawer mid-save is
  fine. The drawer only views and asks.
- R9. **Project switch while open.** The drawer remembers the active project key it seeded from. On
  `ProjectChanged` it refreshes the snapshot; when the key changed it re-seeds the Project section
  and, if that section had edits, toasts `Project changed — unsaved project edits were discarded.`
  (a GPUI-side addition; React silently saves to the new project). The shell chords stay live.
- R10. **Render cost.** The drawer draws `.cached()` and each section is its own entity, so typing
  in one input re-renders that section only; Health ticks on its own. A counter test asserts typing
  in a drawer input renders no group, board card or pane.
- R11. **Browse is app-side.** A `FilePicker` global like `FolderPicker` (`prompt_for_paths`, files
  only, title `Choose the herdr program`) then `deps_set_herdr_bin(Some(path))`; failure toasts
  `Could not use that herdr: {err}`. No backend method.
- R12. **Errors are per section.** A failed `get_settings` replaces only Project, User and the
  provider groups with the error; Appearance, Daemon, Updates, Agent CLI updates, Dependencies and
  Health render from their own sources. On the real backend the theme can always be changed.
- R13. **Auto-check is the app's own.** The toggle writes `state.json` `"updates.auto_check"` (the key
  and default the self-updater reads), never the user `keitora.toml` (ADR 0002: the preview must not
  flip the Tauri app's flag). Departure recorded in `parity.md`. `agent_check_hours` stays a backend
  setting (`set_agent_update_check_hours`), as it belongs to the agent CLI scheduler.
- R14. **Diff base save.** A project save that changes the diff base also emits
  `DiffBaseChanged { key }` (mock; the real side is not_yet).
- R15. **Reveal log** is `reveal_daemon_log()` with no argument (the backend knows its log). It
  records in scripted runs.
- R16. **The seam stays flat on `Backend`** (the deps/agent-updates slice implements these same
  methods on `RealBackend`; its call shapes are matched when its plan lands). Every new method gets
  a contract case; on the real adapter they are `not_yet` (`Unavailable`), read through the suite's
  `ok_or_unavailable`.
- R17. **Step editor details.** Alt+Up/Down via `capture_action` on the row wrapper; drag reuses
  `drag.rs` helpers where they fit; rows are created with `update_in` (each `Input` needs a window).
- R18. **Font size row** calls the shell's zoom path (HUD + save), never the file directly.
- R19. `layers::DRAWER = 5` joins the order test; `dialogs.md`'s stale `11 + n` is corrected to
  `10 + n`.

### Coordination with the deps/agent-updates slice (binding; supersedes D4, F2, F4, R2, R16 where they differ)

That slice owns, and lands early as a shapes-only commit on `gpui-poc` (trait methods, model types,
mock implementations, `not_yet` on the real side): `deps_recheck`, `deps_doctor`, `deps_details`,
`deps_install`, `deps_snooze_upgrade`, `deps_set_herdr_bin`, `set_agent_update_check_hours`,
`agent_update_run`, `agent_update_close`, `agent_update_live_sessions`, `agent_update_stop`; the
events `DepsStatus`, `DepsProgress`, `AgentUpdateStop`, `AgentUpdateRestart`; the `DepsStatus`
growth and the types `DepsTier`, `DepsProgressEvent`, `DoctorRow`/`DoctorStatus`/`DoctorAction`,
`UpgradePrompt`/`PromptKind`, `UpgradeRoute`, `ManualRoute`/`ManualCommand`/`ManualReason`,
`RunPlan`, `AgentSessionsEvent`. **This task adds none of them**; it uses them once that commit is
on `gpui-poc` (rebase onto it). Until then, deps- and agent-update-dependent stages wait.

This task adds: `get_settings`, `save_project_settings`, `save_user_settings`,
`set_skip_permissions`, `commit_settings_to_project`, `reveal_daemon_log()` and
`daemon_shutdown()`. **`daemon_shutdown` on the real backend** answers `Unavailable` (it may only
ever act on the sandbox's or the app's own managed server, never the live herdr; until that managed
server exists it always refuses), with a test proving the refusal. Stop daemon calls
`daemon_shutdown` (React parity), not `stop_all_sessions`.

The rules over those types (`settings_model`, `dialog_model`, `run_view`, `overwrite_install`,
`upgrade_confirm_copy`) are this task's, in `gpui/model/src/deps.rs`, written after the types land.

## Refine cycle 2 — binding revisions to cycle 1

A second read-only review checked the cycle-1 revisions against the code. R1 held; these replace the
named revisions' details.

- C1 (R1). DepsUpgrade's steps follow `add_project.rs`'s flow entity (a `Step` the body switches;
  the builder reads it for the title, footer and `.busy()`). The overwrite choice uses
  `ConfirmOptions::alt`; its `#[expect(dead_code)]` goes once it has a real caller.
- C2 (R3). Order in `take_keyboard`: help → **drawer** → dialog; the drawer branch records
  `set_previous` and moves nothing, like help. `keyboard_owner` is unchanged.
  `keyboard_after_dialogs` hands a waiting handle to the drawer's `set_previous` while it is open.
  `close_settings` copies `close_help` (with the `self.focus.contains` guard).
- C3 (R4). `set_theme` sets `snap = None`, bumps `version`, calls `changed()` (new steps; not "like
  `set_font_size`"). The pane's hardcoded `ON_ACCENT` reads `t.on_accent`. Each terminal theme's
  distinct `key` invalidates the shaped-line cache through `frame_key`.
- C4 (R5). `RailTheme::of` reads the `AppTheme` key, falling back to `cx.theme().mode` without the
  global. `GroupView`'s `Cache` stores the key and compares keys.
- C5 (R6). `apply`: the app's own unchanged-key guard; `Theme::change(mode)` first (it reloads the
  mode's file), then **one** `Theme::update(cx, |t| …)` with the palette edits (background,
  foreground, border, input, ring, caret, muted/muted_foreground, primary/primary_foreground,
  accent/accent_foreground, popover/popover_foreground, list_active, list_hover, selection,
  scrollbar, tooltip) and `dialog::init`'s backdrop, never `global_mut`.
- C6 (R8). **One deps source:** the rail's store. A `DepsController` (shell-owned) reads
  `rail.read(cx).store()`'s deps and writes results back with `rail.update(|r, cx| r.apply(vec![
  Update::Deps(s)], cx))`; it never subscribes to backend events itself (the store folds
  `Event::DepsStatus`, which the deps slice adds). The rail reaches it by events up:
  `RailEvent::DepsAction(kind)`, with a host flag set by the shell (like `set_perf_open`); without
  it (rail-only) the rail keeps `UiStub::Deps`. **One restart path:** the drawer and dialogs call
  the rail's existing `restart` (its `restart_pending` and the store's requesting flag); the
  outcome tracking (`restart_outcome`, the 120 s fallback, the toasts) sits beside it in the rail.
- C7 (R10). Only the drawer root is cached, at a fixed size (absolute, `inset_0`, like the perf
  overlay), wrapped by the shell as `deferred(drawer.cached(style)).with_priority(layers::DRAWER)`
  (a test covers cached + deferred together). Sections are entities but not individually cached;
  a keystroke re-renders the drawer (not the rail, board or panes), and terminal output renders no
  drawer section. The counter test asserts exactly that.

### Open questions, settled

- Q1 → the whole drawer, built in slices (P1 parity on every surface; P12 one slice at a time):
  theme system → drawer shell + Appearance + Health → Project / User / providers / editor → deps
  and its dialogs → Daemon / Updates / Agent CLI updates / AgentUpdate.
- Q2 → `state.json` `"theme"` (ADR 0002); non-persisting runs default to Dark (R7).
- Q3 → our own overlay, for the entity lifecycle, cached rendering and the help overlay's focus
  pattern (the earlier reason was wrong: a Sheet is not one of the host's dialogs).
- Q4 → a command/outcome panel now; the live pane with the flows task (P4). The step machine is
  complete so the pane can drop in.
- Q5 → yes, through the zoom path, recorded as an addition.
