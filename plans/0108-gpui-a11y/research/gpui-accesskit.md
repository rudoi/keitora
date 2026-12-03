# GPUI + AccessKit on Windows: what the crates actually do

Primary sources only. All paths are relative to the cargo registry
(`~/.cargo/registry/src/index.crates.io-*/`) unless prefixed `vendor/` (= `gpui/vendor/gpui-pre-windows`
in this repo) or `app/` (= `gpui/app`). Crate dirs are abbreviated:

| Short | Crate dir |
|---|---|
| `gpui/` | `gpui-pre-0.3.14` (crate name `gpui`) |
| `gpui-win/` | `gpui-pre-windows-0.3.14` |
| `base/` | `gpui-base-0.11.0` |
| `comp/` | `gpui-component-0.11.0` |
| `kit/` | `gpui-kit-0.11.0` |
| `ak/` | `accesskit-0.24.1` |
| `akw/` | `accesskit_windows-0.34.0` |
| `akc/` | `accesskit_consumer-0.38.0` |

## Summary

- **Q1 Platform hook: yes, built in.** The Windows window creates an `accesskit_windows::Adapter` in
  `a11y_init` and answers `WM_GETOBJECT` through it. It activates lazily on the first UIA/MSAA client
  request for the root/client object (from any UIA client, not only a screen reader). There's no cargo
  feature or env var. The kill switch is `Application::new_inaccessible` (or
  `TestAppContext::disable_accessibility`). The **deactivation callback is never wired on Windows**, so
  once a11y turns on it stays on for the life of the window.
- **Q2 Element API:** `StatefulInteractiveElement` (i.e. after `.id(..)`) has `role`, `aria_label`,
  `aria_description`, `aria_value`, `aria_selected`, `aria_expanded`, `aria_toggled`,
  `aria_active_descendant`, `on_a11y_action`, `a11y_synthetic_children`, `accessibility_id` and more.
  There is **no** setter for disabled, modal, live, hidden or labelled-by. The escape hatch is
  `a11y_synthetic_children(|b| b.parent_node().set_live(..))`, which hands you the raw `accesskit::Node`.
  `gpui::Role` and `gpui::AccessibleAction` are re-exported. `Live` is not: use `gpui::accesskit::Live`.
- **Q3 Cost / caching:** when a11y is inactive the cost is a few bool checks per element per frame and no
  allocation (debug builds add one HashMap insert per view render). When it's active, **the full tree is
  rebuilt and sent on every drawn frame**, with no change detection in GPUI. AccessKit diffs the tree, so
  nothing is announced when nothing changed. GPUI also clones the whole update for its debug dump on every
  frame, in release builds too. **Cached views (`AnyView::cached`) lose their a11y nodes on every frame
  that reuses them.** `reuse_prepaint` replays hitboxes, tooltips, the dispatch tree and so on, but not
  a11y nodes, and nothing turns caching off while a11y is active. In practice that means nodes vanish and
  come back, focus drops to the window root, and live regions get announced again when they're re-added.
  Keitora caches board lanes, the inspector and the pane overlays, so this hits us.
- **Q4 Announcements:** there's no `announce` API anywhere. `accesskit_windows` 0.34 raises
  `UIA_LiveRegionChangedEventId` in two cases: when a node whose (inherited) `live != Off` is added with a
  name, or when its name changes. It never raises UIA notification events. So a polite live node whose
  label (or, for `Role::Label`, value) changes works. Setting `live` requires the synthetic-children
  escape hatch.
- **Q5 Dialogs:** `gpui_kit::component::dialog::Dialog` (gpui-component) wraps the private
  `gpui_base::Dialog`. That one sets `Role::Dialog` (or `AlertDialog`), an optional `aria_label`, and a
  focus trap. It **never sets `modal`** and never sets `labelled_by`. The component `Dialog` has no way to
  set the accessible name: `base` is a private field and the `BaseDialogRoot` passthrough omits
  `accessibility_label`. Focus return on close happens in gpui-component's `Root`. Tab order APIs:
  `tab_index`, `tab_stop`, `tab_group`, `track_focus`, and `Window::focus_next`/`focus_prev`.
- **Q6 Tests:** the `TestWindow` platform doesn't implement `a11y_init`, so **a11y is never active in
  tests**. `Window::debug_a11y_tree_json()` is public and present in all builds, but it returns `None` in
  tests. You can't force the active flag through public API. What does work in tests is gpui-base's
  `.test_support()` observation, used through `gpui_kit::test::TestQueryExt` (`find_by_label`,
  `find_all_by_role`). It calls `write_a11y_info` directly and needs no active flag. Unit tests can also
  call `Element::a11y_role()` and `write_a11y_info()` on an element, as gpui-base's own tests do.
- **Q7 Hazards:** with a11y active, debug builds panic on a duplicate node id, on two focused nodes in one
  frame, and on a doubly-claimed active descendant. `role(Role::GenericContainer)` trips a
  `debug_assert` even when a11y is inactive. `QueuedEvents::raise` calls `.unwrap()` on UIA raise
  results, so it can panic in release too.
- **Q8 Patch:** Keitora's vendored Windows patches (demand-driven vsync, early devices) **don't touch**
  the AccessKit path and stay compatible with it. Activation calls `window.refresh()`, which goes through
  the invalidator's platform waker and on to our `frame_demand.request()`. **No platform patch is needed.**
  Minimum work:
  1. **App-side (no patch):** stop calling `.cached(..)` when `window.is_a11y_active()`.
  2. **App-side:** put one live "announcer" node in the root (uncached) view.
  3. **Vendor patch of `gpui-component`** (`src/dialog/dialog.rs`) to pass through
     `accessibility_label`. Optionally patch `gpui-base` too (`src/dialog.rs` for `modal`,
     `src/alert_dialog.rs` for the AlertDialog label).

  A `gpui-pre` (core) patch is only worth it if we'd rather fix the cache loss centrally:
  `src/view.rs:544-550`.

---

## Q1. Windows platform integration

**Adapter creation.** Every window build, unless force-disabled, calls `platform_window.a11y_init(..)`
with three callbacks (activation, action, deactivation) (`gpui/src/window.rs:1761-1826`). The callback
type is `A11yCallbacks` (`gpui/src/platform.rs:1080-1087`). The trait method defaults to a no-op
(`gpui/src/platform.rs:1524`). On Windows, `a11y_init` builds
`accesskit_windows::Adapter::new(HWND, is_focused, action_handler)` and stores it, together with the
activation handler, in `state.a11y` (`gpui-win/src/window.rs:1082-1100`). Only `callbacks.activation` and
`callbacks.action` are used there. **`callbacks.deactivation` is dropped** (`gpui-win/src/window.rs:1082-1099`),
so the active flag never goes back to false on Windows. The deactivation path only ever runs on platforms
that call it (`gpui/src/window.rs:1810-1825`). `Adapter::new` initializes UIA eagerly
(`akw/src/adapter.rs:424-450`, `597-605`) and starts in `State::Inactive` (`akw/src/adapter.rs:444-448`).

**Activation.** `WM_GETOBJECT` is routed to `handle_wm_getobject` (`gpui-win/src/events.rs:159`, `847-862`),
which forwards to `Adapter::handle_wm_getobject` (`akw/src/adapter.rs:535-594`). Any request for
`UiaRootObjectId` or `OBJID_CLIENT` qualifies (`akw/src/adapter.rs:545-548`). While inactive, that calls
`request_initial_tree()` (`akw/src/adapter.rs:555`), i.e. GPUI's activation closure. The closure sets the
`AtomicBool`, queues a message and returns a root-only `TreeUpdate` (`gpui/src/window.rs:1766-1775`,
`1782-1797`). The adapter then becomes `Active` (`akw/src/adapter.rs:556-563`). A foreground task receives
the message and calls `window.refresh()` (`gpui/src/window.rs:1828-1848`). The next frame builds the real
tree. Practical consequence: **any** UIA or MSAA client turns it on, including Narrator, NVDA, Inspect,
Voice Access and other automation tools. Once on, it stays on.

**TreeUpdate delivery.** At the end of `draw_roots`, GPUI calls `platform_window.a11y_tree_update(update)`
if a11y was active at both the start and the end of the frame (`gpui/src/window.rs:4186-4211`). Windows
calls `adapter.update_if_active(|| tree_update)`, drops the `RefCell` borrow, then calls `events.raise()`
(`gpui-win/src/window.rs:1102-1116`). In the Active state, AccessKit diffs the update against its tree and
queues UIA events (`akw/src/adapter.rs:483-489`).

**Focus.** Window activation goes `WM_ACTIVATE` → `adapter.update_window_focus_state(activated)`
(`gpui-win/src/events.rs:96`, `798-809`; `akw/src/adapter.rs:501-522`). Element focus is reported per
frame. A `track_focus` div that has a global id registers `set_focusable`, then `set_focus` if its handle
is focused (`gpui/src/elements/div.rs:2417-2436`). The builder writes `TreeUpdate.focus` from that, or
from the active descendant, falling back to the root (`gpui/src/window/a11y.rs:564-584`). When focus
moves, AccessKit raises `UIA_AutomationFocusChangedEventId` (`akw/src/adapter.rs:27-32`, `342-346`).

**Kill switches.**
- `Application::new_inaccessible(platform)` sets `accessibility_force_disabled`
  (`gpui/src/app.rs:250-263`, `981-983`). Window creation then skips `a11y_init` entirely
  (`gpui/src/window.rs:1765`).
- `TestAppContext::disable_accessibility()` does the same thing for tests (`gpui/src/app/test_context.rs:209-212`).
- `Window::is_a11y_enabled()` and `Window::is_a11y_active()` are public queries
  (`gpui/src/window.rs:7532-7548`).
- There is no cargo feature: `accesskit` is an unconditional dependency (`gpui/Cargo.toml:290-292`, features
  list `gpui/Cargo.toml:53-92`; `gpui-win/Cargo.toml:50-55`). There is no env var (none appears in the
  sources above).

## Q2. Element-level API (exact names)

**`Element` trait hooks** (`gpui/src/element.rs`):
- `fn a11y_role(&self) -> Option<accesskit::Role>` (default `None`) (`:113-115`).
- `fn write_a11y_info(&self, _node: &mut accesskit::Node)` (`:121`).
- `fn a11y_synthetic_children(&mut self, _prepaint: &mut Self::PrepaintState, _builder: &mut A11ySubtreeBuilder)` (`:132-137`).

A node is emitted only if the element has a global id **and** a role (`gpui/src/element.rs:436-450`).
The node id is the hash of the `GlobalElementId` (`gpui/src/element.rs:261-263`).

**`InteractiveElement`** (`gpui/src/elements/div.rs:792`):
- `fn id(self, id) -> Stateful<Self>` (`:803-807`).
- `track_focus(&FocusHandle)` (`:812-816`).
- `tab_stop(bool)` (`:824`).
- `tab_index(isize)` (`:833-838`).
- `tab_group()` (`:844-850`).

**`StatefulInteractiveElement`** (`gpui/src/elements/div.rs:1353`; implemented for `Stateful<E>` at `:4189`).
So `div().id(..).role(..).aria_label(..)` is exactly the shape of the API.

| Method | Signature | Line |
|---|---|---|
| `role` | `fn role(self, role: accesskit::Role) -> Self` (`debug_assert!` against `GenericContainer`) | `:1357-1364` |
| `accessibility_id` | `fn accessibility_id(self, id: impl Into<SharedString>)` (UIA AutomationId) | `:1373-1376` |
| `aria_label` | `fn aria_label(self, label: impl Into<SharedString>)` | `:1379` |
| `aria_description` | `impl Into<SharedString>` | `:1388` |
| `aria_keyshortcuts` | `impl Into<SharedString>` | `:1398` |
| `aria_active_descendant` | `fn aria_active_descendant(self)` (set on the *child*; honoured only under a focused ancestor) | `:1418-1421` |
| `a11y_synthetic_children` | `fn a11y_synthetic_children(self, f: impl FnOnce(&mut A11ySubtreeBuilder) + 'static)` | `:1432-1438` |
| `aria_selected` / `aria_expanded` | `bool` | `:1441`, `:1447` |
| `aria_toggled` | `accesskit::Toggled` (checked state) | `:1453` |
| `aria_numeric_value`, `_step`, `aria_min_numeric_value`, `aria_max_numeric_value` | `f64` | `:1459-1495` |
| `aria_value` / `aria_placeholder` | `impl Into<SharedString>` | `:1473`, `:1480` |
| `aria_orientation` | `accesskit::Orientation` | `:1498` |
| `aria_level`, `aria_position_in_set`, `aria_size_of_set`, `aria_row_index`, `aria_column_index`, `aria_row_count`, `aria_column_count` | `usize` | `:1504-1543` |
| `on_a11y_action` | `fn on_a11y_action(self, action: accesskit::Action, listener: impl FnMut(Option<&accesskit::ActionData>, &mut Window, &mut App) + 'static)` | `:1550-1560` |
| `focusable` | `fn focusable(self)` | `:1563` |

The setters are written into the node by `Interactivity::write_a11y_info` (`gpui/src/elements/div.rs:3639-3712`).
That function also automatically adds `Action::Click` when there are click listeners and `Action::Focus`
when the element is focusable (`:3703-3708`). An unhandled `Click` falls back to a synthesized mouse down/up
at the node's centre. `Focus` focuses the handle and `Blur` blurs (`gpui/src/window.rs:7594-7625`).
`Window::on_a11y_action(node_id, action, listener)` is public (`gpui/src/window.rs:7560-7571`). Listeners are
registered in paint, and only while a11y is active (`gpui/src/elements/div.rs:2702-2715`).

**Missing setters:** disabled, modal, hidden, live, busy and labelled-by. None of them exist in gpui. A
grep for `set_live|set_disabled|set_modal|labelled_by` in `gpui/src` finds no setters, and gpui-base says
so explicitly: "GPUI has no `aria_disabled` setter" (`base/src/a11y_disabled.rs:3`). gpui-base works
around it with a wrapper element that calls `node.set_disabled()` (`base/src/a11y_disabled.rs:122-127`).
The general escape hatch is `A11ySubtreeBuilder::parent_node() -> &mut accesskit::Node`
(`gpui/src/window/a11y.rs:363-368`). It runs after prepaint, only when the node exists
(`gpui/src/element.rs:484-507`). The raw node exposes `set_live` (`ak/src/lib.rs:2139`), `set_modal`
(`:1808`), `set_disabled` (`:1816`), `set_hidden` (`:1801`) and `set_labelled_by` (`:1886`). `Live` is
`Off | Polite | Assertive` (`ak/src/lib.rs:584-588`).

**Synthetic children:** `A11ySubtreeBuilder::synthetic_node_id(key: impl Hash) -> NodeId`
(`gpui/src/window/a11y.rs:335-340`) and `push_child(id, node) -> bool` (`:346-361`).

**Text:** `text!("..")` produces `Text` with an id derived from the source location
(`gpui/src/elements/text.rs:159-167`). `text!(id = x, "..")` sets an explicit id. Also available:
`Text::new(id, text)` (`:78`), `Text::new_inaccessible(text)` (no id, no node) (`:92`) and
`.with_id(..)` (`:103`). A `Text` that has an id is `Role::Label` with the text as its **value**
(`:181-191`). The same goes for `InteractiveText` (`:1076-1082`). Plain `&str`/`SharedString` children
produce no node, since only those two text elements override `a11y_role` in `text.rs`. The guide's
duplicate-id footgun is `text!` inside a `.map()` (`gpui/src/_accessibility.rs:135-166`).

**Re-exports:** `pub extern crate accesskit` (`gpui/src/gpui.rs:5`) and
`pub use accesskit::{Action as AccessibleAction, Orientation, Role, Toggled}` (`gpui/src/gpui.rs:115`).
`kit` re-exports all of gpui (`kit/src/lib.rs:101`), so `gpui_kit::Role` works (the app already uses it,
`app/src/banners.rs:486`). `Live` needs `gpui::accesskit::Live`.

## Q3. Per-frame cost and cached views

**Inactive.** `draw_roots` calls `sync_active_flag()`, which is one atomic load
(`gpui/src/window.rs:4087`; `gpui/src/window/a11y.rs:212-214`). `begin_frame` is skipped
(`gpui/src/window.rs:4088-4090`). Every element prepaint checks `window.a11y.is_active()`, a bool
(`gpui/src/element.rs:436`). Divs check it again for focus and active descendant
(`gpui/src/elements/div.rs:2420`, `2438`) and in paint (`:2702`). At the end of the frame there's one more
atomic load and no `end_frame` (`gpui/src/window.rs:4186-4193`). That's no allocation. The builder
methods (`aria_label(..)` and so on) still store their `SharedString` in `Interactivity` regardless. Debug
builds only: one `HashMap` insert per view render (`gpui/src/view.rs:186-192`).

**Active: full rebuild every drawn frame.** `begin_frame` clears everything and pushes a fresh root
(`gpui/src/window/a11y.rs:275-280`, `474-490`). Nodes are created during prepaint
(`gpui/src/element.rs:436-508`). `finalize` emits *all* nodes and sets `tree: Some(..)`
(`gpui/src/window/a11y.rs:544-587`). `repair_tree_update` then builds a `HashSet` of every id on every
frame (`:591-633`). `end_frame` also clones the full `TreeUpdate` into `A11yDebug` and calls
`chrono::Local::now()`. This isn't `cfg`-gated, so it happens in release too
(`gpui/src/window/a11y.rs:283-291`; `gpui/src/window/a11y/debug.rs:71-92`). Frames are only drawn when the
window is dirty or a render is forced (`gpui/src/window.rs:2062-2067`). A drawn frame where nothing
semantically changed still sends the full update, because GPUI has no change detection. AccessKit's
consumer compares each node's data (`akc/src/tree.rs:260-281`) and calls `node_updated` only for changed
nodes. So unchanged frames raise **no** UIA events, but they still cost O(nodes) to build, clone, repair
and diff.

**Cached views drop their a11y subtree.** A cached view whose cache key matches, and which isn't dirty or
refreshing, calls `window.reuse_prepaint(range)` and returns without prepainting its element
(`gpui/src/view.rs:544-560`). `reuse_prepaint` replays hitboxes, tooltip requests, accessed element
states, line layouts, the dispatch subtree (including focus) and deferred draws. It does **not** replay
a11y nodes (`gpui/src/window.rs:4423-4473`). `reuse_paint` doesn't replay a11y action listeners either
(`gpui/src/window.rs:4489-4533`). The reuse condition makes no reference to a11y (`gpui/src/view.rs:544-550`).
The only a11y reference in `view.rs` is the debug type-name map (`:186-192`). Effects with a11y active:
- On any frame that reuses a cached view, its nodes are missing from the parent's children. AccessKit
  treats them as unreachable, i.e. removed (`akc/src/tree.rs:250-259`). They're re-added the next time
  the view re-renders.
- If the focused element sits inside a reused view, `set_focus` never runs, so focus falls back to the
  root (`gpui/src/window/a11y.rs:575`). AccessKit then raises a focus change to the window, and back
  again when the view re-renders.
- Re-adding a node that has a name and live != Off raises `LiveRegionChanged` again
  (`akw/src/adapter.rs:257-264`). That's a spurious re-announcement.
- `on_a11y_action` listeners for nodes inside a reused view are gone, because the listeners are cleared
  every frame (`gpui/src/window/a11y.rs:276-278`).
- The activation frame itself is complete. `refresh()` sets `refreshing = true`
  (`gpui/src/window.rs:2734-2739`), which bypasses the cache (`gpui/src/view.rs:550`). The breakage starts
  on the next partial redraw.

Keitora uses cached views in `app/src/board/mod.rs:1278-1287` and `:1380`,
`app/src/focus/mod.rs:1264` and `app/src/focus/app_overlays.rs:30`. gpui-base and gpui-component do too:
inputs (`base/src/input/base/state.rs:7423`, `7626`), tooltips (`comp/src/tooltip.rs:833`), dock panels
(`comp/src/dock/tab_panel.rs:811`) and tables (`comp/src/table/state.rs:3215`).

## Q4. Live-region announcements

- There's no `announce` API in gpui, gpui-base, gpui-component or gpui-win. A grep for
  `fn announce|set_live|Live::Polite|Live::Assertive` matches nothing relevant. The only hits are
  `set_live_size` in `base/src/dock/*` and `akw/src/node.rs`.
- In `accesskit_windows` 0.34:
  - On **node added**, it raises `UIA_LiveRegionChangedEventId` if `name().is_some() && live != Off`
    (`akw/src/adapter.rs:257-264`).
  - On **node updated**, it raises the event if the new name is some, live != Off, and either live
    changed, the node was previously filtered out, or the name changed (`akw/src/adapter.rs:314-325`).
  - `name()` is the **value** for `Role::Label` and the label otherwise (`akw/src/node.rs:404-413`;
    `akc/src/node.rs:727-729`). The label also falls back to `labelled_by` (`akc/src/node.rs:758-777`).
  - `live()` is **inherited** from the nearest ancestor that sets it (`akc/src/node.rs:889-893`), and
    it's exposed as `UIA_LiveSettingPropertyId` (`akw/src/node.rs:546-553`, `1318`).
  - It raises **no UIA notification events**: no `UiaRaiseNotificationEvent` and no "notification"
    string anywhere in `akw/src`.
  - Nodes that are hidden, `GenericContainer` or `TextRun` are filtered out
    (`akc/src/filters.rs:22-34`), and filtered nodes raise nothing (`akw/src/adapter.rs:241-243`).
- **Recipe** for an announcement like "Picked up X, position 2 of 5". In the root (uncached) view,
  render one persistent node every frame:
  `div().id("a11y-announcer").role(Role::Status).aria_label(msg).a11y_synthetic_children(|b| b.parent_node().set_live(accesskit::Live::Polite))`.
  Change `msg` to announce. Caveats:
  - The same string twice in a row raises nothing, because the name didn't change. Alternate a suffix,
    or clear the message and then set it.
  - Keep the node out of cached views, or it'll re-announce on re-add (see Q3).
  - Don't use `Role::GenericContainer`: it's filtered out, and `.role()` debug-asserts on it
    (`gpui/src/elements/div.rs:1358-1361`).
  - Alternative: give a parent `set_live(Polite)` and put a `text!(id = "msg", msg)` inside it. The
    Label's value is its name, and live is inherited.
- `Role::Status`/`Alert` do **not** imply live in AccessKit. Live comes only from the node data
  (`akc/src/node.rs:889-893`).

## Q5. Dialog semantics, focus trap, tab order

**Who's who.** `gpui_kit::component` is `gpui_component` (`kit/src/lib.rs:169-170`).
`comp::dialog::Dialog` (`comp/src/dialog/dialog.rs:321-330`) holds `base: Option<BaseDialogRoot>`, a
**private** field. `BaseDialogRoot` is either `gpui_base::Dialog` or `gpui_base::AlertDialog`
(`comp/src/dialog/dialog.rs:235-238`). The component's constructor installs `gpui_base::Dialog::new(cx)`
(`:375-377`). Its render forwards layer, focus handle, escape, backdrop and so on through the passthroughs
in `BaseDialogRoot` (`:251-291`, used at `:743-760`). **There is no `accessibility_label` passthrough**,
and the public builder (`:399-561`) has no label setter. `title(impl IntoElement)` only stores an
`AnyElement` (`:414-417`); it doesn't become the accessible name or a `labelled_by`. So the app can't set
the dialog's accessible name.

**gpui-base host.** `gpui_base::Dialog` defaults to `role: Role::Dialog` (`base/src/dialog.rs:424-430`).
`pub fn accessibility_label(..)` exists (`:496-499`). `pub(crate) fn role(..)` (`:491-494`) is how
`AlertDialog` sets `Role::AlertDialog` (`base/src/alert_dialog.rs:193-201`). `AlertDialog(Dialog)` keeps
its inner value private and has no label passthrough (`base/src/alert_dialog.rs:193-270`, pub fns listed
at `:196-266`). The host element is
`div().id(("dialog-host", layer)).test_support()…​.role(self.role).when_some(label, aria_label).track_focus(&focus).focus_trap(..)`
(`base/src/dialog.rs:555-576`). It never calls `set_modal` and never calls `labelled_by`. AccessKit would
expose modal through UIA `WindowPattern.IsModal` for dialog roles (`akw/src/node.rs:734-740`, `1495-1496`).
A dialog node being added also raises `UIA_Window_WindowOpenedEventId` (`akw/src/adapter.rs:249-256`).

**Focus trap.** `FocusTrapElement::focus_trap(id, &FocusHandle)` (`base/src/focus_trap.rs:39-48`) wraps the
same element and adds `track_focus` to it (`:129-132`). Registered traps live in a global
`FocusTrapManager` (`:53-110`), and Root intercepts Tab/Shift-Tab to cycle focus inside the trap
(`:21-24`).

**Focus return.** `comp::Root::open_dialog` saves `window.focused()` (or a pending restore) as
`previous_focused_handle` and focuses a new handle (`comp/src/root.rs:400-420`). On close, the previous
handle is returned and focused, after the exit animation when there is one (`comp/src/root.rs:435-450`,
`486-504`). `close_all_dialogs` restores the first dialog's previous focus (`:510-528`).

**Tab traversal (gpui).**
- Element side: `tab_index`, `tab_stop`, `tab_group` and `track_focus` (`gpui/src/elements/div.rs:812-850`).
- Handle side: `FocusHandle::tab_index(isize)` and `tab_stop(bool)` (`gpui/src/window.rs:585-600`).
- `Window::focus_next(cx)` and `focus_prev(cx)` (`gpui/src/window.rs:2801-2820`). Order comes from the
  rendered frame's `tab_stops` (cached views replay theirs: `gpui/src/window.rs:4522-4525`).

## Q6. Testability

- `TestWindow` doesn't override `a11y_init` (no `a11y`/`accesskit` mention in `gpui/src/platform/test/window.rs`).
  It inherits the no-op default (`gpui/src/platform.rs:1524`), so the activation callback can never fire
  and `is_a11y_active()` is always false in `TestAppContext`/`VisualTestContext`.
- `TestPlatform` and `TestWindow` are `pub(crate)` (`gpui/src/platform/test.rs:7-9`), and
  `TestAppContext::build_with_platform` is private (`gpui/src/app/test_context.rs:183-188`), so a test
  can't wrap them. The active flag is a private `Arc<AtomicBool>` in `pub(crate) struct A11y`
  (`gpui/src/window/a11y.rs:126-147`). There's no public setter. The only way to force it would be a
  completely custom `Platform` + `PlatformWindow` (both public traits, `gpui/src/platform.rs:394`, `1283`)
  that calls `(callbacks.activation)()` from `a11y_init`, passed to `Application::with_platform`
  (`gpui/src/app.rs:242-248`). That's heavy, and it gives up the test dispatcher. `VisualTestPlatform`
  delegates `open_window` but is macOS-only (`gpui/src/platform/visual_test.rs:1`, `130-136`;
  `gpui/src/platform.rs:183-184`).
- `pub fn debug_a11y_tree_json(&self) -> Option<String>` is public in every build, with no cfg gate
  (`gpui/src/window.rs:7550-7553`).
  - It returns the last *built* update, captured in `end_frame` (`gpui/src/window/a11y.rs:283-299`), so
    it's `None` until an active frame has happened. That means always `None` in tests.
  - Top-level JSON fields: `root`, `gpui_focus`, `active_descendant_focus`, `frame` (timestamp, frame
    number, title, node count, tab-stop count, viewport, scale), and `nodes` keyed by short ephemeral ids
    (`gpui/src/window/a11y/debug.rs:101-163`).
  - Each node has `accesskit_id`, ordered `children`, and (debug builds only) `element_id`/`view`/
    `source_location`/`synthetic`, plus `aria`. `aria` contains role, `on_action`, label, description,
    value, keyboard_shortcut, access_key, placeholder, tooltip, role_description, selected, expanded,
    toggled, orientation, numeric values, level, position/size of set, and row/column
    (`gpui/src/window/a11y/debug.rs:174-314`).
  - **Not dumped:** disabled, modal, live, hidden, labelled_by and bounds.
- **What works in tests today:**
  - gpui-base's observation layer. `.test_support()` (`base/src/observe.rs:20-32`, real only with
    `test-support`, `base/src/lib.rs:268-269`) wraps an element. In prepaint it builds a scratch
    `accesskit::Node` from `a11y_role()` + `write_a11y_info()`, with **no** active-flag check, and stores
    role, label, description, value, placeholder, checked, selected, expanded, disabled and focus-action
    (`base/src/test_support.rs:474-504`).
  - It's queried through `gpui_kit::test::TestQueryExt` on `Window`: `elements`, `find_by_label`,
    `try_find_by_label`, `find_all_by_label`, `find_all_by_role` (`kit/src/test/query.rs:7-18`, `64-83`).
  - The registration is stored as element state, so cached-view replay keeps it
    (`base/src/test_support.rs:399-400`, `505-515`). That means it **won't** reveal the cached-view loss
    from Q3.
  - It only accepts elements whose `PrepaintState = Option<Hitbox>` (div-like), and they need an id
    (`base/src/test_support.rs:444-456`).
  - Direct unit checks also work: call `element.a11y_role()` / `write_a11y_info(&mut node)` on a built
    element, the way `base/src/a11y_disabled.rs:151-155` and `base/src/dialog.rs:701` do. It doesn't show
    live or modal flags set via synthetic children, because those run only in the active prepaint path
    (`gpui/src/element.rs:484-507`).
  - Pure builder logic (`A11y`/`A11yNodeBuilder`) is unit-tested only inside gpui itself
    (`gpui/src/window/a11y.rs:636-905`), and it's `pub(crate)`.

## Q7. Other hazards (debug panics, warnings)

All of the following fire only while a11y is **active**, except the `GenericContainer` assert:

| Hazard | Behaviour | Source |
|---|---|---|
| Duplicate node id in one frame | `debug_assert!(false, "Duplicate a11y node id")`; release drops the node | `gpui/src/window/a11y.rs:414-420` |
| Two focused nodes (`set_focus` twice) | `panic!` in debug; last-wins in release | `gpui/src/window/a11y.rs:530-542` |
| `set_focus` without `set_focusable` | `panic!` in debug (div always registers first, `div.rs:2423-2425`) | `gpui/src/window/a11y.rs:232-243` |
| Active descendant set on the focused node itself | `panic!` in debug | `gpui/src/window/a11y.rs:258-268` |
| Active descendant claimed twice | `panic!` in debug | `gpui/src/window/a11y.rs:513-528` |
| Active descendant not in tree at finalize | `panic!` in debug | `gpui/src/window/a11y.rs:564-573` |
| Push/pop imbalance | `debug_assert`s | `gpui/src/window/a11y.rs:412`, `466`, `546-547` |
| `.role(Role::GenericContainer)` | `debug_assert!` **always**, even inactive | `gpui/src/elements/div.rs:1358-1361` |
| UIA raise failure | `.unwrap()`, so it panics **in release too** | `akw/src/adapter.rs:648`, `664` |
| AccessKit invalid update (orphans) | `panic!`; GPUI pre-repairs focus and child refs | `akc/src/tree.rs:306-319`; `gpui/src/window/a11y.rs:591-633` |

Warnings: a focused element with no node logs `info` once per focus change
(`gpui/src/window/a11y.rs:193-202`; triggered at `gpui/src/elements/div.rs:2427-2434` and
`gpui/src/window/a11y.rs:249-255`). There's no warning for a role set without an id (the node is
silently skipped, `gpui/src/element.rs:437-438`).

Practical rule: in debug runs under a screen reader, any `text!` in a loop without `with_id`, and any
focus handle tracked by two id'd elements, crashes the app. Tests are safe, because a11y is never active
(Q6).

## Q8. Conclusion: do we need a vendored GPUI patch?

**Platform hook: no.** The Windows AccessKit adapter is already complete in `gpui-win`. Our vendored copy
has the same `a11y_init`/`a11y_tree_update` (`vendor/src/window.rs:1109-1135`). Our patches don't touch
any a11y line: the diff against the registry copy only changes frame demand and early devices
(`vendor/PATCHED.md`; `vendor/src/events.rs:248`, `1378-1380`, `1413`; `vendor/src/window.rs:60`, `163`,
`1052-1055`, `1070-1083`). There's one compatibility point: activation's `window.refresh()` →
`invalidator.set_dirty(true)` → platform waker (`gpui/src/window.rs:205-224`, `2143`), which is our
`frame_waker` → `frame_demand.request()` (`vendor/src/window.rs:1076-1083`). So with on-demand frames, the
first real tree still gets drawn. AccessKit events are raised inside `a11y_tree_update` during draw. They
don't need extra frames.

**Recommended minimum:**
1. **Cached views (app, no patch).** Wherever the app calls `.cached(style)`
   (`app/src/board/mod.rs:1278-1287`, `:1380`; `app/src/focus/mod.rs:1264`;
   `app/src/focus/app_overlays.rs:30`), skip caching when `window.is_a11y_active()`
   (`gpui/src/window.rs:7546`). The activation refresh re-renders everything with the flag already true
   (`gpui/src/window.rs:4087-4089`, `1838`). Cost: AT users lose view caching. Because Windows never
   deactivates, that lasts until restart. This doesn't cover caches inside gpui-base/gpui-component (Q3
   list). If those matter (tooltips, inputs, tables), make the central fix instead: patch **`gpui-pre`
   `src/view.rs:544-550`** to add `&& !window.a11y.is_active()` to the reuse condition. That requires
   vendoring `gpui-pre` as well, which we don't do today.
2. **Announcements (app, no patch).** One persistent live node in the root view, as in the Q4 recipe.
3. **Dialog name (vendor patch, smallest).** Vendor **`gpui-component` 0.11.0**, file
   `src/dialog/dialog.rs`:
   - Add `accessibility_label: Option<SharedString>` to `Dialog` (`:323-330`) and a public
     `pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self`.
   - Add a `BaseDialogRoot::accessibility_label` passthrough next to the others (`:251-291`). The
     `Dialog` arm calls `gpui_base::Dialog::accessibility_label` (`base/src/dialog.rs:496-499`).
   - Chain it in render where the base host is configured (`:743-760`).

   For **AlertDialog** names, also vendor **`gpui-base` 0.11.0** `src/alert_dialog.rs` and add a
   passthrough `pub fn accessibility_label(mut self, l) -> Self { self.0 = self.0.accessibility_label(l); self }`
   to `impl AlertDialog` (`:195-270`). That's needed because the inner `Dialog` is private (`:193`).
4. **Modal flag (optional, gpui-base patch).** In `base/src/dialog.rs:570-575`, add
   `.a11y_synthetic_children(|b| { b.parent_node().set_modal(); })` to the host div. UIA exposes it as
   `WindowPattern.IsModal` (`akw/src/node.rs:734-740`).
5. **Perf note (no action needed unless measured).** With a11y active, each drawn frame clones the full
   tree for the debug dump (`gpui/src/window/a11y.rs:285-291`). Trimming that would be a `gpui-pre`
   patch. Leave it until a probe shows it matters (only AT users pay it).
