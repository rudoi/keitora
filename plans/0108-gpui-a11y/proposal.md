# 0108: GPUI accessibility (AccessKit)

Task #108, row "#108 Accessibility" of `plans/gpui-poc-completion.md` (decisions P11, R4, P9, P12, P13).
Branch `llm/andrew/keitora/0108-gpui-a11y`, cut from `gpui-poc` at 4fc7b004.

## Goal

A screen reader user on Windows gets the same semantics from the GPUI app that Radix and plain
HTML give the React app: **roles**, **accessible names**, a sensible **focus order**, and
**dialog semantics** (modal, labelled, focus trap, focus return). Folded in:

- (a) rail drag-reorder **announcements** (pickup, move, drop, cancel), with React's text;
- (b) a visible **focus ring** on the transfer overlay's Cancel;
- (c) the keymap work's Tab decisions stay: the Rail doesn't trap Tab, and the Pane still takes
  Tab and Ctrl+C.

All of it costs nothing per frame when no assistive technology is attached, and keeps the
hidden-pane zero-work guarantees and `present.rs`'s eager present intact.

## What GPUI gives us (research)

Full notes with citations: `research/gpui-accesskit.md`. In short:

- **The Windows adapter is built in.** `gpui-pre-windows` 0.3.14 creates an
  `accesskit_windows::Adapter` per window and answers `WM_GETOBJECT`. It turns on at the first
  UIA client request and never turns off. **No platform patch is needed**, and our vendored
  Windows patches (demand-driven vsync, early devices) don't touch that path: activation's
  `window.refresh()` reaches `frame_demand.request()`.
- **Element API:** `div().id(..).role(Role::X).aria_label(..)`, plus `aria_description`,
  `aria_expanded`, `aria_selected`, `aria_toggled`, `aria_value`, `on_a11y_action`. A node exists
  only for an element with both an id and a role. A click listener adds the `Click` action; a
  focusable element adds `Focus`. There are **no setters** for live, modal, hidden or disabled;
  the raw `accesskit::Node` is reachable through `Element::write_a11y_info` (gpui-base's
  `a11y_disabled.rs` wraps an element to do exactly that).
- **Announcements:** no `announce` API. `accesskit_windows` raises `LiveRegionChanged` when a
  node with `live != Off` is added with a name, or its name changes.
- **Cost:** inactive, a few bool checks per element per frame and no allocation. Active, GPUI
  rebuilds and sends the whole tree on **every drawn frame** (AccessKit diffs it, so nothing is
  announced unless something changed). Frames are drawn only on demand (our vsync patch), so
  idle stays idle either way.
- **Cached views lose their nodes** on every frame that reuses them (`reuse_prepaint` doesn't
  replay a11y nodes). Under a screen reader that means nodes vanishing and returning, focus
  dropping to the window root, and live regions re-announcing.
- **Dialogs:** gpui-component's `Dialog` sets `Role::Dialog` on its base host but can't take an
  accessible name (the base dialog is a private field), and nobody sets `modal`.
- **Tests:** a11y is **never active** in `TestAppContext`, and `debug_a11y_tree_json` is `None`
  there. What works: gpui-base's observation (`.test_support()`), queried with
  `gpui_kit::test::TestQueryExt` (`elements`, `find_by_label`, `find_all_by_role`), which builds
  each observed element's node from `a11y_role()` + `write_a11y_info()` with no active flag, and
  reports `focused()` for elements tracked as `.test_support().track_focus(&handle)`.

## Scope

**In:**

| Surface | What |
|---|---|
| Rail | Roles, names and states for the top row's + (Add project), each group header (toggle, grip, +, ⋯), each group body, each lane's buttons (health glyph, folder, shell, diff), the daemon card and the dock's footer buttons; the Tab stops React has, with focus-visible rings; the drag announcements |
| Board | Roles, names and states on the header buttons (show done, + New), the side lanes' collapse toggles, the tag filter, task cards and their buttons (Claim, Release, Dispatch, the "Dispatch to…" caret), the inspector toggle and its buttons; Tab stops on the board's singleton controls |
| Pane | The terminal pane as `Role::Terminal` named by its lane; the status overlay, the drive banner, the update hint and the transfer overlay as polite live regions; the search bar's buttons; the Cancel focus ring |
| Dialogs | The six app dialogs and the task form: `Role::Dialog`, **named by the title and described by the description**, **modal**; the existing focus trap and focus return asserted; the keybinding help labelled |
| Settings | What is on trunk: the dock's Settings button and the lane health glyph that opens Settings at Health. The drawer itself is being built elsewhere; a checklist for it is below |
| Shell | The TopBar's view switch (Board/Focus/Grid) as toggle buttons, the breadcrumb as a label |
| Cached views | Drawn uncached while a11y is active, so their nodes never drop out |
| Kill switches | `KEITORA_A11Y=off` (no AccessKit at all) and `KEITORA_GPUI_A11Y=stock` (the GPUI a11y patches do nothing; see R9) |

**Out (noted for other tasks):** the settings drawer's own controls (#95, checklist below);
toasts' and banners' live-region review beyond what they already set (#90/#96 own them; they
keep their current roles); a terminal text model for screen readers (React's xterm.js doesn't
expose one either: no `screenReaderMode`); an upstream fix for GPUI's cached-view node loss and
its per-frame rebuild (offered upstream by the user, P9); the diff viewer (it has its own task
and its own a11y follow-up).

## Architecture

```
gpui/app/src/a11y.rs          (new)  the app's a11y toolkit
  ├─ A11yFlags<E>                    element wrapper: write_a11y_info sets live / modal / hidden
  │                                  (gpui-base's A11yDisabled pattern; no layout node, no focus stop)
  ├─ cached_view(view, style, window) .cached(style) unless a11y is active (or a test forces it)
  ├─ Announcer region                one polite live node, keyed per surface, uncached
  └─ kill switch                     KEITORA_A11Y=off → Application::new_inaccessible

gpui/model/src/a11y_labels.rs (new)  pure label text, ported from React (tested like the rest of the model)
gpui/model/src/rail_announce.rs (new) the drag announcer: React's four strings, one per new slot

gpui/vendor/gpui-base         (new)  patch 0001: base Dialog host gets modal + an accessible description
gpui/vendor/gpui-component    (new)  patch 0001: component Dialog passes a name + description through
perf/gpui-patches/gpui-base/0001-dialog-a11y.patch
perf/gpui-patches/gpui-component/0001-dialog-a11y.patch
perf/gpui-patches/apply.ps1           crate table (shape agreed with tibs-b0, below)
```

Glossary terms used here: **Rail**, **Focus view**, **Pane**, **Session**, **Live tail**. New
words in this plan: *announcer* (the one live node a surface speaks through) and *a11y active*
(a UIA client has asked the window for its tree).

## Technical design

### 1. The toolkit (`gpui/app/src/a11y.rs`)

- **`A11yFlags<E>`** wraps an element and forwards everything (layout, prepaint, paint, role,
  synthetic children); in `write_a11y_info` it calls the inner one, then
  `node.set_live(Live::Polite)`, `node.set_modal()` or `node.set_hidden()` per its flags.
  Extension trait `A11yFlagsExt::{a11y_live(), a11y_modal()}` on `Stateful<E>`, and on gpui-base's
  `Observed<E>` under test-support (`map_inner`, as `A11yDisabledExt` does), so an observed
  element keeps its observation. Unit-tested by building an element and reading
  `write_a11y_info` into a fresh node (gpui-base's own `node_of` pattern).
- **`cached_view`**: every `.cached(style)` in the app goes through
  `a11y::cached_view(view, style, window, cx)`. Inactive (always in tests and for most users) it
  is exactly `.cached(style)`. Active, it returns the view uncached inside a div with the same
  style refinement, so its nodes are rebuilt every frame with the rest of the tree. A test-only
  global (`ForceA11y`) takes the active branch, so a test can render every surface uncached.
  Sites: rail groups and dock (`rail.rs`), board lanes, rows and inspector (`board/mod.rs`),
  stage and grid panes, pane overlays and banners (`focus/mod.rs`), the perf overlay
  (`focus/app_overlays.rs`). (`spinner.rs`'s call is test code.)
- **Kill switch**: `main.rs` builds the app with
  `Application::new_inaccessible(current_platform(false))` when `KEITORA_A11Y=off`; the parse is a
  pure function with a test.

### 2. Labels (`keitora_ui_model::a11y_labels`)

Ported text, each with React's source in a doc comment: `group_aria_label` already exists in
`rail_group_view.rs` and is reused for the group toggle. New: `reorder_label(key)` ("Reorder
{key}"), `new_worktree_label(key)` ("New worktree in {key}"), `group_actions_label(key)` ("{key}
actions"), `group_body_label(key)` ("{key} worktrees"), `lane_folder_label(name)` ("Open folder
for {name}"), `lane_shell_label(name)` ("{SHELL_LABEL} in {name}"), `lane_diff_label(name)` ("View
diff for {name}"), `lane_collapse_label(collapsed)` ("Expand lane"/"Collapse lane"),
`inspector_toggle_label(collapsed)`, `pane_label(project, worktree)`. Health already has
`glyph_label`. Labels are computed where the existing per-lane caches are built (group.rs
`LaneLabels`/`Cache`), so a render that rebuilds nothing computes nothing new.

### 3. Rail

- Top row +: `Role::Button`, "Add project", Tab stop.
- Group header toggle: `Role::Button`, name `group_aria_label`, `aria_expanded(open)`,
  `aria_selected(is_active)` (React's `aria-current`; AccessKit has no "current", and Selected is
  what UIA readers speak for the active item; departure noted), Tab stop, focus-visible ring
  (React `.rail-group-toggle:focus-visible`: 1.5 px `accent-text` inset).
- Grip: `Role::Button`, "Reorder {key}" (today it has only a tooltip), keeps its Tab stop and its
  reorder keys. + and ⋯: `Role::Button`, their labels, `aria_expanded(menu open)` on ⋯, Tab stops.
- Group body: `Role::Group`, "{key} worktrees".
- Lane: the row stays a click target with no Tab stop, as in React (keyboard users select lanes
  with the Ctrl+N chords and Ctrl+arrows); it gets `Role::Button`, named by the worktree name,
  `aria_selected(selected)`. Its folder, shell and diff buttons and the health glyph:
  `Role::Button`, their labels, Tab stops with rings.
- Daemon card: the offline badge `Role::Button` ("Daemon offline — click to retry", React's
  title), restart button labelled. Footer: Settings, perf (`aria_toggled` pressed, React
  `aria-pressed`), shortcuts as buttons with Tab stops.
- Focus handles: the group view keeps one handle per header control (it already keeps grip and
  ⋯) and a per-lane map of handles, created on first render of that lane and dropped with it.
  GPUI's Tab order is the frame's paint order, which is the React DOM order here.
- The Rail never traps Tab: the existing `tab_and_copy_resolve_as_the_root_and_the_pane_say`
  test stays, and a new focus-order test walks Tab from the top row through every stop and out
  of the Rail into the stage.

### 4. Drag announcements

`keitora_ui_model::rail_announce::Announcer` holds the slot last spoken. Its methods return
React's strings (`RailProjects.tsx`): `start(key, from, n)` → "Picked up {key}, position {from+1}
of {n}."; `moved(key, slot, from, n)` → "{key} will move to position {landing} of {n}." only when
`landing` differs from the last spoken; `dropped` → "{key} dropped at position {landing} of
{n}."; `cancelled(key)` → "Reorder cancelled. {key} is back where it was." `landing` is
`landing_index(slot, from) + 1` (already ported in `rail_drop.rs`). The rail store calls it from
`begin_drag`, `begin_keyboard_drag`, `drag_to`/`step_keyboard_drag`, `drop_drag` and
`cancel_drag`, and keeps the latest message. The rail's root (drawn uncached) renders one
announcer node: `Role::Status`, `a11y_live()`, named by the message. The store changes only
when a drag changes slot, so this adds no renders: the drag already re-renders the rail on
those changes. AccessKit says nothing for an unchanged name, which is exactly React's "once per
new slot".

### 5. Board

Roles and names as React's: the header's show-done toggle (`aria_toggled`), + New, the done
lane's toggle ("Expand lane"/"Collapse lane", `aria_expanded`), the tag filter trigger ("Filter
by tag") and its search field ("Search tags"), tag options as checkboxes (`aria_toggled`), task
cards (`Role::Button` named by the title, `aria_selected` when selected), their Claim, Release,
Dispatch and caret ("Dispatch to…") buttons, the inspector toggle (labels and `aria_expanded`)
and its buttons. Tab stops on the board's singletons (show done, + New, done toggle, tag filter,
inspector toggle). **Departure:** card buttons are reachable by Narrator's scan mode and invoke
through the `Click` action, but aren't Tab stops (the board has no per-card keyboard model yet,
and a Tab stop per card button needs per-card focus handles); noted for a follow-up.

### 6. Pane

- The pane root: `Role::Terminal`, named `pane_label` ("{worktree} terminal, {project}"), so
  focusing a pane says which one. It keeps Tab and Ctrl+C (`terminal::SendKey`,
  `ClipboardChord`): no new bindings.
- The status overlay, the drive banner and the transfer overlay: `Role::Status` (they have it)
  plus `a11y_live()` (React `aria-live="polite"`); the update hint keeps `Role::Status` without
  live, as React. The spinners keep their `ProgressIndicator` labels ("Connecting",
  "Recovering", "Transferring"/"Switching").
- **Cancel focus ring (b):** the transfer overlay's Cancel gets
  `.focus_visible(|s| s.border_color(accent_text).border_2())` style matching React's ring, and a
  test that the focused Cancel paints its ring style (screenshot in both themes).
- The pane is drawn through `cached_view`, so the hidden-pane zero-work rules and the eager
  present are untouched: nothing in `present.rs` or `ByteStream::pump` changes.

### 7. Dialogs

- **Patches** (ADR 0003, `perf/gpui-patches/`):
  - `gpui-base/0001-dialog-a11y.patch`, `src/dialog.rs`: `Dialog::accessibility_description`,
    and in the host element's chain `set_modal()` and `set_description` through a
    `write_a11y_info` wrapper (the host div has no other hook). `src/lib.rs`: a
    `KEITORA_PATCHES` const.
  - `gpui-component/0001-dialog-a11y.patch`, `src/dialog/dialog.rs`: `Dialog::accessibility_label`
    and `accessibility_description`, stored on the component and forwarded through new
    `BaseDialogRoot` passthroughs where the base host is configured. `src/lib.rs`: a
    `KEITORA_PATCHES` const.
  - Both read `KEITORA_GPUI_A11Y=stock` once (R9): then the passthroughs and the modal flag do
    nothing (upstream's tree).
- **App:** `dialog::frame` passes `Frame::title` as the name and `Frame::description` as the
  description. Focus trap and return already come from gpui-component; tests assert both on the
  confirm and new-worktree dialogs (Tab stays inside; Escape returns focus to the trigger).
- **Departure:** the dialogs' footer buttons are plain elements, not Tab stops (`dialogs.md`: the
  surface keeps the keyboard so Enter reaches `on_ok`). Radix tabs through them. Narrator reaches
  them in scan mode and invokes them via `Click`. Kept as is; recorded.
- The keybinding help: its card `Role::Dialog` named "Keyboard shortcuts" with `a11y_modal()`
  through `A11yFlags` (no patch: it's our element), its ✕ "Close".

### 8. Settings (trunk) and the drawer checklist

On trunk only the dock's Settings button and the health glyph exist; both are covered in the
Rail section. **Checklist for the settings drawer (#95)**: `settings-drawer-checklist.md`.

### 9. Perf

- Inactive: the only new per-frame work is GPUI's own bool checks on elements we gave roles to;
  labels are computed in the existing caches; no view gains a notify, timer or subscription.
  **Tests:** (1) N idle frames (`render_frame` with nothing changed) add zero group, rail and pane
  renders, and the a11y label builders run zero times (a test counter in `a11y_labels`'s callers,
  compiled only under `cfg(test)`/`perf`, like `counters.rs`); (2) N frames of terminal output on
  the shown pane add zero rail/group renders and zero label builds; (3) with a11y inactive, every
  `cached_view` site still caches (render counts after an unrelated change stay at their cached
  values); (4) a drag's announcement adds no renders beyond the drag's own.
- Active: GPUI's per-frame rebuild is upstream's (documented, offered upstream); idle stays at
  zero frames because nothing in a11y requests frames.
- The perf harness: run the targeted suites (`rail-idle-reduced`, `focus-typing-mock`,
  `rail-live-large`) if it starts within a few minutes, else "perf deferred to orchestrator quiet
  pass". Never `--update-baselines`.

### 10. Narrator

`narrator-smoke.md`: exact steps for a hands-on Windows Narrator pass over every surface above,
owed to the user.

## Patch order (agreed with tibs-b0)

`apply.ps1` becomes a crate table of rows `{Name, Patches, Leave}` (the shape on tibs-b0's
branch), checked in this fixed order:

1. `gpui-pre-windows`: top-level `perf/gpui-patches/NNNN-*.patch` (0001, 0002 today);
2. `gpui-pre`: `perf/gpui-patches/gpui-pre/` (tibs-b0's `0001-timed-glyph-animation`, `Leave =
   examples`);
3. `gpui-base`: `perf/gpui-patches/gpui-base/` (this task's `0001-dialog-a11y`);
4. `gpui-component`: `perf/gpui-patches/gpui-component/` (this task's `0001-dialog-a11y`, then
   `0002-menu-item-names`).

Whoever lands second adds their rows to the other's table. This task doesn't touch `gpui-pre`
(tibs-b0's patch edits `src/window.rs`, `src/app.rs`, `src/scene.rs`, `src/elements/svg.rs`,
`src/gpui.rs`); the cached-view fix stays app-side for that reason too. Each crate reports a
`KEITORA_PATCHES` const the same way tibs-b0's core patch does.

## Dependencies

#98 keymap (Tab decisions) and #92 dialogs: both on trunk. The settings drawer (#95) is in
another worktree: covered by the checklist only. tibs-b0's gpui-pre patch: independent crate;
`apply.ps1` table rows merge.

## Risks

- **Tests can't see the live tree.** Observation proves roles, names, states and focus, not the
  tree's parent/child shape, live or modal flags, or the cached-view fix under a real client.
  Mitigation: unit tests on `write_a11y_info` for the flags, a forced-active rendering test for
  `cached_view`, and the Narrator smoke owed to the user.
- **Debug panics under a screen reader** (duplicate node ids, two focused nodes). Mitigation:
  every node id is unique by construction (ids.rs keys), no `text!` in loops, one tracked
  element per focus handle; a test asserts no duplicate observed paths per surface.
- **Uncached drawing under a screen reader** costs a full redraw per drawn frame for AT users.
  Accepted; it's correctness over speed until GPUI replays a11y nodes on reuse.
- **Vendored crates add source to the repo** (gpui-base ~6 MB, gpui-component ~5 MB). Accepted
  per ADR 0003; the patches are small and `apply.ps1 -Check` guards drift.
- **Merge with tibs-b0's `apply.ps1`.** Mitigated by the agreed table shape.

## Open questions (decided)

1. *Patch gpui-pre centrally for cached views, or app-side?* App-side (`cached_view`): outside
   tests, gpui-base and gpui-component call `.cached` only in the dock (`dock/tab_panel.rs`,
   unused by the app), so the app's sites are the ones that matter; it needs no third vendored
   crate, and it doesn't overlap tibs-b0's gpui-pre files (P9: smallest upstream change). A
   one-line `!is_active()` patch in `view.rs` would cost the same; the real fix (replaying a
   view's a11y node range on reuse) is a follow-up, see R1.
2. *Modal: patch or app-side hide-the-background?* Patch (gpui-base): the background is drawn
   outside the dialog's deferred layer and we can't test where a deferred element lands in the
   tree, so hiding it risks hiding the dialog itself.
3. *Dialog buttons as Tab stops?* No: dialogs.md's design (Enter → `on_ok`, no double fire)
   wins; recorded departure.
4. *`aria-current` for the active group?* `aria_selected` (AccessKit has no current); departure.

## Complexity

**Large**: cross-cutting (rail, board, pane, dialogs, shell), two new vendored crates and a patch
tooling change, ~25 files. All stages run: Fracture (three documents: toolkit and patches,
surfaces, verification), Singletonize, Loss check.

## Refinement: binding revisions

Each cycle's findings, as decided. Where a revision and the text above disagree, the revision
wins.

### Cycle 1 (fact check: sonnet; adversarial review: opus)

- **R1. `cached_view`'s cost under assistive technology is a full re-render per drawn frame**
  (FocusShell renders on every pane batch and the rail is its uncached child, so with a UIA
  client attached every output batch re-renders every group, overlay and banner, and every grid
  pane). Accepted: correctness first, and only for users with a UIA client attached. Recorded in
  the perf section and the final report; a `ForceA11y` test counts group renders per output
  batch so the cost is measured, not guessed. **Follow-up (not this task):** a `gpui-pre` patch
  to `src/view.rs` that replays a cached view's a11y node range on reuse (prepaint already
  replays its other state), which keeps caching under a screen reader. `view.rs` is not in
  tibs-b0's file list, so it can follow their patch.
- **R2. Tab stops cost a tab-stop map insert per tracked handle per frame**, painted or replayed,
  for every user. Kept (React parity: every rail button is a Tab stop), measured in
  `rail-live-large`/`focus-typing-mock` if the harness runs, and recorded as a known cost. Lane
  handles exist only for available lanes that render buttons.
- **R3. A mouse press never moves the keyboard to a new stop** (`a11y::tab_stop` prevents the
  default on left mouse down, as the grip does). Test: click a lane's folder button, the pane
  keeps the keyboard.
- **R4. A group header's actions show while any of them has the keyboard** (React's
  `:focus-within`), not only the grip.
- **R5. Menu items get names.** The app's menus are custom element items, which gpui-component
  names `None`. New patch `gpui-component/0002-menu-item-names.patch` (`src/menu/popup_menu.rs`):
  `PopupMenuItem::accessibility_label` stored on `ElementItem` and returned by `a11y_label()`;
  `menu.rs` passes each row's label. Test: an open project menu's items are named.
- **R6. Focus never points at nothing:** when a lane's handles are dropped (the lane left or its
  group collapsed) while one of them has the keyboard, the keyboard moves to the group's toggle.
  Test.
- **R7. Tab order follows the reading order for a pinned group:** each group card is a
  `tab_group`; its header handles have `tab_index(0)`, its lane handles `tab_index(1)`. Test with
  a pinned header.
- **R8. Tab reaches the terminal:** the visible stage pane's handle is a Tab stop (React's xterm
  textarea is in the DOM's Tab order), so Tab from the rail's last stop reaches the pane; inside,
  the pane keeps Tab and Shift+Tab for the shell (as xterm does), and the Ctrl+N chords and
  Ctrl+arrows leave it. Hidden panes aren't painted, so they're never Tab stops.
- **R9. Dialog patch text, corrected.** gpui-base's `Dialog::accessibility_label` already exists;
  the gpui-base patch adds the description (`aria_description` on the host) and modal (through
  `a11y_synthetic_children`, the host's only use of that slot). Modal can't be observed in tests
  (synthetic children run only while a11y is active): covered by the Narrator pass. App tests
  assert the dialog's name and description through observation, and that `KEITORA_PATCHES` of
  both crates list the patches (the vendored crates' own tests don't run in the workspace).
  One switch for all three patches: `KEITORA_GPUI_A11Y=stock`.
- **R10. Focus trap and return are asserted on the new-worktree dialog** (it has an Input), with a
  trigger that isn't the pane; the confirm dialog has no Tab stops by design.
- **R11. A finished drag's message is cleared** on the rail's next render after it was shown, so
  a live node re-added later (Narrator starting) doesn't speak a stale drop. The announcer is
  driven from the store (`drag_to` covers pointer moves and autoscroll ticks, `step_keyboard_drag`
  keyboard steps; drop, cancel, orphan cancel and focus-loss cancel all go through
  `drop_drag`/`cancel_drag`).
- **R12. Roles:** a lane row is `Role::ListItem` (named by the worktree, `aria_selected` when
  selected) inside the group body as `Role::List` named "{key} worktrees" (GPUI exposes no plain
  text, so the lane needs a node to be read at all; React's row is a plain div). Disabled
  controls say so: `A11yFlags` gains `a11y_disabled(bool)`. `A11yFlags` forwards
  `InteractiveElement`/`Styled`, so it goes before `.test_support()` and the observation sees
  `disabled`. Under `ForceA11y`, a test compares element bounds at every `cached_view` site with
  the cached layout.
- **Fact-check corrections:** React's Cancel has the browser's default outline, so the GPUI ring
  reuses the rail's ring (1.5 px `accent-text`) rather than claiming a React match; React's
  TopBar switch, lane row and keybinding help carry no ARIA, so their roles here are additions
  (GPUI has no plain-text fallback), not parity; `Observed::map_inner` is crate-private, hence
  R12's ordering; a tracked handle needs `.tab_stop(true)` on the handle itself (the element's
  `tab_stop` applies only to GPUI's own handles), and `more_focus` isn't one today.

### Cycle 2 (adversarial re-review of R1–R12: opus)

- **R2'. Lane buttons are keyboard stops only while the keyboard is in the Rail** (replaces R2's
  "kept"). Every tracked handle costs a tab-stop insert on every drawn frame, painted or replayed
  (about 420 for 12 open groups of 10 lanes, tens of µs on every typing frame), and the task
  forbids per-frame cost. So each lane's folder, shell, diff and health buttons track their
  handles only while `rail.focus` contains the keyboard (read fresh in render: a focus change
  refreshes the window, so cached groups re-render then). The always-tracked rail stops are the
  top row's +, each group's toggle, grip and ⋯ (grip and ⋯ are tracked today), and the dock's
  buttons: about one insert per group more than today. Once Tab enters the Rail (at the + or a
  toggle), the lane buttons become stops and Tab walks them in reading order. Test: with the pane
  focused no lane button tracks a handle; with the keyboard in the Rail they all do.
- **R7'. No `tab_group`** (replaces R7): stops sort by a path of tab indices only, so per-card
  groups would visit every header before any lane and put plain stops first. Tab order stays the
  paint order, which is the reading order, except while a header is pinned (it draws after its
  lanes): then that group's lanes come before its header. Recorded as a minor departure.
- **R11'. The drag message is cleared when a UIA client attaches** (replaces R11's "next render"
  rule, which could remove a drop message before Narrator read it): the rail remembers whether
  the last render was a11y-active; on the first active render the message is dropped before the
  node is built, so the activation tree never speaks a stale drop. Otherwise the message stays
  until the next drag replaces it (AccessKit says nothing for an unchanged name).
- **R6'. Focus fallback through `cx.on_focus_lost`** (replaces "in render": `window.focus`
  inside a draw schedules nothing). The rail registers one listener; when the lost focus's
  nearest live ancestor (`window.focus_lost_restore_target`) is the rail's root, it focuses the
  toggle of the group that last held the keyboard (each group records it in render), else the
  rail's root. Lane handles live in the group view keyed by lane name, created when a lane first
  shows and dropped with it, never in render.
- **R8 kept, with its limit stated:** the pane takes Tab and Shift+Tab for the shell, so Tab
  can't leave it (as xterm.js in React); Ctrl+N, Ctrl+arrows and the view switch chords leave
  it. Each painted grid pane is a stop; hidden panes aren't painted. No region-cycle key (F6)
  in this task: a follow-up.
- **R5 extended:** menu headings are named by their text. Disabled menu items aren't marked
  disabled for assistive technology (gpui-component's row has no hook and gpui-base's
  `A11yDisabled` is crate-private): a recorded departure, follow-up.
- **R12 refined:** chained flag calls on an `A11yFlags` merge into one wrapper (inherent
  methods), and a test pins that flags placed before `.test_support()` reach the observation.
