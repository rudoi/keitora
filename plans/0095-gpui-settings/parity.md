# 0095 — Settings drawer parity (GPUI against React)

React: `SettingsDrawer.tsx` (with its `DaemonSection`, `UpdatesSection`, `AgentUpdatesSection`),
`ProviderSettingsGroup.tsx`, `DispatchStepsEditor.tsx`, `DepsSection.tsx` (+ `DepsStep.tsx`'s
`ManualCommands`), `HealthSection.tsx`, `DepsUpgradeDialog.tsx`, `DepsProvider.tsx` (the overwrite
question), `AgentUpdateDialog.tsx`. GPUI: `gpui/app/src/settings/` (one module per section, `form.rs`
for the form state and saves, `mod.rs` for the drawer), `deps_ctl.rs`, `dialog/deps_upgrade.rs`,
`dialog/agent_update.rs`, `theme.rs`, over `keitora_ui_model::{theme_mode, settings, dispatch_steps,
deps, health, agent_updates, recovery}`.

Statuses: **ported** (same behaviour and copy), **departure** (different on purpose, with the
reason), **deferred** (to the named task), **addition** (GPUI only).

## Screenshots

`--settings-demo general|providers|daemon|health|deps` (the drawer over the focus view, scrolled to
that section) and `--dialog-demo deps-upgrade|agent-update`, with `--theme <mode>` and
`--screenshot`, on the mock backend at 1280×800 (the tall ones at 1280×1500 to see Appearance and
User below the fold). Kept under the session scratchpad, not committed.

| Capture | Themes |
|---|---|
| `--settings-demo general` | dark, light, catppuccin, solarized (+ tall: dark, light, catppuccin) |
| `--settings-demo providers` | dark, light |
| `--settings-demo daemon` (Daemon, Updates, Agent CLI updates) | dark, light |
| `--settings-demo deps` | dark, light |
| `--settings-demo health` | dark, light |
| `--dialog-demo deps-upgrade` | dark, light |
| `--dialog-demo agent-update` | dark, light |
| focus view (rail + pane), no demo | catppuccin, solarized |
| `--view board` | tokyonight |

### Checks only a screenshot can make

| Check | Capture | Verdict |
|---|---|---|
| Panel 420 px, `bg-1`, right line, shadow, header with 15 px semibold `Settings` and ✕ | every drawer shot | pass |
| Backdrop dims the window (`bg-black/55`) | drawer and dialog shots | pass. In light, an image preview can make the dimmed window look undimmed; the pixels say otherwise (light `bg-0` reads `(115,115,115)` under the backdrop) |
| Field look: `bg-3`, line border, chip radius, 13 px; read-only fields `bg-2` / `tx-3` | `general` in every theme | pass after the fix below |
| Section rules: a line above every section but the first, uppercase titles | `general` tall, `providers`, `daemon` | pass |
| Primary vs ghost buttons, the pressed default CLI, disabled Antigravity (not found) | `general` tall | pass |
| Palette tokens against `themes.css` | `general` / focus in catppuccin and solarized, board in tokyonight | pass: solarized drawer `#002b36` (`bg-1`), field `#234e57` (`bg-3`), accent `#b58900`; catppuccin's mauve accent with its dark `on-accent` |
| Deps row tones, the failure in urgent, mono commands and paths, the truncated pin | `deps` | pass after the fix below |
| Health dots by severity, mono check ids, `@ALPHA` worktree labels (uppercase, as React) | `health` | pass |
| DepsUpgrade with live sessions (the note, Later + Upgrade) | `deps-upgrade` | pass |
| AgentUpdate's outcome panel: `Running` + mono command chip, outcome text, `restart codex sessions` + `close`, 560 px | `agent-update` | pass |

### Found and fixed while looking

- **The drawer's selects didn't look like its fields.** gpui-component's `Select` draws its own
  input background and a larger text size, so the Diff base, Theme and Active project selects
  stood apart from the inputs (in the palettes most of all: catppuccin's select drew near `bg-1`
  beside `bg-3` fields). React gives `<select>` the same `field` class as its inputs. A
  `field_look` helper now styles both (`Select` is `Styled`, and its refinement lands after its
  own background).
- **`Install guide` was unreadable in light.** It drew `accent` (React's `var(--accent)`, the
  truck-yellow fill) on a light panel. It now draws `accent_text`, which equals `accent` in every
  dark theme and deepens in light. A small departure from React's literal token, recorded below.

## The drawer (`SettingsDrawer.tsx`)

| Element | Status | Notes |
|---|---|---|
| Left-anchored full-height panel, `w-[420px] max-w-[92vw]`, `bg-1`, right border, shadow | ported | `PANEL_W`, `max_w(92 %)` |
| Modal backdrop `bg-black/55`; a backdrop click closes | ported | the dialogs' `backdrop()` colour |
| Header: `Settings` (15 px semibold), ✕ with `aria-label="Close settings"` | ported | the ✕ is a `Role::Button` "Close settings" and the drawer's first keyboard stop |
| Escape closes | ported | the `SettingsDrawer` key context; an open select's list takes Escape first, as a native select does |
| Focus moves into the drawer and back on close | ported | to what had it while that is still live in the shell, else the shell (opened from the rail's settings button by the keyboard: back to that button) |
| Tab / Shift+Tab stay inside (Radix's focus trap) | ported | `focus_trap` on a wrapper; every control is a stop, in reading order (see Accessibility) |
| Opened from the rail footer's settings button | ported | `RailEvent::OpenSettings(General)` |
| Opened from a lane's health glyph, scrolled to Health | ported | `RailEvent::OpenSettings(Health)`; a second open only re-targets the section |
| Health scroll is `scrollIntoView({ behavior: "smooth" })` | departure | jumps (no smooth scroll in GPUI); lands at the viewport's top edge |
| Drawer layer: React's `--z-modal`, dialogs it opens mount later on top | ported | `layers::DRAWER = 5`, below the dialogs' `10 + n`, so the picker, the restart confirm, DepsUpgrade and Add project sit on it |
| Every open re-reads `get_settings`; a save re-seeds only its own section | ported | `form.rs` `Seed` |
| `Loading…` before the first snapshot | ported | |
| A load error replaces the whole body | departure | the error replaces only Project, User and the provider groups; Appearance, Daemon, Updates, Agent CLI updates, Dependencies and Health draw from their own sources, so on the real backend the theme can still be changed |
| Body order: Project · Appearance · User · providers · restart prompt · Daemon · Updates · Agent CLI updates · Dependencies · Health | ported | |
| Drawer re-reads the snapshot on a project or registry change while open | addition | React re-reads only on open and after its own actions |
| Project switch while open: unsaved Project edits are discarded with the toast `Project changed — unsaved project edits were discarded.` | addition | React keeps the edits and would save them to the new project |
| The drawer can open at Dependencies (`SettingsSection::Deps`) | addition | used by `--settings-demo deps` |
| Rail-only window (`--view rail`, no shell) | departure | keeps recording `UiStub::OpenSettings` (and `UiStub::Deps` for the deps line): there is no shell to host the drawer |

## Project

| Element | Status | Notes |
|---|---|---|
| `Project · {name}` title | ported | |
| Read-only Name, Task DB path, Worktrees (`a, b` or `—`) in `fieldRo` | ported | |
| `Scan this project's git worktrees…` + `Re-discover worktrees` | ported | |
| The picker over the drawer (an `absolute inset-0` overlay inside the panel, `bg-black/60`) | departure | the existing worktree picker dialog, above the drawer at the dialog layer; on done the snapshot is re-read (the Worktrees line follows) and the fields keep their edits, where React re-seeds the Project section |
| Worktrees directory (placeholder `~/.keitora/<project> (default)`) and its warning while it differs from the saved value | ported | |
| Archive days, Log retention days; the toast `Archive days and log retention must be whole numbers ≥ 1.` | ported | `pos_int` |
| Diff base kind select (`Auto (origin/main → main)`, `Upstream (@{upstream})`, `Ref tip…`, `Fork point of…`) and its text field (`origin/release-5.2` / `develop`); empty text → Auto | ported | `build_diff_base` |
| The diff base note | ported | |
| `Save project` / `Saving…`, toast `Project settings saved.` | ported | a diff base change also emits `DiffBaseChanged` (mock) |
| Commit box: both notes, `Commit to project file` / `Update project file` / `Committing…`, toast `Settings committed to keitora.toml.` | ported | |
| Save errors toast | ported | through the toast host, detached, so closing mid-save is fine |

## Appearance

| Element | Status | Notes |
|---|---|---|
| Theme select over `THEME_MODES` with `themeLabel` | ported | **11 modes, all ported**: System plus 10 looks (Dark, Light, Ayu, Catppuccin, Gruvbox, Hacker, Nord, Solarized, SynthWave '84, Tokyo Night). The task row's "9 themes" undercounts React's list |
| Applied at once: the CSS tokens, the terminal's ANSI palette in every pane | ported | `theme::apply`: `RailTheme::for_key`, gpui-component's colours, `TerminalPane::set_theme` live (no re-attach) |
| System follows the OS light/dark setting | ported | the window appearance is observed and re-resolved |
| The note `System follows your OS light/dark setting. The named palettes are all dark.` | ported | |
| Persisted in `localStorage["keitora.theme"]`, default `system` | departure | the app's `state.json` `"theme"` (React's stored values), per ADR 0002; a run without a state file (screenshots, perf, tests) defaults to Dark, and `--theme` overrides for one run without saving |
| `Terminal font size` row: `−`, `{n} px`, `+`, `Reset` | addition | React has only the zoom chords and their HUD; the row goes through the shell's zoom path (HUD + save, 8..=32, default 13) |
| `w-44` select | ported | |

## User

| Element | Status | Notes |
|---|---|---|
| Default CLI buttons (`defaultCliButtons`): unavailable disabled with the title `{Title} not found`, the selected one pressed even when unavailable | ported | |
| The note, `Save user` / `Saving…`, toast `User settings saved.` | ported | |
| Active project select, `(none)` placeholder when the active isn't listed | ported | switches through the rail's own switch |
| After a switch React re-seeds both sections | departure | the backend's `ProjectChanged` re-seeds the Project section (only when the project changed); unsaved User edits survive |
| Registered projects rows: name, `active` chip, root | ported | |
| `Remove` disabled on the active one (`Switch to another project first`), else `Remove from registry`; inline Confirm / Cancel; toast `Removed {name} from the registry.` | ported | |
| `Add project…` | ported | the rail's add-project flow (the dialog above the drawer) |

## Providers (`ProviderSettingsGroup.tsx`)

| Element | Status | Notes |
|---|---|---|
| One group per `CLI_KINDS` (Claude, Codex, Antigravity) | ported | |
| Not-found hint (`notFoundCopy`, Antigravity's own copy) | ported | |
| `{Title} path (user default)`, placeholder `(auto-discovered when empty)` | ported | never disabled, so a path can fix "not found" |
| `{Title} path (project override)`, read-only without a committed `keitora.toml`, with the commit note | ported | |
| Dispatch ritual: the editor while available, else `Using Keitora's built-in dispatch prompt.` / `{n} step(s) configured.` | ported | |
| Autonomy toggle (`Enabled` / `Disabled`, `PROVIDER_COPY` labels), disabled when unavailable, persisted at once (`set_skip_permissions`) | ported | |
| The warning line with the flag in `code` | departure | the flag (and `keitora.toml` in the project-forces line) is plain text in the wrapped line: GPUI text has no inline code run |
| The project-forces warning in `busy` | ported | |
| Shared restart prompt when the persisted value differs from the seeded one; `Restart daemon` / `Later`; toast `Restarting herdr — sessions will resume`; a failed restart keeps the prompt | ported | `Restart daemon` is the rail's one restart path (no confirm, as React) |
| When the prompt shows (React: the toggled CLI against its seeded value; any re-seed clears it) | departure | a fix of a bug React has too: it shows while *any* provider's persisted autonomy differs from what the running sessions use (the values at the drawer's open, or at the last restart from here). Save user, a remove or any re-seed keeps it; only Restart, `Later` or a fresh open clear it |
| A second autonomy click while the first set is in flight (React: sends the same value twice) | departure | a fix of a bug React has too: ignored until that provider's set settles |

## Dispatch-step editor (`DispatchStepsEditor.tsx`)

| Element | Status | Notes |
|---|---|---|
| Ordered single-line inputs, placeholder `/clear, /workflow #{task_number}, …`, 12.5 px | ported | one `Input` per row, kept by row id across edits |
| Grip `Drag to reorder` (pointer after 6 px) | departure | GPUI's drag with a drop line on the landing side; dnd-kit's animated sortable shift isn't drawn |
| Keyboard sensor (Space to pick up, arrows, Space to drop) | departure | `Alt+Up` / `Alt+Down` in the row's input move it, one step per press |
| Remove ✕ `Remove line` (hover urgent) | ported | |
| `+ Add line` | ported | |
| Placeholders line (`{task_number} {task_id} …` in mono `tx-2`) | ported | |
| Empty list: `Using Keitora's built-in dispatch prompt.` | ported | |
| Re-seed only when the steps from outside differ from what the editor last emitted | ported | `StepRows::reseed_if_changed` |
| Saving trims and drops blank steps | ported | `trimmed` / `buildProviderSaves` |

## Daemon

| Element | Status | Notes |
|---|---|---|
| `Live status, CPU, memory, and uptime are shown in the side rail.` | ported | |
| The daemon's `reason` in `busy` | ported | |
| `Reveal log in Finder` (when the daemon has a log); `Could not reveal log: …` | ported | label kept verbatim on Windows; `reveal_daemon_log()` asks the backend (no argument). **Real backend: refuses** (it holds no private herdr server), so it toasts |
| `Restart daemon` (title `Restart the daemon` / `Daemon not connected`, disabled before the first connect) → the restart confirm → `Restarting…` until `restart_outcome` | ported | the rail's one restart path: its confirm, its pending state; toasts `Daemon restarted` / `Daemon restart failed: {reason}` / `Daemon restart is taking longer than expected` after 120 s |
| `Stop daemon` (title `Stop daemon — {n} session(s) will be lost`), inline Confirm / Cancel and `Confirm stop — {n} session(s) will be lost` | ported | `daemon_shutdown`, once: `Confirm` is disabled until the call settles. **Real backend: refuses** (it never stops a server it doesn't own, the live herdr above all), toasting `Could not stop daemon: …` |

## Updates

| Element | Status | Notes |
|---|---|---|
| `Keitora {version}` (`…` before it is known) | ported | the app's `UpdatesStore` (the self-updater) |
| `Automatically check for updates` toggle, disabled when unsupported | ported | |
| Where the toggle is stored: React's user `keitora.toml` (`auto_check_updates`) via `set_update_auto_check` | departure | the app's own `state.json` `"updates.auto_check"` (default on), which the self-updater reads, never the user's `keitora.toml`, so the preview can't flip the Tauri app's flag (ADR 0002). The write is synchronous: the toggle flips on success and a failure toasts `Could not save setting: …` (React flips first and puts it back) |
| `Check now` / `Checking…` and the status line (urgent when failed) | ported | |
| Install button with its label and busy spinner, `Update failed: …`, the release notes box | ported | |

## Agent CLI updates

| Element | Status | Notes |
|---|---|---|
| Per CLI: title, `entryStatusLine` (or `not checked yet`), `installed · latest · via {installKindLabel}` | ported | the banner stack's agent update store |
| `check every (hours, 0 = app start only)`, `w-24`, saved on blur or Enter (`parseCheckHours`), an invalid value goes back, a failed save reverts and toasts `Could not save setting: …` | ported | `set_agent_update_check_hours` |
| The interval before (or without) a settings read (React: `?? 6`, which a blur then never saves) | departure | unknown: the field is empty under `—` and any valid value saves; on the real backend, whose settings read isn't there yet, a guessed 6 would hide the saved value |
| `check now` / `checking…` | ported | |
| `last checked {toLocaleString()}` | departure | `last checked YYYY-MM-DD HH:MM:SS` in local time (on Windows at the offset in force at that time, daylight saving included): GPUI has no locale formatting, and a fixed format is testable. Off Windows the drawer's times (here and in Health) show UTC until a local-zone source is added there |

## Dependencies (`DepsSection.tsx`, `settingsModel`)

| Element | Status | Notes |
|---|---|---|
| Rows from `deps_doctor` (herdr, git, each CLI): title (provider title for a CLI), detail in its tone, the action (Install / Upgrade / Browse… / Restart to finish / Resolve), Browse… beside herdr | ported | `DepsController` (shell-owned, so it outlives the drawer) |
| The path (mono, truncated), the install hint for a missing CLI | ported | |
| `Checking…` before the rows | ported | |
| Rows reload when the run type, the pin or the floor type changes | ported | only while the section shows: closing the drawer stops the reloads |
| Buttons disabled while a run is going | ported | |
| The running line with a spinner | ported | |
| Failure: text in urgent, the message in mono, `Try direct download`, `Copy details` (`deps_details`, toast `Details copied`) | ported | |
| Manual commands (`ManualCommands`): label, mono command box, `Install guide` | ported | the link draws `accent_text` (React: `--accent`, unreadable on light); a fix, see above |
| `herdr path`: the pin (mono `tx-2`) or `Found automatically`, `Clear (use discovery)` (toast `Could not clear the herdr path: …`) | ported | |
| `Re-check` / `Checking…` (toast `Re-check failed: …`) | ported | |
| Browse… (React: the Tauri file dialog + `depsSetHerdrBin`) | ported | the app's `FilePicker` (`Choose the herdr program`), then `deps_set_herdr_bin`; failure toasts `Could not use that herdr: …` |
| Restart to finish: asks `Restart herdr to finish?` with live sessions, else restarts | ported | the rail's restart path |
| Install with an overwrite target asks "Replace existing herdr?" first | ported | through `confirm.rs`'s choice (`ConfirmOptions::alt`), then the live-session confirm, in turn (no dialog is open here) |
| Real backend | ported | the deps calls are the deps slice's, already on the trunk; this task only calls them |

## Health (`HealthSection.tsx`)

| Element | Status | Notes |
|---|---|---|
| Active findings grouped by project, then worktree (`groupFindings`, `projectLabel` → `app`, `worktreeLabel` → `project` / `@name`, uppercase) | ported | |
| Row: severity dot, mono check id, message, `first seen … · last seen … ago · Nx` (+ ` · cleared …`), `fixed by: …` (+ ` at …`) | ported | each time in the local zone at its own offset (Windows; UTC elsewhere for now) |
| `no issues` when none | ported | **Real backend:** `health_list` answers an empty list today, so the section shows `no issues` there until the real health slice lands |
| `recently cleared (n)` collapsed group | ported | |
| `copy as JSON` (`statusJson`, the active findings), toast `Copied health findings` | ported | |
| `Could not copy: …` | departure | GPUI's clipboard write can't fail, so there is nothing to report |
| Ages re-render every 30 s | ported | only while the drawer exists (React's section also lives only while open) |

## DepsUpgrade dialog (`DepsUpgradeDialog.tsx`, `dialogModel`)

| Element | Status | Notes |
|---|---|---|
| Opens on the backend's upgrade prompt, once per prompt (`title|body`), and again from an Upgrade button | ported | the rail's deps line and the drawer's herdr row; replaces `UiStub::Deps("upgrade")` |
| 460 px, title, description | ported | |
| Hard prompt: no Later | ported | |
| External install: `This herdr came from a package manager. Upgrade it there:` + the command; `Re-check` | ported | |
| Live sessions note `Upgrading restarts herdr; running sessions resume afterwards.` | ported | |
| Running line with spinner; `Hide` in place of `Later` while running | ported | |
| Failure text and message; `Copy details`; `Retry` or `Try direct download` | ported | |
| Later snoozes (`deps_snooze_upgrade`); closing a hard prompt or mid-run only hides it | ported | |
| Upgrading under live sessions opens `RestartDaemonDialog` (`upgradeConfirmCopy`) over it | departure | a **step inside the same frame** (`Step::ConfirmRestart`, 420 px like the restart confirm): the dialog host queues a second dialog behind the open one, so a question never opens as a dialog of its own. Cancel goes back to the main step |
| The overwrite question (`DepsProvider`'s "Replace existing herdr?": Replace / Keep it, install a copy / Cancel) | departure | also a step in the frame (`Step::ConfirmOverwrite`), same copy and choices (`overwrite_install`); Cancel, Escape and the backdrop go back to the main step |

## AgentUpdate dialog (`AgentUpdateDialog.tsx`)

| Element | Status | Notes |
|---|---|---|
| Opened by the agent update banner's `update` | ported | replaces `UiStub::AgentUpdate`, through the shell |
| Title `Update {Name}` | ported | |
| Steps: preparing (`Starting the update…`) → ask (Windows, live sessions) → stopping (`Stopping {cli} sessions…`) → running → outcome, or error | ported | `AgentUpdateStep`; ask only on Windows (`should_ask_to_stop`) |
| Ask: the copy, `cancel` / `update anyway` / `stopSessionsLabel` | ported | |
| Error in urgent, `close` | ported | |
| `Running <command>` | ported | the command in a mono chip |
| The embedded `TerminalPane` on the reserved update session | deferred | to the transfer/drive/agent-update flows task (real terminals); the panel shows the command and the outcome, and the step machine is complete so the pane can drop in |
| Width 760 px | departure | 560 px: React's width is sized around the terminal pane, which isn't there |
| Outcome from `agent-updates://run` newer than the run's start; `Updating…` until then | ported | `Event::AgentUpdateRun` |
| `restart {cli} sessions` on success | ported | the banner's restart (a recorded no-op until pane restarts are ported, as in the banners' parity) |
| Closing mid-run asks inline (`interruptRunCopy`, `keep running` / `close anyway`) | ported | |
| Escape belongs to the terminal while running | departure | with no terminal, Escape and the backdrop mid-run ask the interrupt confirm, as `close` does |
| Closing after a run started closes the update pane (`agent_update_close`) | ported | once, however the dialog goes |
| Real backend | deferred | `agent_update_run`, `agent_update_close`, `agent_update_live_sessions`, `agent_update_stop` are `not_yet` until the agent-updates slice serves them; the dialog shows the error step |

## Accessibility (the accessibility task's settings-drawer checklist)

Through the app's toolkit (`gpui/app/src/a11y.rs`), as the accessibility task applied it to the
rail, the help overlay and the dialogs. Every role, name and flag is built only while a UIA
client reads the window's tree; the drawer is drawn through `a11y::cached_view`, so with no
screen reader it stays cached and idle frames render none of it. Narrator pass owed:
`plans/0108-gpui-a11y/narrator-smoke.md` §8.

| # | Checklist item | Status | Notes |
|---|---|---|---|
| 1 | The drawer a dialog named `Settings`, modal, focus in on open and back on close | ported | **departure in means:** the drawer is the app's own deferred overlay, not a gpui-component `Dialog` (D1/Q3), so it takes the help overlay's semantics: the panel is `Role::Dialog` named `Settings` with the toolkit's `a11y_modal()`; no patched `accessibility_label` needed. Focus handling was already the shell's |
| 2 | ✕ `Role::Button` "Close settings" | ported | a keyboard stop (`a11y::tab_stop`), the first |
| 3 | Section titles `Role::Heading` level 2; section nav as tabs | ported | every section title (Project · name, Appearance, User, each provider, Daemon, Updates, agent cli updates, Dependencies, health) is a level-2 heading named as written (the uppercase is only drawn). The drawer has no section nav, so no tab list |
| 4 | Toggles as switches with their state; Default CLI toggle buttons in a group | ported | auto-check and each provider's autonomy are `Role::Switch` named by their row's label (`Automatically check for updates`, the autonomy copy) with `aria_toggled`; the Default CLI buttons are toggle buttons (`aria_toggled`, React's `aria-pressed`) inside a `Role::Group` named `Default CLI`, the unavailable one disabled |
| 5 | Number fields named; invalid through the description | ported | archive days, log retention days and the check interval are named inputs; while a value isn't a whole number the input's description says so (`DAYS_INVALID`, `HOURS_INVALID`; AccessKit has no `aria-invalid`). gpui-component's `Input` took no description, so the patch sets `gpui-base/0002-input-description` and `gpui-component/0003-input-description` add one (`Input::aria_description`). Every other input is named by its label; a dispatch step is `Dispatch step N`, described by `Alt+Up and Alt+Down move the line.` |
| 6 | Read-only fields labelled, not Tab stops | ported | Name, Task DB path and Worktrees are read-only text fields (`Role::TextInput`, the toolkit's new `a11y_read_only()`, their value as the node's value) with no focus handle. **Gap:** a provider's disabled project-override input reads disabled but stays a stop: gpui-component's input state always tracks its own Tab-stop handle |
| 7 | Health severity glyph named by its severity | ported | each finding's dot is a `Role::Image` named `info`, `warn` or `error`; `recently cleared (n)` is a button with `aria_expanded` |
| 8 | Deps / agent update dialogs: the interrupt confirm; progress a polite live region | ported | **decision:** the interrupt confirm is an inline row of the AgentUpdate dialog, not a second dialog, and gpui-base's `AlertDialog` isn't used anywhere, so no name passthrough patch: the row takes React's own semantics, `Role::AlertDialog` named `Interrupt the update?` (React's `aria-label`) and described by its line. Polite live statuses (`Role::Status` named by the text, `a11y_live()`): AgentUpdate's `Starting the update…` / `Stopping … sessions…` and its `Updating…` / outcome line (React's `role="status" aria-live="polite"`), DepsUpgrade's running line, the Dependencies section's running line, and the Updates check's status line. Both dialogs are named and described by the frame (the patched gpui-component dialog) |
| 9 | Every control reachable by Tab in visual order; Tab trapped | ported | buttons, the ✕, the guide link, `+ Add line`, a step's ✕ and `recently cleared` are `a11y::tab_stop`s (one handle per control id, `settings::Stops`); inputs and selects are gpui-component's own stops. A test walks Tab from the ✕ through every stop and back, in reading order, never leaving the drawer. A disabled button stays a stop, saying it's disabled (as the rail's Restart). A control that goes away with the keyboard (Remove → Confirm / Cancel, Stop daemon → Confirm / Cancel) hands it to the drawer. **Not stops:** a step's drag grip (no keyboard action; Alt+Up / Alt+Down in its input move it). The two dialogs keep the dialog frame's rule (their buttons are not focusable; the surface keeps the keyboard), as every dialog the accessibility task named |
| 10 | A test per item; a Narrator pass | ported | `focus/tests/settings_a11y.rs` (1–7, 9), `settings/mod.rs` (the modal dialog, the heading level), `focus/tests/a11y.rs` (11), `focus/tests/deps.rs` and `focus/tests/daemon_updates.rs` (8), `a11y.rs` (the read-only flag). The Narrator pass is owed (`narrator-smoke.md` §8) |
| 11 | A cached drawer through `a11y::cached_view` | ported | `AppOverlays::window_overlays(a11y)`; tested: cached with no client (no renders across redraws and 20 idle frames), uncached at the same layout under a forced client |
| 12 | Stops through `tab_stop`, disabled through `a11y_disabled`, live through `a11y_live`, flags before `.test_support()` | ported | `Button::focus` / `a11y` / `toggled` in `dialog/frame.rs` |

## Real backend, in one place

| Call | Real today | What the drawer shows |
|---|---|---|
| `get_settings`, `save_project_settings`, `save_user_settings`, `set_skip_permissions`, `commit_settings_to_project` | `not_yet` (deferred to the real-backend settings slice) | the load error in place of Project, User and the providers; the other sections work |
| `daemon_shutdown`, `reveal_daemon_log` | refuse (no private herdr server) | the failure toasts |
| `health_list` | empty list | Health: `no issues` |
| deps calls, `set_agent_update_check_hours` | served by the trunk's deps/agent-updates slice (its own write rules) | the real rows and results |
| `agent_update_run` and friends | `not_yet` | the AgentUpdate dialog's error step |

Nothing on the real side writes a file for the drawer; the only file it writes is the app's own
`state.json` (`theme`, `termFontSize`, `updates.auto_check`).

## Departures (summary)

| Departure | Why | Until |
|---|---|---|
| Per-section load errors | the theme and the app's own sections must work while the real backend can't read settings | — |
| Theme and auto-check in `state.json` | ADR 0002: the preview never touches the Tauri app's settings | — |
| Questions as steps in one frame (DepsUpgrade) | the dialog host queues a second dialog behind the first | — |
| Worktree picker as a dialog over the drawer | the existing picker dialog; the drawer layer sits under dialogs | — |
| AgentUpdate without the terminal, 560 px, Escape asks | no live pane yet | the flows task |
| Dispatch drag without the animated shift; `Alt+Up/Down` for the keyboard | GPUI drag; no sortable sensor | — |
| `last checked` in a fixed format | no locale formatting | — |
| No smooth scroll to Health | no smooth scroll | — |
| `Install guide` in `accent_text` | React's `--accent` is unreadable on light | — |
| No `Could not copy` toast | the clipboard write can't fail | — |
| Toast kinds (success/info/error, React's are all urgent) | the toasts task's deliberate departure | — |
| The drawer's dialog semantics from the toolkit, not a gpui-component `Dialog` | the drawer is the app's own deferred overlay (D1/Q3) | — |
| The interrupt confirm as an inline `Role::AlertDialog` row | it is inline in React too; gpui-base's `AlertDialog` isn't used | — |
| A disabled project-override input stays a Tab stop | gpui-component's input state always tracks its own stop handle | a gpui-component patch, if it matters |
