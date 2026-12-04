# 0092 — GPUI dialog framework and six dialogs

Branch `llm/andrew/keitora/0092-gpui-dialogs` off `gpui-poc`. Row #92 in `plans/gpui-poc-completion.md`
(depends on #90 toasts; #93 Inspector/TaskForm, #95 settings and #108 accessibility build on it).
Research: `plans/0092-gpui-dialogs/research/{react-dialogs,gpui-dialog,gpui-stubs}.md`.

## Goal

A small dialog framework on gpui-component's `Dialog`, and six dialogs ported from the React app
that replace the GPUI app's "recorded confirm" stubs and the close guard's native prompt:
**Confirm**, **QuitConfirm**, **RestartDaemon**, **AddProject**, **WorktreePicker**,
**CreateWorktree**. Effects go through the `Backend` seam: the mock first; on the real backend only
what #102's skeleton has, else `not_yet`.

## What exists

- **React** (`react-dialogs.md`): every dialog is a Radix `Dialog` (focus trap, initial focus on the
  first tabbable, focus return, Esc/backdrop dismiss, role=dialog, aria-modal), no shared base,
  layer z 1500 under toasts (2500); QuitConfirm z 3000. No component tests exist (only copy helpers:
  `agentSwitch.test.ts`, `deps.test.ts`'s `upgradeConfirmCopy`, `xdgNotice.test.ts`).
  `ConfirmDialog` is a provider with `confirmDialog`/`choiceDialog` that **queues** FIFO.
  `WorktreePicker` is an inline card, not a dialog (in the add-project flow, the empty-project page
  and the settings drawer).
- **gpui-component 0.11** (`gpui-dialog.md`): the app already runs under base `Root` (gpui-kit's
  `open_window` wraps every window) and `gpui_kit::init` registers the component's `WindowState`.
  `window.open_dialog(cx, |dialog, window, cx| …)` / `open_alert_dialog`, `close_dialog`,
  `has_active_dialog`; builder: `title`, `content`/`child`, `footer`, `w`, `overlay_closable`,
  `keyboard`, `close_button`, `on_ok`/`on_cancel`/`on_close`. Focus trap (`focus_trap` + Root's
  Tab cycling), focus to the dialog on open and **restored** on close, Escape → cancel and Enter →
  confirm in key context `Dialog`. Dialogs paint at `deferred` priority `10 + id`, below popups
  (100) and the app's toast layer (1000), which matches React's order. Role `Dialog`/`AlertDialog`
  but **no accessible name**. A single-line `Input`'s Enter emits `PressEnter` **and** propagates to
  the dialog's Confirm.
- **GPUI app** (`gpui-stubs.md`): stubs `UiStub::Confirm(RemoveProject | RestartDaemon |
  RestartToFinish)`, `UiStub::AddProject`, `UiStub::NewWorktree { key }` (others stay for their own
  tasks: settings, perf, shortcuts, deps, new task). The close guard asks through
  `shell::close::ask` (`window.prompt`). Backend lacks onboarding, legacy import, worktree discovery,
  tracking and creation; `keitora-core` has them (`onboard`, `detect_legacy`, `migrate_legacy`,
  `discover_worktrees`, `set_worktrees`, `create_worktree`), but #102's skeleton has none.

## Scope

**In:** the framework (`gpui/app/src/dialog/`); the six dialogs; six `Backend` methods (mock +
`not_yet` real); removing the replaced stubs; `--dialog-demo` screenshots (dark + light);
`gpui/dialogs.md` (framework guide for #93/#95/#108); tests.

**Out:** other confirms the React app has whose surfaces aren't ported (transfer to Codex/Claude,
agent switch, XDG notice, herdr overwrite choice) — they arrive with their tasks through this API;
the settings drawer's picker host (#95); the empty-project page (rail parity); AccessKit labels
beyond what the framework sets (#108).

## Design

### D1. Framework: `dialog` module over gpui-component's `Dialog`

- `dialog::frame(dialog, spec) -> Dialog`: the app's chrome on gpui-component's `Dialog` (React's
  `bg-1`, line border, card radius, 20 px padding, shadow, width per dialog, `max_w 92%`), title
  15 px semibold `tx1`, description 12 px `tx3`, footer right-aligned `gap 8`; app buttons
  (`primary`, `ghost`, `outline`, `danger`) with ids. No close button (React has none, except
  AddProject's ✕).
- **Busy**: a dialog view reports `busy`; while busy the builder sets `keyboard(false)` and
  `overlay_closable(false)` and disables its buttons (React blocks Esc/outside while busy).
- **Enter**: Enter confirms through the dialog's `Confirm` action only; form views ignore
  `PressEnter`, so there is one submit path (no double fire).
- **Accessibility seam**: the frame gives its surface `.aria_label(title)` (the name gpui-component
  leaves out) and every control an id; #108 builds on these.
- **Layering**: dialogs below toasts (React order). QuitConfirm, React's topmost layer, sits under
  toasts too (a departure; toasts never cover the centre where it sits).

### D2. Confirm (`ConfirmDialog.tsx`)

`dialog::confirm(cx, ConfirmOptions { title, body, confirm_label, cancel_label = "Cancel", danger,
alt_label: Option })` → a future of `Choice { Confirm, Alt, Cancel }`. Esc/backdrop → `Cancel`.
**FIFO queue** (a `DialogCenter` global): a confirm asked while one is open waits for it, as React's
provider does. Body text keeps newlines. Footer order: Cancel, Alt, Confirm; confirm is outlined
accent, or urgent when `danger`. Width 460.

Wired: **Remove project** — `Remove {key}?` / "It is removed from Keitora's registry only. Files on
disk are not touched." / `Remove` (danger), replacing `Confirm::RemoveProject`.

### D3. RestartDaemon (`RestartDaemonDialog.tsx`)

`running_sessions_label(n)` (ported, tested) and copy: title `Restart daemon?` (or `Restart herdr to
finish?`), description `This interrupts {1 running session | N running sessions} in this project
mid-turn. Their agents resume afterwards with their conversation transcript kept.`, `Cancel` (ghost)
+ `Restart` (primary). Width 420. Replaces `Confirm::RestartDaemon` and `Confirm::RestartToFinish`
in the rail (the confirm-then-act flow stays).

### D4. QuitConfirm (`QuitConfirmModal.tsx`) — the close guard's dialog

`shell::close::ask` becomes this dialog: title `Quit Keitora?`, the session-count description, two
stacked full-width buttons — `Quit anyway` + muted ` (sessions keep running)` and `Stop all & quit`
(urgent) — and a right-aligned `Cancel`. Width 420. Busy disables all and blocks Esc/backdrop.
Answers resolve the same `QuitChoice` the guard already maps. `native_label` and the native prompt
go. The guard's re-entrancy latch stays.

### D5. Backend: six methods

`onboard_project(path) -> ProjectSummary`, `detect_legacy() -> Option<String>`,
`migrate_legacy() -> Option<ProjectSummary>`, `discover_worktrees(root) -> Vec<WorktreeCandidate
{ name, branch, path }>`, `set_worktrees(Vec<WorktreeEntry { name, path }>)`,
`create_worktree(name) -> String` (the created worktree's name, on the active project).
**MockBackend**: real state changes (a project added and activated with candidate worktrees; tracked
set replaced; a worktree appended), events (`ProjectChanged`, `WorktreesChanged`), action log,
`fail_next`/`delay`, and deterministic refusals (a path outside the mock's known roots; a duplicate
or invalid worktree name). **RealBackend**: `not_yet` for all six (the skeleton has none; the core's
functions use the process-wide registry, which a sandboxed run must not touch).

### D6. CreateWorktree (`CreateWorktreeDialog.tsx`)

Title `New worktree`, description `Enter a name for the new git worktree.`, label `NAME`, input
placeholder `my-feature` with initial focus, `Cancel` + `Create` / `Creating…`. Create disabled when
the trimmed name is empty or busy; Enter submits (through Confirm). While busy: input and Cancel
disabled, Esc/backdrop blocked, inline `Creating worktree… this can take a moment.` Success closes
and selects the new lane in Focus (React: `setSelected` + focus view). Failure shows the error inline
(urgent) and keeps the field. Fresh empty field on every open. Width 400. Replaces
`UiStub::NewWorktree` (the rail's pending-action switch-first flow stays).

### D7. WorktreePicker (`WorktreePicker.tsx`)

A view (`dialog::worktree_picker::Picker`) usable inside any dialog: loading `Discovering
worktrees…`; error `Could not discover worktrees` + message + `Retry` (+ dismiss); empty `No
worktrees found` / `No additional git worktrees were discovered under this project root.`; loaded
`Pick worktrees to track` / `Select the worktrees you want Keitora to manage.`, rows (checkbox, bold
name, branch, mono path), all pre-checked, `Track {n} worktree(s)` / `Saving…` (disabled at 0 or
saving), dismiss (`Skip for now` in onboarding, `Cancel` as a modal); save error inline. Hosted by
AddProject now; `dialog::open_worktree_picker` for #95's settings host.

### D8. AddProject (`AddProjectDialog.tsx` + `AddProjectFlow.tsx`)

Title `Add project` with a ✕ close; width 480; steps entry → checking → error → pick-worktrees:
`No project configured`, `Choose project folder…`, `Import existing task-config.json` (when
`detect_legacy` found one), `Cancel`; footnote `Found a legacy config at {path}`; `Checking folder…`;
error message + `Try again`. The folder chooser is `cx.prompt_for_paths` (directories) behind an
injectable `FolderPicker`, so tests answer it. Onboard success → the picker (onboarding variant);
legacy import success → closes. Esc/backdrop close at any step (React). Replaces `UiStub::AddProject`.

### D9. Stub cleanup

`UiStub::Confirm`, `Confirm`, `UiStub::AddProject`, `UiStub::NewWorktree` are removed; their tests
change to drive the dialogs. `fail_next(UiStub)` used to fake a declined confirm; tests now click
Cancel.

### D10. Screenshots and docs

`--dialog-demo confirm|quit|restart|create-worktree|add-project|picker` (screenshot only), dark and
light, inspected. `gpui/dialogs.md`: how to open a confirm, write a form dialog (busy, Enter,
initial focus), the ids and a11y conventions, layering, tests.

## Tests

Model/pure: `running_sessions_label`, quit copy (existing), the confirm queue, worktree-picker
labels (`Track 1 worktree` / `Track 3 worktrees`, dismiss label by variant), create-name trimming.
Backend: each mock method's success, refusal, events and `fail_next`. Headless GPUI per dialog: opens
with its texts; Esc and Cancel cancel; Enter confirms; busy blocks Esc and disables; focus starts in
the right place and returns to the trigger; the toast layer stays above; queue order; each replaced
flow end to end against the mock (remove project, restart daemon and restart-to-finish, quit keep /
stop / cancel / failed stop / second close, create worktree success and inline failure, add project
via folder → picker → track, legacy import, picker retry/empty/save failure).

## Risks

- **Priority drift**: gpui-component's dialog priority is `10 + id` with a window-lifetime counter;
  after ~90 dialogs a dialog would paint above popups, after ~990 above toasts. Recorded; an upstream
  report and a fix (priority from the stack index) are a follow-up.
- Removing `window.prompt` from quit means the guard's dialog depends on the window rendering; a
  frozen window can't show it (the native prompt could). Accepted (React has the same property).

## Revisions after the refine pass (binding; these replace D1–D10 where they conflict)

Cycle 1: an adversarial read-only review against the code and gpui-component's source (2 blockers,
9 should-fix, 3 nits), plus the test-rig prototype (`research/prototype-test-rig.md`: the focus rig
drives a component dialog by id, Escape, Enter, click; per-build `keyboard`/`overlay_closable`
toggles work after a rebuild). Verified: all three rigs open through `gpui_kit::open_window` (Root
present); reduced motion closes in one frame; only `MockBackend` and `RealBackend` implement
`Backend`; `ProjectChanged`/`WorktreesChanged` already route to re-reads; no app binding is global.

- **V1. Dialog host (blocker 1).** Most openers have no `Window` (`remove_project`, `restart`,
  `run_action` from backend-event tasks, `add_project`, the group hooks). A per-window **dialog
  host** owns the window's `AnyWindowHandle`; the rail and the shell register theirs when the window
  opens (`RailView::attach`/`host_toasts`, `FocusShell::new`), and every opener asks the host,
  which opens through `handle.update(cx, |_, window, cx| …)`. Openers return futures of the
  dialog's result.
- **V2. One app dialog at a time (blocker 2).** gpui-component's `close_dialog` closes the newest
  dialog, with no close-by-id. The host **serialises**: one app dialog open per window, the next
  one queued FIFO (React's confirm provider queues); each open dialog has a token, and an async
  completion closes only when its token is the current one. **QuitConfirm preempts**: it cancels
  whatever is open (that dialog resolves `Cancel`; a busy one's in-flight backend call still
  finishes, its result ignored) and drops the queue (resolved `Cancel`), then opens. Every result
  sender lives in the dialog's captured state, so a dialog that goes away resolves `Cancel`. Test:
  QuitConfirm over a busy CreateWorktree; the create finishing doesn't close QuitConfirm.
- **V3. Accessibility (replaces D1's claim).** gpui-component's `Dialog` exposes no accessible name
  (its base host is private, the surface is built inside `RenderOnce`): the dialog is exposed with
  role `Dialog` and no name. Recorded as a gap for #108 (a vendored patch forwarding
  `accessibility_label`, P9). The framework still gives every control an id and labels its own
  elements (`aria_label` on buttons and the input).
- **V4. Enter, per dialog (explicit `on_ok` everywhere).** Radix focuses the first tabbable, so
  React's Enter presses that: **Confirm** and **RestartDaemon** → Cancel; **QuitConfirm** → "Quit
  anyway" (its first button; non-destructive); **CreateWorktree** → submit (its input has the
  initial focus), re-checking empty and busy in `on_ok`; **AddProject** and **WorktreePicker** →
  nothing. Footer buttons are the app's own non-focusable elements, so a click and Enter can't both
  fire; inputs ignore `PressEnter`. Escape cancels everywhere unless busy.
- **V5. Busy lives in an entity.** `keyboard`/`overlay_closable` are read when the dialog builder
  runs, which is when the layer rebuilds; each form dialog's state is an entity the builder reads
  and whose `cx.notify()` rebuilds it. AddProject's ✕ still cancels while busy (React lets Esc close
  it at any step).
- **V6. FocusShell doesn't steal focus from a dialog.** `refresh`/`show_view` skip their
  `window.focus(..)` while `window.has_active_dialog(cx)`. Test: onboarding a project (which fires
  `ProjectChanged`) leaves focus in the dialog.
- **V7. Effects name their project.** `create_worktree(key, name)` and `set_worktrees(key, entries)`
  take the registry key (an attention toast can switch projects under an open dialog). "Select the
  new lane" becomes a **pending selection** applied when the `Read::Worktrees` after
  `WorktreesChanged` lands (as `run_action`'s pending actions do); tested to hold.
- **V8. Contract suite (P5).** `contract.rs`'s every-read test calls the six new methods and accepts
  `Ok` or `Unavailable` (`not_yet`). D5's reason corrected: `onboard_at` does take a registry; the
  real backend stays `not_yet` because #102's skeleton has none of these and the core's legacy
  migration and worktree calls work on the process-wide registry and `git`.
- **V9. Mock fixtures and validation.** Onboardable placeholder folders (`D:/repos/new-proj` with
  candidate worktrees; `D:/repos/empty-proj` with none), one path that isn't a directory and one
  without `.git`, refused with core's own messages; re-onboarding a registered root re-activates it.
  A model `validate_worktree_name` mirrors `keitora_tasks::create_worktree`'s rules (empty, `/`,
  `\`, `..`, leading `.`, duplicate) with tests; the mock refuses with its message. `set_worktrees`
  drops removed worktrees' sessions. `WorktreeCandidate` keeps `already_tracked`.
- **V10. RestartDaemon.** `restart_requesting` is set after the confirm (the dock doesn't read
  "Restarting…" while the user decides). The dialog takes `title`/`description`/`confirm_label`
  overrides (React's props; #95's upgrade confirm uses them).
- **V11. Per-window, and demos.** The host is per window (a confirm in one window never waits on
  another's); a closing window resolves its queue `Cancel`. `--dialog-demo` reduces motion (no
  mid-entrance capture), joins `run_mode()`/`persists()`; the quit demo opens the focus shell with a
  live-session scenario.
- **V12. Focus restore** goes to the previously focused handle (rail buttons aren't focusable), or
  nothing; tested that way.
- **V13.** No `max_w 92%` (gpui-component already clamps to the viewport).
- **V14.** The name input never sets `clean_on_escape` (Esc must cancel, not clear).

### Cycle 2 (feasibility of V1–V14; binding)

- **V15 (V1).** The host takes the window handle from `window.window_handle()` where the rail and
  shell are set up, and **always opens deferred** (a spawned task updating the handle), never inline
  inside a `RailView` update or `apply`, which would re-enter the leased entity or the window.
- **V16 (V2).** gpui-component's programmatic closes (`close_dialog`, `close_all_dialogs`) run no
  callbacks. The host resolves a preempted dialog's sender itself (`Cancel`) before closing it, and
  opens QuitConfirm after the close (focus restore handles close-then-open).
- **V17 (V6).** The guard covers every shell focus move a backend event can trigger: `refresh` and
  `show_view`, and also `open_diff`/`close_diff`.
- **V18 (V7).** The new lane's selection is a dedicated `ui.pending_select: Option<(key, name)>`,
  checked after each worktrees read and kept until the name appears available; dropped on a project
  change. The existing `Pending` (consumed on settle) isn't reused.
- **V19 (V8).** `every_read_resolves` gains the reads (`detect_legacy`, `discover_worktrees`); the
  mutating four run in their own contract test on a fresh world, accepting `Ok` or `Unavailable`.

## Sequence

1. Model rules (copy, picker labels, worktree-name check) — done.
2. Framework: the per-window host (queue, tokens, preemption, deferred opening), the frame and
   buttons, the Confirm dialog; Remove project wired; `FocusShell` focus guard.
3. RestartDaemon dialog; the rail's restart flow (requesting after confirm).
4. QuitConfirm in the close guard (the native prompt goes).
5. Backend: six methods, mock fixtures and events, real `not_yet`, contract tests; stub variants
   removed as their dialogs land.
6. CreateWorktree dialog + pending selection.
7. WorktreePicker + AddProject (injectable folder picker).
8. `--dialog-demo` screenshots (dark + light), `gpui/dialogs.md`, FRICTION notes.
