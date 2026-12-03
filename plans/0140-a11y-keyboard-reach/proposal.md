# 0140 — GPUI a11y: keyboard reach

Task #140, split from #131 (`plans/0131-a11y-followups/proposal.md` on
`llm/andrew/keitora/0131-a11y-followups`, "Split out", item B). #131 runs in parallel and owns
the vendored crates (gpui-pre `0002`, gpui-component `0004`): this task changes app code only.

## Goal

A keyboard user can:
1. move between the app's regions with F6 / Shift+F6, even from a terminal pane that keeps Tab;
2. reach the board's tag filter with Tab;
3. reach every dialog's buttons with Tab, with Enter on a focused button doing that button, and
   Enter on the dialog surface keeping the dialog's safe default.

Unchanged: Tab is never trapped by the rail; the pane keeps Tab and Ctrl+C (0108 R8, #98).

## Facts this rests on (verified in the code)

- **Key dispatch** (`gpui/vendor/gpui-pre/src/window.rs`, `dispatch_key_event`): bindings are
  matched first, deepest context first; an action handler that calls `cx.propagate()` lets the
  event go on to the key-down listeners. So an F6 binding in `FocusShell` beats the pane's
  `on_key_down`, and a handler that propagates lets the pane encode F6 for the shell program.
- **Contexts.** `FocusShell` (`focus/mod.rs:117`) is the ancestor of the rail, the stage, the
  board, the help (`KeybindingHelp`) and the settings drawer (`SettingsDrawer`): they are
  `window_overlays` children of the shell root. Dialogs are drawn by gpui-base's dialog layer under
  `Root`, outside `FocusShell` (key stack `Root > Dialog`).
- **Rail stops.** Always-tracked handles: `RailView.add_focus` (top +), the dock's `DockFocus`
  (`settings`, `perf`, `shortcuts`, `offline`, `restart`), and per group `more_focus` (⋯),
  `grip_focus`, `toggle_focus`, `add_focus`. Lane buttons (`LaneFocus`) are made per lane and
  dropped with it. The rail has no remembered stop today.
- **Keyboard reorder.** Context `RailGrip`; Space/Enter pick up and drop, arrows move, Tab drops,
  Escape cancels; state in the rail store's drag (`Drag.keyboard`).
- **Dialogs.** gpui-base's `Dialog` binds Enter → `Confirm` (→ the dialog's `on_ok`) and Escape →
  `Cancel` in context `Dialog`, on a surface handle it creates unless one is passed
  (`Dialog::focus_handle`), inside `focus_trap("dialog-{layer}")`. The app's footer `Button`
  (`dialog/frame.rs`) is a plain element; `Button::focus(handle)` makes it a stop through
  `a11y::tab_stop` (used by the settings drawer only). Enter today: Confirm → Cancel
  (`confirm.rs`), Quit → Keep (`quit.rs`, its choices are body buttons), New worktree → Create,
  Deps upgrade → its own `on_ok`; the others leave Enter inert.
- **Tag filter.** `SideLaneView::tag_filter` (`board/lane.rs`) is a gpui-component `Popover`
  with a `FilterTrigger` div (`ids::TAG_FILTER_BUTTON`, `Role::Button`), no handle. The board's
  Tab order test (`tab_reaches_the_board_controls_in_order`) expects
  `[BOARD_SHOW_DONE, BOARD_NEW, INSPECTOR_TOGGLE]`.
- **Settings.** Boolean preferences live in the GPUI state file (`state_file.rs`,
  `load_bool`/`save_key`), shown as `Role::Switch` buttons in drawer sections
  (`settings/updates.rs` is the pattern). The Appearance section holds the terminal font size.
- **Keymap parity.** `DEFAULT_BINDINGS` is React's table, checked in order by the model's tests;
  `keymap_tests::focus_navigation_keys_are_left_unbound` reserves `"f6"`.

## Design

### 1. F6 region cycling

- **Actions** `NextRegion` / `PrevRegion` (focus module), bound to `f6` / `shift-f6` in context
  `FocusShell` from a GPUI-only table, `keymap::ADDITIONS` (keystrokes, context, action, help
  label). `DEFAULT_BINDINGS` stays React's table; the help lists the additions after the Global
  rows, marked as such in code. The reserved-keys test moves `f6` to "bound by an addition", and the
  resolve test checks F6 from the rail, the pane, the board and a text field.
- **Regions, in order:** the rail, then the stage. The rail region lands on the rail's remembered
  stop, else the top +. The stage lands on `keyboard_owner()` (the diff view, the board, a
  transfer's Cancel, or the shown pane). With one region (no rail) F6 does nothing. Shift+F6 goes
  the other way.
- **Which region has the keyboard:** the rail if its root contains the focused element, else the
  stage. F6 from anywhere else under the shell (the top bar has no stops) goes to the rail.
- **The rail's remembered stop** is updated when F6 leaves the rail: the focused always-tracked
  handle, or, for a lane button, its group's toggle; never a lane button. A remembered handle whose
  group is gone falls back to the top +.
- **Inert:**
  - while the help or the settings drawer is open (explicit early return; they are under
    `FocusShell` and hold the keyboard);
  - in dialogs (outside `FocusShell`: no binding reaches them);
  - during a keyboard reorder: F6 does nothing (see Decisions).
- **"Send F6 to terminal"** (Appearance, a switch under the font size, saved in the state file as
  `terminal.send_f6`, default off): while a pane has the keyboard, the F6 handler calls
  `cx.propagate()` and the pane sends F6 / Shift+F6 to the program (mc, htop). F6 from the rail or
  the board still cycles.
- **Region names, not announcements:** the rail container is `Role::Navigation` named "Projects";
  the stage container is `Role::Region` named "Terminal: {worktree}" or "Board" (the diff overlay is
  already a dialog). A screen reader says the region as focus enters it. Nothing goes through the
  rail's drag announcer.
- **Banners, toasts and the top bar** have no keyboard stops today, so they can't hold the keyboard;
  they join the cycle when they get stops (follow-up, recorded).

### 2. The tag filter as a Tab stop

- `SideLaneView` makes `tag_filter_focus` (`.tab_stop(true)`) once; the trigger gets
  `a11y::tab_stop`. Enter / Space on it open the popover (a deeper `TagFilterTrigger` context binds
  them to an `OpenTagFilter` action, so the board's keys don't fire), focus goes to the popover's
  search field, and closing it gives the keyboard back to the trigger.
- The board's Tab-order test takes the trigger in document order.

### 3. Dialog footer Tab stops

- **Handles made once in each dialog's `open()`**, keyed by button id (`dialog::Stops`, a small
  map from id to handle with `.tab_stop(true)`), plus the surface handle passed to
  `Dialog::focus_handle`. Footer (and Quit's body choice) buttons get `Button::focus(handle)`.
- **Disabled or busy buttons aren't stops** (`Button` attaches the handle only when enabled). A
  focused button that disappears or becomes disabled gives the keyboard back to the surface (checked
  in the dialog's render).
- **Enter / Space on a focused button press that button only:** buttons with a handle carry a
  deeper `DialogButton` key context binding Enter and Space to `PressButton`, whose handler runs the
  button's `on_click` and stops propagation, so the surface's `Confirm` never fires with it.
- **Focus starts on the surface**; Tab cycles among the buttons (the surface is not a Tab stop),
  inside the dialog's trap. Enter on the surface keeps each dialog's default: Confirm → Cancel,
  Quit → Keep, New worktree → Create, Deps upgrade → its own; others stay inert.
- The ✕ stays unfocusable (Escape covers it). This reverses 0108's decision 3 (buttons not
  focusable), recorded in `frame.rs`'s header.

## Decisions

- **D1. F6 does nothing during a keyboard reorder.** Tab drops, but Tab is the traversal key the
  grip already defined; F6 has no reorder meaning, and doing nothing can neither lose nor commit an
  order. Space/Enter and Escape remain the ways out.
- **D2. F6 belongs to the app by default, with a switch** (VS Code's precedent; mc and htop users
  turn it on). The switch scopes to panes only, so the rail and board keep F6.
- **D3. Regions are those that can hold the keyboard** (rail, stage). Top bar, banners and toasts
  join once they have stops.
- **D4. Region names over announcements.**
- **D5. App-side only:** no vendored crate changes (#131 owns them).

## Tests

- F6 / Shift+F6 from the rail, the pane, the board; remembered stop (a group's ⋯, then back);
  a lane button remembered as its group's toggle; inert with the help, the drawer, a dialog, during
  a keyboard reorder; the send-F6 switch (pane gets F6, rail still cycles); reserved-keys and
  resolve tests; Tab still leaves the rail and the pane still keeps Tab and Ctrl+C.
- Tag filter: Tab reaches it; Enter opens with focus in the field; Escape returns to the trigger.
- Dialogs: Tab cycles the enabled buttons and skips disabled ones; Enter on a focused Cancel cancels
  and on OK confirms, once; Enter on the surface keeps the default (Confirm → Cancel, Quit → Keep);
  a focused button that turns disabled hands focus to the surface.
- Screenshots, dark and light: a dialog with a focused footer button, the focused tag filter, the
  settings row (mock, scratch homes). Narrator smoke owed to the human.

## Complexity

Medium (focus shell, rail, board side lane, every dialog, settings, keymap). Fracture and loss check
skipped; this document is written to the singletonized standard (every symbol verified).

## Refine cycle 1 — binding revisions

An adversarial review (opus, read-only) checked the design against the code. Confirmed: bindings
beat the pane's `on_key_down` and `cx.propagate()` hands F6 on (the terminal encodes F6 as
`ESC[17~`, Shift+F6 with its modifier); nothing else binds or intercepts F6; `deferred()` keeps the
parent's dispatch node, so the help and the drawer are under `FocusShell`; dialogs are outside it.
These revisions win where they disagree with the text above.

1. **F6 is inert while the diff view is open** (it is under `FocusShell` and covers the rail), as
   with the help and the drawer. Tested.
2. **The dialog surface handle can't be passed in:** gpui-component's root overwrites
   `Dialog::focus_handle` on every build. `open_dialog` focuses the surface at once, so each
   dialog's `open` reads `window.focused(cx)` right after the call and keeps it in a cell the
   builder sees.
3. **Disabled buttons stay tracked, out of the Tab order:** the handle is attached as
   `handle.clone().tab_stop(!disabled)`, so a button that turns disabled (Upgrade going busy) keeps
   the keyboard inside the dialog instead of dropping it to nothing. A focused button that stops
   being drawn hands the keyboard to the surface through `window.defer` from the builder. This is
   dialog-only: the drawer's `Button::focus` keeps its current behaviour.
4. **Enter on a focused button:** gpui's keyboard click already clicks on key-up, but the Dialog's
   Enter → `Confirm` binding matches first. Buttons with a handle get a `DialogButton` key context,
   and `enter` is bound to `NoAction` in `Dialog > DialogButton`, which suppresses `Confirm` there;
   the built-in click then runs the button once. No custom action; Space already works.
5. **Handles are made lazily from a shared stops map:** `settings::Stops` (id → handle) moves to a
   shared place and each dialog keeps an `Rc<RefCell<Stops>>` captured by its builder, made in
   `open`. That covers buttons that appear in later phases (agent update, deps, add project,
   worktree picker). New worktree and the task form keep focusing their field on open.
6. **The tag filter needs only a tab-stop handle on its trigger:** gpui-component's `Popover`
   context already binds Enter and Space (deeper than `Board`), moves focus into the field, and
   restores the focus it saved on open (the trigger, once it has a handle). No extra context.
7. **The rail's remembered stop is an enum** (`RailStop`: the top +, a dock button, or a group key
   with its ⋯ / grip / toggle / +), recorded on the rail's focus-out (which also catches Tab) via a
   `RailView::focused_stop`, and resolved against the current rail when F6 fires (an undrawn dock
   button or a gone group falls back to the top +). A lane button maps to its group's toggle
   (`GroupView::focus_within`).
8. **Keyboard reorder:** a keyboard drag is cancelled when its grip loses the keyboard, so "F6 does
   nothing" (D1) avoids an implicit cancel. The shell asks `RailView::keyboard_drag_active()`.
9. **"Send F6 to terminal"** propagates only when the pane's own handle is focused (not its search
   field). The value is read once at startup (`load_appearance`) and kept in `FocusShell`, updated
   by a settings event when toggled.
10. **Wording fixes:** the rail is always drawn (no one-region case). From the shell root or the top
    bar, F6 goes to the rail and Shift+F6 to the stage. Region names: the rail "Projects"
    (`Role::Navigation`); the stage "Terminal: {worktree}" in focus view, "Terminals" in grid view;
    the board's wrapper "Board" (`Role::Region`).
11. **Open menus** (a group's ⋯, "Dispatch to…"): F6 moves focus away; a test checks they close.

The design held; one cycle.

## Sequencing

Sequential, each stage red-green with tests, committed on its own:

1. **F6 region cycling:** `NextRegion`/`PrevRegion`, `keymap::ADDITIONS` and the help row, the
   reserved/resolve tests, `RailStop` and its accessors, region names, the inert rules (help,
   drawer, diff, dialogs, keyboard reorder), menus closing. `feat(gpui): cycle regions with F6`.
2. **Send F6 to terminal:** the Appearance switch, the state-file key, the cached value, the
   pane-only propagate. `feat(gpui): a switch to send F6 to the terminal`.
3. **The tag filter stop.** `feat(gpui): the tag filter as a Tab stop`.
4. **Dialog stops:** shared `Stops`, surface cell, `DialogButton` + `NoAction`, every dialog,
   disabled and vanished buttons. `feat(gpui): dialog buttons as Tab stops`.

## Implementation notes

- **Menus close on F6, not on focus loss in general** (stage 1): a general close-on-focus-loss would
  fight the board's menu rebuild (a menu kept open without the keyboard) and the ⋯ button's toggle.
  F6 closes the rail's ⋯ menus, the board's "Dispatch to…" menu and the tag filter itself.
- **Window activation in tests:** GPUI sends focus-out only to an active window; the tests that
  check a stop left by Tab activate the window first. F6 records the stop directly.
- **The board's Tab order** follows the order agreed with the board roving-selection task: show done
  → + New → (Tasks, from that task) → tag filter → Done toggle → inspector toggle. The test turns
  "show done" on so the Done toggle is pinned too.
- **`--dialog-demo confirm-focused`** was added to screenshot a dialog with a focused footer button;
  `gpui/dialogs.md` documents the dialog stops and the demo.

## Quality pass — outcomes

`/code-review high` and `/simplify` (four angles) over `gpui-poc...HEAD`.

Fixed:
- **F6 out of the board closes the tag filter popover too** (review, important), with a test.
- **No pane shown:** the stage has the keyboard only when the shell root itself is focused (review,
  nit; defensive, as nothing else outside the rail can take focus then), unit-tested.
- `Keys::open_dialog` wraps `open_dialog` (keep + surface) for all eight dialogs.
- One table each for the dock's and a group's stops, used in both directions.
- One settings switch helper shared by auto-check and send-F6; the state file's bool parse shared
  with `load_appearance`.
- One `region_cycling_blocked` predicate; one shown-pane focus check.

Skipped, with reason:
- Folding the dialog wiring into `Host::open` / `frame()` / `footer()`: buttons drawn outside
  `footer` (add project's centre buttons, agent update's rows) would still need it by hand; the
  `Keys::open_dialog` helper removes the half-forgettable part.
- Closing menus on any focus loss: see the implementation note.
- `leave_region` recording the stop as well as the focus-out hook: focus-out needs an active window;
  F6 must not depend on it.
- Reading send-F6 from the state file per press instead of caching: the refine asked for the cache.
- `Keys::keep` deferring a check each frame while a dialog button is focused, and the per-render
  stops lookups: only while a dialog is open, a few hash lookups.
- F6 from a pane overlay's button (Retry / Cancel beside the pane) counts as "outside", so F6 goes to
  the rail and Shift+F6 to the stage: acceptable, recorded.
