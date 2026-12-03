# Dialogs

How the app's dialogs work, for anyone adding one (the inspector and task form, the
settings page, accessibility). The code is `crates/keitora-app/src/dialog/`.

## What's there

| Dialog | Module | Opened by |
|---|---|---|
| Confirm (and React's `choiceDialog` second choice) | `confirm.rs` | Remove project; the restart confirms |
| Restart daemon / restart to finish | `confirm.rs` (`ConfirmOptions::restart`) | The offline card; the deps line with live sessions |
| Quit | `quit.rs` | The window close guard (`shell/close.rs`) |
| New worktree | `create_worktree.rs` | The group header's + and "New worktree…" |
| Add project, with the worktree picker | `add_project.rs`, `worktree_picker.rs` | The rail's +; the settings drawer's `Add project…` |
| The worktree picker on its own (`worktree_picker::open`) | `worktree_picker.rs` | The settings drawer's `Re-discover worktrees` |
| Task form (New / Edit task) | `task_form.rs` | The board's "+ New"; the task inspector's Edit |
| herdr upgrade, with its live-session and "Replace existing herdr?" questions as steps | `deps_upgrade.rs` | The deps controller on a backend prompt; an Upgrade button (the deps line, the drawer's herdr row) |
| Replace existing herdr? (the confirm's second choice) | `confirm.rs` (`ConfirmOptions::alt`) | An install started with no dialog open (the drawer's Install, the deps line) |
| Agent CLI update, with its stop-first question and the interrupt confirm as steps | `agent_update.rs` | The agent update banner's `update` (through the shell) |

All of them sit on gpui-component's `Dialog`, which brings the focus trap, focus moved into
the dialog and restored on close, the backdrop, and Escape → cancel and Enter → confirm in
the `Dialog` key context.

## The host: always open through it

Every dialog opens through its window's `dialog::Host` (`Host::for_window(window, cx)`),
never with `window.open_dialog` directly (`Keys::open_dialog` calls it for you):

- **One at a time.** gpui-component's `close_dialog` closes the newest dialog and has no
  close-by-id, so the host keeps one app dialog open per window and queues the rest, first
  in, first out (React's confirm provider queues the same way).
- **Tokens.** Each dialog has a `Token`. Its `Ctl` (`ctl.close(cx)`, `ctl.closed(cx)`,
  `ctl.is_current()`) only acts while that dialog is still the open one, so work that
  finishes late (a create landing after the user left) can't close a newer dialog.
- **Preemption.** `host.preempt(..)` cancels the open dialog and every waiting one, then
  opens. Only the quit dialog uses it.
- **Deferred.** Opening and closing run in `cx.defer`, outside whatever entity update asked.
  Most openers hold no `Window` (the rail's actions come from clicks on other entities and
  from backend events), and opening inline inside a `RailView` update would re-enter it.
- **Answers are oneshots.** Use `Reply::new()`; its sender lives in the dialog
  (`reply.release_with(&ctl)`). Any way the dialog goes without answering (preempted, dropped
  from the queue, its window closed, closed by Escape) reads as cancelled on the receiver.

The rail gets its host in `RailView::attach` / `host_toasts`, and `FocusShell::new` gives
the rail one too (a screenshot run never attaches). Without a host, an action that asks
first does nothing.

**Never a dialog from inside a dialog.** The host would queue it behind the open one, so a
question a dialog asks is a step of its own flow entity (DepsUpgrade's live-session and
overwrite questions); only an action started with no dialog open asks through `confirm.rs`.

## Writing a dialog

```rust
pub fn ask(host: &Host, cx: &mut App) -> impl Future<Output = Choice> {
    let (reply, rx) = Reply::new();
    host.open(Box::new(move |ctl, window, cx| {
        reply.release_with(&ctl);
        let keys = Keys::new();
        keys.open_dialog(window, cx, move |dialog, _, cx| {
            let f = Frame::new("Title", 420.).description("What it does.");
            // `frame` wires Escape, the backdrop and the host's close itself.
            frame(dialog, &f, &ctl, Some(body), Some(footer(buttons)), cx)
                .on_ok(..) // Enter: only when the dialog does something on it
        });
    }), cx);
    async move { rx.await.unwrap_or(Choice::Cancel) }
}
```

A button that answers and closes is `reply.answer(&ctl, value)`; a form whose state changes
outside a click is its own view (an entity) inside the body, as `create_worktree.rs`,
`add_project.rs` and `task_form.rs` are.

- **The builder re-runs** whenever the dialog layer renders. Keep state outside it: a
  `Cell`/entity for a busy flag, an entity view (`AddProject`, `Picker`) for a whole flow.
  An entity view notifies itself; a flag the builder reads needs a rebuild (`window.refresh()`
  in a click, `ctl.refresh(cx)` from a task).
- **`frame`** (`frame.rs`) gives the app's chrome: `bg-1`, a line border, the card radius,
  20 px padding, a shadow, centred; a 15 px title and a 12 px description; a ✕ only with
  `Frame::close`. gpui-component's own ✕ is off.
- **Buttons** are `frame::Button`s and Tab stops inside the dialog's trap: make a
  `dialog::Keys` in `open()`, open the dialog with `keys.open_dialog(window, cx, build)`
  (never `window.open_dialog`: it remembers the surface the dialog focuses as it opens, and
  before each build hands the keyboard to that surface when a focused button stops being drawn),
  and give each button `.stop(&keys, cx)` (its handle is looked up by the button's id, made the
  first time it's drawn). A disabled or busy button stays tracked but leaves the Tab order. Focus still starts on the surface (or a
  form's field). Enter on a focused button presses that button only: its `DialogButton`
  context binds Enter to `NoAction`, which hides the dialog's Enter → `Confirm`, and GPUI's
  keyboard click runs the button; Space just clicks. The ✕ is not a stop (Escape covers it).
  Tones: `Ghost` (`btnGhost`), `Accent` (the
  confirm), `Danger`, `Primary` (`btnPrimary`), `Quiet` (a transparent way out); `row()` for
  QuitConfirm's choice rows, `wide()` for full-width buttons, `disabled`, `suffix`.
- **Enter** is decided per dialog in `on_ok`, after what Radix focuses first in React:
  Confirm and restart press Cancel, quit presses "Quit anyway", the new-worktree form submits,
  add-project and the picker do nothing. Return `true` to close, `false` to stay (a form
  that closes itself through `ctl.close` once its work is done).
- **Busy**: `Frame::busy(true)` turns off Escape and the backdrop (React blocks both while a
  dialog works); disable the buttons yourself.
- **Inputs**: a single-line `Input`'s Enter reaches the dialog's `on_ok`, so don't also
  subscribe to `PressEnter`. Never set `clean_on_escape` (Escape must cancel). Focus the input
  right after `keys.open_dialog` for initial focus.
- **Focus guard**: the focus shell doesn't move the keyboard while `Host::is_open_in(window)`
  (a backend event showing a lane must not pull focus out of a dialog).

## Flows with steps (DepsUpgrade, AgentUpdate)

A dialog that asks a question of its own keeps it **inside its one frame**: a flow entity
holds a `Step`, and the builder reads it for the title, the description, the footer and
`Frame::busy`, as `add_project.rs` does. The host would only queue a second dialog behind
the open one, so it never opens one.

- **DepsUpgrade** (`deps_upgrade.rs`, 460 px): `Step::Main` (React's dialog: the prompt,
  the package manager's command, the live-session note, the running line, the failure with
  Copy details and Retry / Try direct download, Later or Hide), `Step::ConfirmRestart`
  (upgrading under live sessions: `upgrade_confirm_copy`, drawn at the restart confirm's
  420 px) and `Step::ConfirmOverwrite` ("Replace existing herdr?": Replace / Keep it,
  install a copy / Cancel, mapped by `overwrite_install`). Cancel, Escape and the backdrop
  in a question go back to `Main`. Its content is the shell's `DepsController`
  (`dialog_model`), which opens it once per backend prompt (`title|body`), again on an
  Upgrade button (`forced`), and closes it when the model goes. An install started where no
  dialog is open (the drawer's Install, the deps line) asks the same two questions through
  `confirm.rs` in turn instead.
- **AgentUpdate** (`agent_update.rs`, 560 px): `AgentUpdateStep` preparing → ask (Windows
  with live sessions only) → stopping → running → the outcome, or error. The interrupt
  confirm (`keep running` / `close anyway`) is an inline row while running; `on_cancel`
  (Escape, the backdrop) asks it too mid-run and closes otherwise. `on_close` calls
  `agent_update_close` once, however the dialog went, if a run started. React embeds a
  terminal pane on the reserved update session (and is 760 px around it); here the running
  step shows `Running <command>` and the outcome until the live pane lands with the flows
  task. The shell keeps the token and opens at most one (the banner's `update`).

## The settings drawer is not a dialog

The drawer (`settings/`) is an app overlay, not one of the host's dialogs: it is an entity
the focus shell holds while open, drawn cached and `deferred` at `layers::DRAWER` (5), with
its own backdrop, focus trap and `SettingsDrawer` key context (Escape closes it). Dialogs it
opens (the worktree picker, Add project, the restart confirm, DepsUpgrade) go through the
host as usual and paint above it at `10 + n`. While it is open the shell's keyboard guard
checks it before the dialog check (help → drawer → dialog), and a dialog closing hands the
keyboard back to the drawer, not to a pane.

## Forms with richer fields (the task form)

- **Several lines**: `TextareaState` + `Textarea` (`gpui_kit::component::input`). Enter is a
  newline there and never reaches `on_ok`.
- **A fixed choice**: gpui-component's `Select` over a `SearchableVec` of the values; its list
  takes Enter and Escape while open, so neither closes the dialog.
- **Suggestions under a field**: take the field's own `Enter`/`Escape`/`MoveUp`/`MoveDown`
  actions with `capture_action` on a wrapper while the list shows (stop propagation), and let
  them through when it doesn't; key-down listeners are too late (the dialog's bindings run
  first). Open it on a capture-phase mouse-down (the field takes its own), and draw it in a
  `deferred(anchored(..))` overlay so the dialog's scroll area doesn't clip it.
- **Enter that does nothing**: the frame's default `on_ok` returns false, so a dialog that
  doesn't set one ignores Enter (React's form without a `<form>`).

## Layering

Dialogs paint at gpui-component's `deferred` priority `10 + n`, above the settings drawer
(`layers::DRAWER`, 5) and below popups (100) and the
toast layer (1000), as React's dialogs sit under its toasts. QuitConfirm, React's topmost
layer, sits under toasts too. The backdrop is React's `bg-black/55`: `theme::apply` sets
gpui-component's theme overlay (`dialog::backdrop`) with every look it draws (its default dims
5–20 %).

## Accessibility

gpui-component's `Dialog` exposes its host as a `Role::Dialog` node. Keitora's patched
gpui-component and gpui-base (`patches/`) let `frame` name it by the title and
describe it by the description (`Dialog::accessibility_label` / `accessibility_description`),
and mark the host modal; `KEITORA_GPUI_A11Y=stock` turns that off. The focus trap (Tab stays in
the dialog) and the focus return on close are gpui-component's. Footer buttons are named
`Role::Button`s, say when they're disabled (`a11y_disabled`), and are Tab stops (see Buttons).
F6 never reaches a dialog: region cycling is bound under the focus shell, and dialogs are drawn
outside it.

## Tests

The focus and rail rigs drive dialogs like any element: `click(id)`, `press("escape")`,
`press("enter")`, `input("text")`, `exists(id)`, and `test_support::texts` for the copy
(the frame marks its title, description and buttons). Set reduced motion in the test, so a
closing dialog leaves in one frame. `PathPicker::set` answers the path prompts (the
add-project folder and the herdr program). `dialog/tests.rs` covers the host on a bare window.

## Screenshots

`keitora-gpui screenshot out.png --dialog-demo confirm|confirm-focused|restart|quit|create-worktree|add-project|picker|task-new|task-edit|deps-upgrade|agent-update`
opens one over the focus view on the mock backend, in either theme (`confirm-focused` presses
Tab after opening, to show a focused footer button).
