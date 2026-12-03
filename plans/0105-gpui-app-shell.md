# 0105 — GPUI app shell

Branch `llm/andrew/keitora/0105-gpui-app-shell` off `gpui-poc`. Lane C. Row #105 in
`plans/gpui-poc-completion.md`. Later tasks in this lane: #111 self-updater, #106 packaging, #112
release (their needs are collected under **Hand-offs**).

## Goal

Give the GPUI app the behaviour of a real desktop app on Windows, under the preview identity
(ADR 0002), so it can be installed beside the Tauri Keitora without colliding with it:

1. **Single instance:** a second launch focuses the first window and exits.
2. **Saved window state:** position, size, maximised and monitor, restored at the next launch.
3. **Native OS notifications** for attention, with click-to-focus (window + lane), replacing the
   in-app fallback the toasts task (#90) left in `FocusShell::attention`.
4. **Taskbar badge** with the count of worktrees needing input.
5. **Close guard:** closing the window with live sessions asks "Quit anyway (sessions keep
   running)" / "Stop all & quit" / "Cancel", as the React `QuitConfirmModal` does, through an
   interim native prompt with a seam for the dialog framework (#92).

## Parity reference (what the Tauri app actually does)

Research (`plans/0105-gpui-app-shell/research/tauri-shell.md`) found:

| Behaviour | Tauri/React | Consequence here |
|---|---|---|
| Single instance | **None.** No plugin; a second launch starts a second process. | New behaviour, not parity. Modelled on tauri-plugin-single-instance's callback (unminimise, show, focus) and on `session_toast.rs::focus_target`. |
| Window state | **None.** Always 1100×760 at Tauri's default placement. | New behaviour. Modelled on tauri-plugin-window-state's defaults (position, size, maximised; monitor checked). |
| OS notifications | `useAttention` → `notify_session` → `tauri-winrt-notification` toast on Windows (`session_toast.rs`); title `Keitora — {wt}`, body = escalation body, else task title, else `needs attention`; click → `unminimize/show/set_focus` + `notification://activated {project, worktree}` → `selectLane`. Routing (`attention.ts:322-329`): **macOS and focused → in-app banner; everything else → OS toast** (so Windows toasts even while focused). AUMID = bundle id `com.keitora.dispatch`; dev builds borrow PowerShell's. | Port the rule and the strings. Background-project notifications (`bg_notifier.rs`) need the real backend: out of scope. |
| Badge | `setBadgeCount(n \| undefined)` = active project's worktrees that `needsInput` and aren't acknowledged; 0 clears. On Windows Tauri's badge is limited (overlay-based). | Windows overlay icon with the count. The acknowledgement rule is #100's; until then the count is the active project's attention map. |
| Close guard | `CloseRequested`: updater applying → prevent, no dialog. Else `!quitting && live > 0` → prevent + `QuitConfirmModal` (`Quit Keitora?`, `The daemon is holding {1 live session \| N live sessions}. Choose what happens when you quit.`, `Quit anyway` `(sessions keep running)`, `Stop all & quit`, `Cancel`). Keep → latch + exit; Stop → `client.shutdown()` + exit. `live = engine.running_count()`. Rust tests: `prevents_close_when_live_sessions_and_not_quitting`, `allows_close_when_no_live_sessions`, `close_guard_counts_the_engines_running_agents`, `allows_close_when_already_quitting`. | Port the decision, the strings and the three tests that are about the decision; the engine-count test belongs to the real backend. |

## What GPUI already gives us (gpui-pre 0.3.14, checked in source)

- `App::set_app_identity(id, name)` → `SetCurrentProcessExplicitAppUserModelID`; on first
  notification it registers `HKCU\Software\Classes\AppUserModelId\{id}` (`DisplayName`) so an
  unpackaged exe can toast. `App::show_system_notification(SystemNotification { tag, title, body,
  actions })`, `on_system_notification_response` (tag + action id), `dismiss_system_notification`.
  Implemented on Windows (WinRT `ToastNotificationManager`), macOS and Linux. The test platform
  records shown notifications and simulates responses.
- `Window::activate_window()` on Windows restores a minimised window, then `SetActiveWindow` +
  `SetFocus` + the synthetic-Alt foreground trick.
- `Window::window_bounds()` → `WindowBounds::{Windowed, Maximized, Fullscreen}(restore bounds)`
  from `GetWindowPlacement` (global logical px); `WindowOptions { window_bounds, display_id }`
  restores through `SetWindowPlacement` and falls back to the display's default bounds when the
  saved bounds aren't on it (`check_given_bounds`). `PlatformDisplay::uuid()` is stable per
  monitor device name.
- `Window::prompt(level, msg, detail, answers)` → a native `TaskDialogIndirect` on Windows;
  `App::set_prompt_builder` lets a custom renderer take over (the #92 seam). The test platform has
  `simulate_prompt_answer`.
- **No** taskbar badge or dock badge API.

## Scope

**In:** the five behaviours above for the focus/board shell window (the real app); preview
identity constants and data-dir resolution; moving the existing state file into the preview data
dir (with a one-time copy of the old one); two backend methods the close guard needs; mock support;
tests; a parity file; screenshots of anything drawn (nothing new is drawn in-window except the
badge, which is captured as a PNG of the generated icon).

**Out:** background-project notifications (real backend, #102/#115); the attention
acknowledgement rule (`nextAcknowledged`, #100); the React-styled quit dialog (#92); updater
"applying" guard (#111; a seam is left); macOS dock badge (no GPUI API; #107); installer
shortcut/AUMID registration and uninstall cleanup (#106); single instance on macOS/Linux beyond
compiling (macOS bundles are single-instance through LaunchServices; `on_reopen` activates the
window; Linux recorded as a follow-up).

## Architecture

A new `gpui/app/src/shell/` module holds the app-level glue; pure rules go to
`keitora_ui_model` so they are tested without GPUI:

| Piece | Where | Pure part (model) |
|---|---|---|
| Identity | `shell/identity.rs` | `PreviewIdentity { app_id, name, data_dir, instance_name }` from an injected env: data dir rule, live-home guard, instance name hashing. |
| Single instance | `shell/instance.rs` (Windows: named mutex + named pipe; elsewhere: always primary) | the wire message parse. |
| Window state | `shell/window_state.rs` + `StateFile` key `"window"` | `keitora_ui_model::window_state`: `SavedWindow` (de)serialise, `capture(WindowBounds kind, bounds, display uuid)`, `placement(saved, displays, default) -> Placement`. |
| Notifications | `shell/notify.rs` | `attention::route(is_macos, focused, os_enabled) -> Route`, tag encode/decode. |
| Badge | `shell/badge.rs` (Windows `ITaskbarList3::SetOverlayIcon`; elsewhere no-op) | `badge::count`, `badge::label` (`1`…`9`, `9+`), `badge::pixels(label, size)` (an anti-aliased disc + a built-in digit font as BGRA). |
| Close guard | `shell/close.rs` | `quit::should_prevent_close(quitting, live)`, `quit::prompt(live) -> QuitPrompt { title, detail, buttons }`, `quit::choice(index) -> QuitChoice`. |

`main.rs` builds a `ShellOptions` (which behaviours this run gets) and hands it to the shell
window. **Only a plain run** (`Options::persists()`) takes the instance lock, restores/saves window
state and posts OS notifications; screenshot, perf, seeded and demo runs keep today's behaviour so
the perf suites, parallel worktree runs and screenshots are unaffected. The close guard runs in
every shown focus/board run (perf runs never close the window by the user), with the mock's live
count.

## Technical design

### D1. Preview identity (ADR 0002)

- `APP_ID = "com.keitora.gpui-preview"` (Tauri: `com.keitora.dispatch`), `APP_NAME = "Keitora
  Preview"`. Set with `cx.set_app_identity` at startup for every shown run (cheap: one Win32 call;
  the registry key is written only when a notification is first shown).
- **Data dir** (`identity::data_dir(env)`):
  1. `KEITORA_HOME` set, absolute, and **not** the live home (`%USERPROFILE%\.keitora` /
     `$HOME/.keitora`, compared case-insensitively on Windows after normalising) →
     `<KEITORA_HOME>/gpui-preview/` (the sandbox home, P6). A `KEITORA_HOME` that is the live home
     is ignored, never written (R1).
  2. else `%LOCALAPPDATA%/com.keitora.gpui-preview/` (or `XDG_STATE_HOME`/`~/.local/state` as
     today's `state_file::path_from_env`).
  3. else no data dir: in-memory state, no instance lock.
- The state file moves to `<data dir>/state.json`. The first plain run copies
  `%LOCALAPPDATA%\keitora-gpui-poc\state.json` there when the new one doesn't exist (the old file is
  left in place). Temp/scratch/clip folders (`%TEMP%\keitora-gpui-poc\…`) and the herdr fork build
  dir are not data and stay where they are.
- **Instance name** = `keitora-gpui-preview-{fnv1a64(normalised data dir):016x}`: the installed
  preview, a sandbox dev run and another worktree's sandbox run each get their own lock, and none
  collides with the Tauri app (which takes no lock at all).

### D2. Single instance (Windows)

- Before `gpui_kit::application()`: `CreateMutexW(Local\{name})`. `ERROR_ALREADY_EXISTS` → this is
  the second instance: `AllowSetForegroundWindow(ASFW_ANY)` (the launcher owns the foreground
  right), connect `\\.\pipe\{name}` (`WaitNamedPipeW` up to 2 s, a few retries while the primary is
  still starting), write `activate\n`, exit 0. If the pipe can't be reached, exit 0 anyway with a
  stderr line (never open a second window against the same data dir).
- The primary keeps the mutex handle for the process lifetime and serves the pipe on a std thread
  (spawned after the window opens, off the first-frame path): each connection's line goes over an
  `async_channel` to a foreground task that calls `window.activate_window()` on the shell window.
  The pipe is created with a default DACL plus `PIPE_REJECT_REMOTE_CLIENTS`.
- Non-Windows: `acquire()` always returns primary; `cx.on_reopen` activates the window (macOS dock
  click).

### D3. Window state

- Saved under the state file's `"window"` key: `{ "x", "y", "width", "height", "maximized",
  "display": "<uuid>" }` (logical px, restore bounds). Fullscreen is saved as its restore bounds,
  not maximised. Saved when the close is accepted (before the window goes) and on app quit; a
  failed save goes to stderr (like the other state-file writes).
- Restore (`window_state::placement`): drop a saved value with a non-finite or tiny size
  (< 320×240) or one larger than 4× the target display; use the saved display if it still exists,
  else the primary; if under 64×32 px of the title strip intersects the display's visible bounds,
  recentre at the saved size clamped to the display. → `WindowOptions { window_bounds:
  Windowed/Maximized(bounds), display_id }`. GPUI's own on-display check stays as a second net.
- Cost: one `cx.displays()` call and the already-loaded state JSON before `open_window`.

### D4. OS notifications (replaces the in-app fallback)

- `FocusShell::attention` keeps the suppression rule, then routes each item:
  `route(is_macos, window_active, os_enabled)` → `InApp` when (macOS && focused) or `!os_enabled`;
  else `Os`. `os_enabled` = the run is a plain run (D1 identity set). In-app keeps today's
  `RailView::toast_attention`.
- OS: `cx.show_system_notification(SystemNotification { tag: "attention\u{1f}{key}\u{1f}{wt}",
  title: "Keitora — {wt}", body, actions: [] })`. The same tag replaces an earlier toast for that
  worktree (React posts a new one; replacing is kinder and matches the in-app key de-dup).
- One app-wide `cx.on_system_notification_response` registered at startup: decode the tag →
  `window.activate_window()` on the shell window → the same jump as the in-app click (select the
  lane through the rail; the shell shows Focus). An unknown tag only activates.

### D5. Taskbar badge

- The rail emits `RailEvent::Badge(usize)` when the active project's count of worktrees with
  `attention.is_some()` changes (computed in the store on each attention read and on project
  switch; 0 on a project with no read yet).
- Windows: `ITaskbarList3::SetOverlayIcon(hwnd, icon, "N worktrees need input")` with an icon
  built from `badge::pixels` at the small-icon size (`GetSystemMetricsForDpi(SM_CXSMICON)`), and
  `None` for 0. COM (`CoInitializeEx` apartment-threaded on the main thread, which GPUI already
  initialises) and the `ITaskbarList3` instance are created lazily on the first non-zero count.
  A failure (taskbar button not created yet) is remembered and retried on the next change.
- Uses the `windows` 0.62 crate (already in the tree through gpui-pre-windows) with
  `Win32_UI_Shell`, `Win32_System_Com`, `Win32_Graphics_Gdi`, `Win32_UI_WindowsAndMessaging`.
- macOS/Linux: no-op (no GPUI API); recorded for #107.

### D6. Close guard

- Two backend methods: `Backend::live_session_count() -> BackendFuture<usize>` (the engine's
  running count in the real backend; the mock counts its sessions that are live) and
  `Backend::stop_all_sessions() -> BackendFuture<()>` (the real backend's `client.shutdown()`;
  the mock marks every session offline and records the call).
- `on_window_should_close`: if `quitting` → allow (existing pane shutdown runs). Else return
  `false` and spawn: read `live_session_count()`; `should_prevent_close(false, live)` false →
  close; true → `QuitPrompt` through the **prompt seam** `shell::close::ask(window, cx, prompt) ->
  Task<QuitChoice>`, today `window.prompt(PromptLevel::Warning, title, Some(detail),
  [keep, stop, cancel])` (native TaskDialog). Keep → latch + close; Stop →
  `stop_all_sessions().await` (a failure toasts `Could not stop sessions: {e}` and cancels the
  quit) then latch + close; Cancel/Escape → nothing. A second close while asking is ignored
  (GPUI forbids re-entrant prompts). "Close" = save window state, `FocusShell::shutdown`,
  `window.remove_window()`.
- Button labels: `Quit anyway (sessions keep running)`, `Stop all & quit`, `Cancel` (the React
  two-line button folded into one native label). Title `Quit Keitora?`; detail
  `The daemon is holding {1 live session | N live sessions}. Choose what happens when you quit.`
- #92 replaces `ask` (or installs a prompt builder) with its QuitConfirm dialog; #111 adds a
  "blocked while applying" check before the decision.

### D7. Startup cost

The only work added before the first frame: the mutex (µs), `set_app_identity` (one Win32 call),
the `"window"` key parse (the state file is already read for the font size) and `cx.displays()`.
The pipe thread, COM/taskbar and the AUMID registry write are all deferred. Verified with the
harness's `rail-startup-*`/`focus-startup-large` first-frame metrics (unchanged within the gate)
and by timing a plain run's pre-window shell work once (reported, not gated).

## Tests (TDD, per slice)

- Model: data-dir rule (sandbox, live-home guard incl. case/trailing-slash, LOCALAPPDATA, none),
  instance name stability/distinctness, window placement (restore, missing display → primary,
  off-screen → recentre, tiny/huge/NaN dropped, maximised kept, fullscreen saved as windowed),
  `SavedWindow` JSON round trip and tolerance of junk, route (4 cases), tag round trip incl. odd
  names, badge count/label/pixels (size, transparent corners, digit present), quit decision (the 3
  ported Tauri tests) + prompt text (1/N) + choice mapping.
- Windows-only unit tests: mutex acquire twice in-process with a unique test name → second is
  `Secondary`; pipe round trip (server thread receives `activate`); badge icon creation from pixels.
- Headless GPUI (test platform): attention with `os_enabled` posts a system notification with the
  title/body/tag and no in-app toast; macOS-focused routing goes in-app; a simulated response
  activates and selects the lane in Focus; badge events track the count across attention changes
  and project switch; close with 0 live closes; with live sessions it prompts and Keep/Stop/Cancel
  do the right thing (Stop calls the mock once; failure toasts and keeps the window); second close
  while prompting is ignored; window state saved on close and placement used at open (through
  `StateFile` in a temp dir).
- State-file migration copies once and never overwrites.

## Dependencies

#90 toasts (landed). Touches `gpui/backend` (two trait methods) — #102 RealBackend will implement
them. No #86-owned areas are touched.

## Risks

- **Toasts from an unpackaged exe.** GPUI registers the AUMID under HKCU; Windows may still show
  "Keitora Preview" without an icon until #106's shortcut. Live check owed to the human.
- **Foreground rights.** A second instance launched from Explorer has them and passes them on;
  launched from a terminal it may only flash the taskbar. GPUI's synthetic-Alt trick usually wins.
- **Overlay before the taskbar button exists** fails; retried on the next change.
- **Mock live count** makes the close guard prompt in every mock run with sessions: a plain dev
  run will ask on close. That is the parity behaviour; perf/screenshot runs never close by user.

## Open questions (resolved)

1. *Lock perf/screenshot runs too?* No: the perf harness and other worktrees open many windows
   in parallel; only plain runs are "the app".
2. *Where do the instance/pipe names come from?* The data dir hash (D1), so sandbox and installed
   runs coexist.
3. *Native prompt or an in-window interim dialog?* Native `window.prompt`: zero new UI, and GPUI's
   prompt-builder hook is exactly #92's seam.
4. *Replace or stack repeated OS toasts?* Replace by tag (D4).

## Hand-offs

- **#111 updater:** the installer relaunch must start after this process exits (the mutex is
  released at exit) or the new process will hand off to the old one and quit; quit through the
  `quitting` latch (no prompt) and block close while applying (seam in `shell/close.rs`).
- **#106 packaging:** NSIS Start-menu shortcut with `System.AppUserModel.ID =
  com.keitora.gpui-preview`; product name `Keitora Preview`; install dir distinct from Keitora's;
  uninstall removes `HKCU\Software\Classes\AppUserModelId\com.keitora.gpui-preview` and may leave
  `%LOCALAPPDATA%\com.keitora.gpui-preview\`. Identity constants live in `shell/identity.rs`.
- **#112 release:** none beyond #106's identity.
- **#92 dialogs:** replace `shell::close::ask`.
- **#100 attention:** apply `nextAcknowledged` to the badge count.
- **#107 macOS:** dock badge, notification permission, single-instance runtime check.

## Revisions after the refine pass (binding; these replace D1–D7 where they conflict)

Cycle 1: an adversarial read-only review against the code and GPUI source (2 blockers, 9
should-fix, nits). Verified as correct: `remove_window()` of the last window quits on Windows
(`QuitMode::Default`); GPUI hashes notification tags; the test platform has `displays()`,
`simulate_prompt_answer` and `simulate_close`; GPUI's main thread is already OLE-initialised.

- **V1. Data dir (was D1.1).** `KEITORA_HOME` is the Tauri app's override of the *live* home
  (`crates/keitora-tasks/src/home.rs`), so it never selects the GPUI data dir. The data dir is
  `KEITORA_GPUI_DATA_DIR` when set (absolute; the sandbox script, P6, sets it), else
  `%LOCALAPPDATA%\com.keitora.gpui-preview` (XDG fallbacks as today), else none. A
  `KEITORA_GPUI_DATA_DIR` that is inside the live home (`KEITORA_HOME` or `~/.keitora`, compared
  after `canonicalize` when the path exists, else lexically case-folded on Windows) is refused
  with a stderr line and the app runs without persistence (R1). The legacy-state copy runs only
  for the `%LOCALAPPDATA%` case.
- **V2. Instance key (was D1.3).** `fnv1a64(normalised data dir + "\0" + canonical exe path)`:
  plain runs from different worktrees' `target/` dirs never hand off to each other or to the
  installed preview; relaunching the same exe does. Two exes sharing a data dir may both run; the
  state file's key-merged writes make that harmless (recorded risk).
- **V3. Pipe first (was D2).** The primary creates the pipe right after taking the mutex, with
  `FILE_FLAG_FIRST_PIPE_INSTANCE` (a squatted name fails → no handoff server, logged) and
  `PIPE_REJECT_REMOTE_CLIENTS`; the accept loop runs on a std thread from then on and queues
  `activate` in a channel that the shell drains once its window exists. The secondary retries
  for up to 5 s. Its failure line goes to stderr only (accepted: there is no window to show it in).
- **V4. Startup measured for real (was D7).** `--startup-perf` runs (the harness's
  `rail-startup-*`, `focus-startup-large`) execute the same pre-window shell path as a plain run —
  identity, `cx.displays()`, placement from an empty in-memory state, the mutex and pipe under a
  pid-unique name — so the gated first-frame metric covers it. Nothing is saved in those runs.
- **V5. Badge source (was D5).** The badge is computed only inside `RailStore::watch_attention`,
  under the same "fresh attention batch, ready" gate as `AttentionWatch`, counting attention keys
  that are worktrees of the active project; a project change emits 0 until that project's first
  attention read. `RailEvent::Badge(n)` only on change.
- **V6. Response handler (was D4).** gpui-component's `init` registers the single app-wide
  notification response handler; the app uses none of gpui-component's notifications (its own
  `toast.rs` replaced them), so the shell replaces it **after** `gpui_kit::init`, documented at the
  call site, with a test that a simulated response reaches the shell. `os_enabled` means "a plain
  focus/board run"; the identity itself is set for every shown run. Headless tests call
  `set_app_identity` (the test platform drops notifications without one).
- **V7. Close guard (was D6).** No `live_session_count` backend method: the guard reads the rail
  store's `DaemonInfo.session_count` synchronously (the daemon's session count, which the mock
  keeps current). Tauri counts running *agents* (`engine.running_count`): flagged for #102. Only
  `Backend::stop_all_sessions` is added. A **busy latch** covers the whole flow (prompt and the
  stop await); any close while busy returns `false` without prompting (GPUI panics on a
  re-entrant prompt). Stop follows Tauri: a shutdown error is ignored and the app still quits.
  The prompt passes `PromptButton::Cancel("Cancel")` so Escape and the dialog's X cancel. The
  TaskDialog's caption is GPUI's fixed "Warning"; "Quit Keitora?" is its main text (parity note).
- **V8. Badge robustness (was D5).** `ITaskbarList3::HrInit` before use; `DestroyIcon` after
  `SetOverlayIcon`; a failed set is retried on a 2 s timer (at most 10 tries) as well as on the
  next change, since GPUI exposes no `TaskbarButtonCreated` hook.
- **V9. macOS reopen.** `on_reopen` is chained on the `Application` builder before `.run`.
- **V10. Window state edges (was D3).** Saved only when the close is accepted (no on-quit save).
  A window minimised from maximised is saved maximised (`WPF_RESTORETOMAXIMIZED` read from
  `GetWindowPlacement` on Windows). Display uuids come from the `\.\DISPLAYn` name and can change
  on replug; the primary fallback covers it. An explicit `--width`/`--height` overrides the saved
  state. `--view rail` runs get none of the shell behaviours (dev view). Maximise is tested in
  the model (the test platform is always windowed).
- **V11. Small fixes.** `RailView::jump_to` becomes `pub(crate)`. The `"window"` key is read
  with its own small loader like the other keys (D7's "already read" was wrong; the cost is one
  more small file read).
- **V12. Contract suite.** P5's shared Backend contract suite doesn't exist yet; the mock's
  `stop_all_sessions` gets mock tests, and #102 must implement the method (hand-off).

### Decisions taken at refine

| Question | Decision | Basis |
|---|---|---|
| Sandbox data dir selector | `KEITORA_GPUI_DATA_DIR`, never `KEITORA_HOME` | R1, P6, ADR 0002 (own data folder) |
| Lock scope | data dir + exe path | P7 (coexistence), parallel worktrees |
| Stop failure | ignore and quit (Tauri parity) | P1 parity |
| Live count | daemon session count from the store | simplest; real-backend nuance → #102 |
| Perf coverage | startup-perf runs the shell path | brief ("measure first frame with the harness"), P8 |

### Cycle 2 (a read-only check of V1–V12; binding)

- **V13 (fixes V4).** The rail startup suites run `--view rail`, which gets no shell (V10). Only
  `focus-startup-large` runs the shell's pre-window path; `rail-startup-*` stay the control. The
  pipe's accept thread is never joined, so `cx.quit()` paths exit as before.
- **V14 (fixes V5).** The store keeps `badge: usize`. It is set from the attention map (keys that
  are worktree names of the active project) only on a ready attention batch, and reset to 0 on an
  active-project change or while not ready (where `AttentionWatch` resets). The rail emits
  `RailEvent::Badge(n)` from a diff in its sync step, like `last_focus`, before the early return
  on empty attention news.
- **V15 (V7 edge cases).** The count is the poll's last daemon read: 0 before the first read
  (cold) and while disconnected, so such a close doesn't ask. Accepted: a plain close is the
  non-destructive choice (sessions keep running). `FocusShell` reads it via `RailView::store()`.
- **V16 (fixes V1/V2 paths).** `dunce::canonicalize` everywhere (no `\?\`); for a path that
  doesn't exist yet, canonicalise its deepest existing ancestor and append the rest; "inside the
  live home" compares path components (so `.keitora-x` is not inside `.keitora`), case-folded on
  Windows. The instance hash takes the case-folded, dunce-normalised data dir and
  `current_exe()`. Tested with verbatim-prefixed and sibling-named inputs.
- **V17.** The app has no user-facing quit action (no shortcut or menu; `cx.quit()` is only in
  the perf and drive runs), so every user quit goes through the close guard. A quit action, when
  the keymap task (#98) adds one, must route through the same flow.

### After the real backend landed (rebase onto it)

- **V18.** The state file follows the backend's home (`shell::StateChoice`): the mock's
  `state.json` in the data folder (with the one-time legacy copy), the live home's
  `state-live.json` beside it, or a real sandbox's own state file. The instance lock is keyed on
  that state file and the exe, so mock, live and sandbox runs of one build never hand off to each
  other. `KEITORA_GPUI_DATA_DIR` only moves the mock runs' data folder; the real backend's sandbox
  is `KEITORA_GPUI_SANDBOX`/`--sandbox` (its own guard). `RealBackend::stop_all_sessions` answers
  "not yet" until the real terminals task (#103) gives it sessions; the close guard quits anyway.
