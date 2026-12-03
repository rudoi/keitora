# 02: roles, names, states and stops per surface

Fractured from `proposal.md` (§3–§8, R3, R4, R2', R6', R7', R8, R10, R11', R12). Stands alone;
the toolkit it uses is in `01-toolkit-and-patches.md`. Ring colour everywhere: `t.accent_text`
(React `.rail-group-toggle:focus-visible`, 1.5 px `accent-text`).

Every element below that gets a role already has, or gets, a stable id from `ids.rs`; flags go
before `.test_support()`, `a11y::tab_stop` after it.

## Rail (`rail.rs`, `group.rs`, `store.rs`)

| Element (id) | Role | Name | State | Stop |
|---|---|---|---|---|
| top row + (`ADD_PROJECT`) | Button | "Add project" | | always (RailView handle) |
| group toggle (`group_toggle`) | Button | `group_aria_label(key, stats)` | `aria_expanded(open)`, `aria_selected(is_active)` | always (GroupView `toggle_focus`) |
| grip (`group_grip`) | Button | `a11y_labels::reorder(key)` | | always (existing `grip_focus`) |
| + (`group_add`) | Button | `new_worktree(key)` | | always (GroupView `add_focus`) |
| ⋯ (`group_more`) | Button | `group_actions(key)` | `aria_expanded(menu open)` | always (existing `more_focus`, now `.tab_stop(true)`) |
| group body | List | `group_body(key)` | | |
| lane row (`lane`) | ListItem | worktree name | `aria_selected(selected)` | no |
| lane health (`lane_health`) | Button | `health::glyph_label(n)` | | while keyboard in Rail |
| lane folder/shell/diff | Button | `lane_folder/lane_shell/lane_diff(name)` | | while keyboard in Rail |
| daemon offline (`DAEMON_OFFLINE`) | Button | reason, else "Daemon offline — click to retry" | | always (dock handle) |
| restart (`DAEMON_RESTART`) | Button | "Restart" / "Restarting…" | `a11y_disabled(!enabled)` | always |
| footer settings/perf/shortcuts | Button | "settings", "perf", "shortcuts" (React: the visible text; the tooltip as description) | perf: `aria_toggled(pressed)` | always (dock handles) |
| announcer (`RAIL_ANNOUNCER`) | Status, live | the store's latest drag message | | no |

- Header actions show (opacity 1) while the menu is open, the group is dragged, or **any** of
  toggle/grip/+/⋯ has the keyboard (React `:focus-within`).
- "Keyboard in the Rail" = `rail.focus.contains_focused(window, cx)`, passed to each GroupView
  as `GroupProps`-independent state: the group view holds a clone of the rail's root handle and
  reads it in render. Lane handles: `HashMap<String, LaneFocus { health, folder, shell, diff }>`
  in GroupView, created in `set_props`/`new` for each available lane, pruned with the lanes.
- Each group records in render whether any of its handles has the keyboard (`focus_within`).
  RailView registers `cx.on_focus_lost` in `attach`: if `window.focus_lost_restore_target(cx)`
  is the rail's root handle, it focuses the toggle of the group with `focus_within`, else the
  rail root.
- Announcer: `RailStore` holds `Announcer` + `announcement: Option<String>`; `begin_drag` /
  `begin_keyboard_drag` → `start`; `drag_to` (when the slot changed) and `step_keyboard_drag` →
  `moved`; `drop_drag` → `dropped`; `cancel_drag` → `cancelled`. RailView keeps
  `a11y_was_active`; on the first render where `a11y::active` is true it clears the message.

## Board (`board/mod.rs`, `board/lane.rs`, `board/card.rs`, `board/inspector.rs`)

| Element | Role | Name | State | Stop |
|---|---|---|---|---|
| show done (`BOARD_SHOW_DONE`) | CheckBox | "show done" (React: a labelled checkbox) | `aria_toggled(shown)` | yes |
| + New (`BOARD_NEW`) | Button | "New" | | yes |
| done toggle (`BOARD_DONE_TOGGLE`) | Button | `lane_collapse(collapsed)` | `aria_expanded(!collapsed)` | yes |
| tag filter (`TAG_FILTER_BUTTON`) | Button | "Filter by tag" | `aria_expanded(open)` | yes |
| tag search (`TAG_FILTER_SEARCH`) | (Input) | "Search tags" | | Input's own |
| tag option (`tag_option`) | CheckBox | tag | `aria_toggled` | no (menu-like list) |
| card (`card`) | Button | task title | `aria_selected(selected)` | no |
| card Claim/Release/Dispatch | Button | "Claim", "Release", "Dispatch ↵" (their text) | | no (departure) |
| card caret (`card_caret`) | Button | "Dispatch to…" | `aria_expanded(menu open)` | no |
| inspector toggle (`INSPECTOR_TOGGLE`) | Button | `inspector_toggle(collapsed)` | `aria_expanded(!collapsed)` | yes |

Board stops use handles kept on the board, lane and inspector views; same `tab_stop` helper.

## Pane (`focus/pane.rs`, `focus/pane_overlays.rs`, `focus/overlay.rs`, `focus/pane/search.rs`)

- Pane root (`pane`): `Role::Terminal`, `a11y_labels::pane(lane)`. Its handle gets
  `.tab_stop(true)` when created (R8). Tab and Ctrl+C keep resolving to `terminal::SendKey` /
  `ClipboardChord` (existing keymap test unchanged).
- Status overlay, drive banner, transfer overlay: their `Role::Status` nodes gain `a11y_live()`.
  The update hint stays `Status` without live.
- Transfer Cancel (`pane_transfer_cancel`): `.focus_visible(border_color(accent_text))`; disabled
  Cancel `a11y_disabled(true)`.
- Search bar buttons: `Role::Button` named by React's titles: "Older match (Enter)", "Newer match
  (Shift+Enter)", "Case sensitive" and "Regular expression" (`aria_toggled`), "Close (Esc)".

## Dialogs (`dialog/frame.rs`, `help.rs`)

- `frame()` calls `dialog.accessibility_label(f.title)` and, when present,
  `.accessibility_description(desc)` (patched gpui-component). Footer buttons keep
  `Role::Button` + name and gain `a11y_disabled(disabled)`. They stay non-focusable (departure).
- Help card (`HELP_CARD`): `Role::Dialog`, "Keyboard shortcuts", `a11y_modal()`; ✕ (`HELP_CLOSE`):
  `Role::Button`, "Close".

## Shell (`focus/topbar.rs`) and Settings

- View switch (`view_button`): `Role::Button`, "Board"/"Focus"/"Grid", `aria_selected(current)`.
  Breadcrumb (`CRUMB`): `Role::Label` with "{project} / {worktree}".
- Settings on trunk: the footer Settings button and the lane health glyph (above). The drawer's
  checklist: `settings-drawer-checklist.md`.

## Validation

Per surface, an observation test (`TestQueryExt`/`find`) of role, name and state; focus-order
tests by pressing Tab and reading `focused()`; see `03-verification.md`.

## Restored by the loss check

- **R7':** Tab order is paint order; while a header is pinned its group's lanes come before it
  (minor departure). No `tab_group`.
- **R8 limits:** the pane takes Tab and Shift+Tab, so Tab can't leave it (as xterm.js); every
  painted grid pane is a stop; no F6 region key in this task.
- **R5:** menu entries and headings are named (`menu.rs` passes `accessibility_label`); disabled
  menu items aren't marked disabled for assistive technology (departure).
- **Board extras:** the inspector's buttons (Claim, Done, Unclaim, Edit, Delete, confirm/cancel
  delete) keep or gain `Role::Button` named by their text; the open lane has no collapse toggle
  today (only Done does).
- **Pane spinners:** the status and transfer spinners keep `Role::ProgressIndicator` with
  "Connecting"/"Recovering"/"Transferring"/"Switching".
- **Task form:** it is drawn with `dialog::frame`, so it gets the name/description like the
  others; its fields keep their `aria_label`s.
- **Announcer routes:** drop, cancel, the orphan-drag cancel and the focus-loss cancel all go
  through `RailStore::drop_drag` / `cancel_drag`, so each is announced.
- **Toolkit:** no `hidden` flag (nothing needs it after the modal decision); the kill switch
  also accepts `0`/`false`; the view switch uses `aria_selected` (UIA's "selected" is what
  readers speak for the current item of a set).
