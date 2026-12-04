# 0144 — GPUI a11y: the top bar, banners and toasts as keyboard stops

Task #144, the follow-ups of #140 (`plans/0140-a11y-keyboard-reach/`). The board is out of scope:
#141 (board roving selection) is in flight and rebases over this area.

## Goal

1. The top bar's view switch, the banners' buttons and the toasts' buttons are keyboard stops, and
   F6 / Shift+F6 cycle through them as regions.
2. F6 from anywhere inside a shown pane's frame (the pane, its overlays: the transfer's Cancel,
   later any overlay button) counts as being in the stage.
3. The rail's ⋯ menus close when the keyboard leaves the rail, not only on F6.

## Facts this rests on (verified in the code)

- **Top bar** (`focus/topbar.rs`): `topbar()` is a plain fn called first in `FocusShell::render`;
  its Board / Focus / Grid buttons (`ids::view_button`, `Role::Button`, `aria_selected`) have no
  focus handles.
- **Banners** (`banners.rs`): `BannerStack` (an entity in `FocusShell.banners`) draws the recovery,
  update, agent-outcome and agent rows; every button is a `banners::Button` (id, `Role::Button`,
  `on_click` when enabled) with no handle. The stack is drawn through `a11y::cached_view`, so it
  re-renders only when it notifies. A focused button that goes away is not handled.
- **Toasts** (`toast.rs`): one global `ToastLayer`, hosted by `FocusShell` as its last child and drawn
  `deferred` at `layers::TOAST`, inside the shell's key context. At most two toasts show (a notice at
  the bottom right, an attention toast at the top right). Timers: 5 s, 15 s with an action, 6 s for
  attention; hover and an inactive window pause them. The close, action and attention-body elements
  have no role, name or handle.
- **Pane overlays:** `PaneOverlays` (drive banner, update hint, transfer) is drawn inside
  `pane_frame` as a sibling of the pane, not inside the pane's tracked element; only the transfer has
  handles (`cancel_focus`, `root_focus`), and `keyboard_owner` already returns the transfer's focus.
  The pane's own status buttons (Retry connection, …) are inside the pane and have no handles (the
  pane keeps Tab, so they are not Tab stops).
- **Rail menus:** the group ⋯ menu is a gpui-component `PopupMenu` drawn `deferred` inside the group;
  it closes on Escape, a press outside, or a pick, not on blur. `RailView::watch_focus_loss` already
  subscribes to `on_focus_out` of the rail root. `leave_region` closes the menus on F6.

## Design

### Regions

F6 cycles, in reading order: **top bar → banners → rail → stage → toasts**, wrapping; Shift+F6 goes
the other way. A region with no stop drawn (no banner, no toast) is skipped. From outside every
region (the shell root), F6 goes to the top bar and Shift+F6 to the last region. The inert rules of
#140 stay (help, drawer, diff view, keyboard reorder; dialogs never see F6).

`cycle_region` becomes a small table: each region has "has the keyboard" and "where it lands".

| Region | Has the keyboard | Lands on |
|---|---|---|
| Top bar | a view button is focused | the selected view's button |
| Banners | a banner button is focused | the first drawn, enabled button (top strip first) |
| Rail | the rail root contains focus | its remembered stop, else the top + (as in #140) |
| Stage | the shown panes' frames or `keyboard_owner()` contain focus | `keyboard_owner()` |
| Toasts | a toast button is focused | the newest toast's main button (action, or the attention body), else its close |

### The top bar

`FocusShell` makes three tab-stop handles (one per view) and passes them to `topbar()`; each button
gets `a11y::tab_stop`. Enter and Space press it (GPUI's keyboard click). In document order the top
bar comes before the rail, so Tab from the window's start reaches it first.

### Banners

- `BannerStack` keeps an `a11y::Stops` (id → handle, made when a button is first drawn);
  `banners::Button` gains `.focus(handle)` through `a11y::tab_stop`. Disabled buttons stay tracked
  but leave the Tab order (`tab_stop(!disabled)`), as dialog buttons do. The agent row's copy icon
  becomes a named `Role::Button` stop too.
- **The cached view:** the stack re-renders when focus moves among its buttons (it subscribes to
  each handle's focus and blur when it makes it), so the focus ring is drawn on a cached frame.
- **A focused button that goes away** (Dismiss removes its strip): the stack emits
  `BannerStackEvent::KeyboardLost` from `on_focus_lost` (when the restore target is not elsewhere);
  the shell gives the keyboard to `keyboard_owner()` through `take_keyboard`.

### Toasts

- The toast card's close (`Role::Button` "Dismiss notification"), action (named by its label) and,
  for attention toasts, the body (`Role::Button` named by its text) become stops, with handles kept
  in the layer by toast key and element.
- **A toast holding the keyboard doesn't expire:** focus pauses its region like hover, and resumes
  it when the keyboard leaves.
- **A focused toast that goes away** (dismissed, replaced, activated): the layer emits an event the
  shell turns into `take_keyboard(keyboard_owner())`.

### The stage's frame

Each shown pane's `pane_frame` tracks a frame handle (not a Tab stop) held with the pane, so the
stage "has the keyboard" when any frame contains focus: the pane, its `PaneOverlays` (the transfer's
Cancel) and any overlay button that gets a handle later. The pane's status buttons stay non-stops
(the pane keeps Tab).

### Rail menus on focus loss

The rail's `on_focus_out` hook closes every group's ⋯ menu when the keyboard leaves the rail. The menu
is drawn `deferred` inside the group, so focus inside the menu is still inside the rail; pressing ⋯
focuses `more_focus`, also inside, so the toggle can't fight it. The board's menu is not touched
(#141). The worktree and project context menus are gpui-component's own and stay as they are.

## Decisions

- **D1. Reading order** for regions (top bar, banners, rail, stage, toasts), as a sighted keyboard user
  sees them; toasts last, since they are transient.
- **D2. Toasts pause while focused** (WCAG 2.2.1, timing adjustable), like hover already does.
- **D3. A vanished focused control returns the keyboard to `keyboard_owner()`**, not to the next
  region: the user's work area, matching the rail's and dialogs' fallbacks.
- **D4. Pane status buttons stay out of Tab** (the pane keeps Tab, #98); the frame handle makes F6
  correct for anything focusable in the frame.
- **D5. App-side only**, no vendored crate changes; the board is untouched.

## Tests

- F6 / Shift+F6 cycle top bar → banners → rail → stage → toasts and back, skipping empty regions;
  from the shell root; landings (selected view button, first banner button, newest toast's main
  button); the #140 tests updated to the new order.
- Tab from the window start reaches the top bar, then banners, then the rail; Tab still leaves the
  rail; the pane keeps Tab.
- Banners: Tab and Enter work on their buttons; a disabled button is skipped; dismissing a focused
  banner gives the keyboard to the work area; the cached stack shows the ring (render count changes
  when focus moves among its buttons).
- Toasts: buttons named and reachable; a focused toast doesn't expire; it expires after the keyboard
  leaves; a dismissed focused toast gives the keyboard back.
- The stage counts focus on the transfer's Cancel; F6 from it goes to the next region.
- Rail menus: Tab out of an open ⋯ menu's rail (or a click into the pane) closes it; pressing ⋯ still
  opens it.
- Screenshots, dark and light: focused view button, focused banner button, focused toast button.

## Complexity

Medium (focus shell, top bar, banners, toasts, rail). Fracture and loss check skipped.

## Refine cycle 1 — binding revisions

An adversarial review (opus, read-only) checked the design against the code and vendored GPUI. These
revisions win where they disagree with the text above.

1. **Rail menus close on focus-out only while the window is active.** An inactive window's focus
   path is empty, so `on_focus_out` fires on Alt-Tab too; the listener checks
   `window.is_window_active()`. Test: deactivating the window keeps an open ⋯ menu open.
2. **No per-handle focus subscription for the cached banners.** `Window::focus` refreshes the
   window, and a refreshing frame never reuses a cached view, so a focus move already re-renders the
   stack; `focus_visible` is resolved at prepaint/paint. A render-count test only confirms the ring.
3. **One focus-lost fallback, in the shell:** `FocusShell` subscribes `on_focus_lost`; when the
   restore target is the shell root (a banner, top bar or toast button that went away), it calls
   `take_keyboard(keyboard_owner())`. No `KeyboardLost` events from the stack or the layer.
4. **Toast handles are keyed by (region, element)**, not by toast: a newer toast replacing the one
   in its region keeps the slot's focus; a missing element falls back through 3.
5. **Toasts pause while focused through the model:** `ToastStack::paused()` gains a per-region
   `focused` flag (model tests), set from `on_focus_in` / `on_focus_out` of a per-region card handle
   that `prevent_default`s a mouse-down (toast clicks don't move focus today). GPUI tests activate
   the window (focus listeners need an active window).
6. **No frame handle on `pane_frame`:** a tracked handle would take a press on the frame's border.
   The stage has the keyboard when, for any shown lane, its pane contains focus or its overlays hold
   it (`PaneOverlays` exposes `holds_focus`). The test uses a grid cell other than the selected lane.
7. **F6 from the pane goes to the next region in reading order** (toasts, else the top bar);
   **Shift+F6 from the pane reaches the rail in one press** (the rail is the stage's previous
   region). Recorded as decision D6. The #140 tests that assume "F6 from the stage goes to the rail"
   are updated (`f6_moves_the_keyboard_between_the_pane_and_the_rail`,
   `f6_from_the_shell_root_goes_to_the_rail_and_shift_f6_to_the_stage`,
   `f6_comes_back_to_the_rail_stop_it_left`, `a_lane_button_is_remembered_as_its_groups_toggle`,
   `a_stop_left_by_tab_is_remembered`, `f6_closes_an_open_project_menu`,
   `with_no_pane_shown_the_stage_is_the_shell_root`,
   `with_send_f6_on_f6_still_cycles_from_the_rail_and_the_search_field`), and so is
   `cycle_region`'s doc.
8. **The shell root:** with a pane shown, focus on the shell root is "outside" (F6 → top bar,
   Shift+F6 → the last region); with no pane shown the shell root is the stage (`keyboard_owner()`),
   so F6 goes to the toasts or the top bar and Shift+F6 to the rail.
9. **Side effects follow the regions:** the board's open menu closes whenever F6 leaves the stage
   (the existing `close_open_menu` call, moved; nothing else in the board changes), and
   `leave_region` runs only when F6 leaves the rail.
10. **Tab from an open ⋯ menu** lands where paint order puts it (the deferred menu paints late); the
    test asserts the actual landing and that the menu closed.
11. **`banners::Button`:** `.focus()` stays optional (the pane overlays share it); it gains
    `a11y_disabled(!enabled)`, and a disabled button's tooltip reason becomes its description.
    "First drawn, enabled button" keeps the draw order (a `Vec` of ids per frame beside the `Stops`
    map). The agent copy icon is a stop named "Copy command: …".
12. **Region names:** the top bar `Role::Region` "Views", the banner stack "Notices", the toast layer
    "Notifications", beside "Projects" and the stage.
13. Confirmed: deferred menus and toasts keep their dispatch parent (focus in the ⋯ menu counts as in
    the rail; F6 reaches toasts); toast stops come last in Tab order; `tab_stop(!disabled)` works; the
    send-F6 switch is unaffected.

- **D6.** F6 follows reading order from the pane (next: toasts or the top bar); Shift+F6 reaches the
  rail in one press. Reading order is predictable for every region; the one-press rail jump the
  #140 cycle gave F6 now belongs to Shift+F6.

## Sequencing

Sequential, red-green, one commit each; implementation waits for the quiet window to end.

1. **Regions and the top bar:** the region table in `cycle_region` (order, landings, side effects,
   the shell-root cases), the view buttons as stops, the stage's per-lane focus check
   (`holds_focus`), the shell's focus-lost fallback, region names for the top bar, the #140 tests
   updated. `feat(gpui): the top bar joins the F6 regions`.
2. **Banners:** stops, disabled handling and descriptions, draw order, the copy icon, the region
   name, landing. `feat(gpui): banner buttons as keyboard stops`.
3. **Toasts:** stops keyed by region and element, the model's focused pause, the card handle, the
   region name, landing. `feat(gpui): toast buttons as keyboard stops`.
4. **Rail menus on focus-out** (active window only). `fix(gpui): close the rail's menus when the
   keyboard leaves it`.

## Implementation notes

- **Board tests:** the new reading order changed three F6 tests in `board/tests.rs` (F6 → Shift+F6 where
  they mean "go to the rail"); no other board change. The board roving-selection task rebases over it.
- **Demos:** `--demo keys:update` and `--demo keys:toast` put the keyboard on a banner button and a toast
  button, for screenshots.
- **Toasts:** the shell's focus-lost fallback also catches focus falling back to a toast's card (a
  replacing toast without the focused element). Toasts run while any host window is active.
- **Rail menus:** three of the four menu tests passed before the change (a click outside, the ⋯
  toggle and Alt-Tab already behaved); they stay as regression guards. Tab out of an open menu wraps
  to the top bar's first button (the deferred menu paints late).

## Quality pass — outcomes

`/code-review high` and `/simplify` (four angles) over `gpui-poc...HEAD`.

Fixed:
- F6 into the toasts lands on the toast pushed last, updates by key included (a push sequence in the
  model) (review).
- The banners' landing comes from the current state, not the last frame's drawn list (review).
- Every window that hosts the toast layer is watched (activation and card focus) (review).
- One way to make a banner button a stop (`BannerStack::button`), ids built once, no per-render
  recovery clone.
- `next_region` rotates the region order and returns its landing; `view_stops` sized from `VIEWS`.
- Toast element indexes from discriminants; one demo focus helper.

Skipped, with reason:
- Draw order in `a11y::Stops`: once the landing comes from state, nothing needs it.
- Sharing the banner and toast test helpers: they look stops up differently; the glue would outweigh
  the copies.
- Making `banners::Button` reuse `frame::Button`: different look and the pane overlays share it; the
  a11y rules are the same few calls.
- A per-region "owns" table for the toast card in the shell's focus-lost fallback: one extra check in
  one place; recorded.
