//! The app's accessibility toolkit, on GPUI's AccessKit support.
//!
//! GPUI builds an AccessKit node for every element that has both an id and a role
//! (`div().id(..).role(..).aria_label(..)`), and only while a UIA client (Narrator, NVDA,
//! Inspect) has asked the window for its tree; otherwise a frame pays a few bool checks.
//! What GPUI leaves out, this module adds:
//!
//! - [`A11yFlagsExt`]: the node flags GPUI has no setter for (a polite live region, a modal
//!   dialog, a read-only value), written in the element's `write_a11y_info` without adding a layout node, a
//!   focus stop or a node of its own (gpui-base's `a11y_disabled.rs` pattern).
//! - [`cached_view`]: GPUI drops a cached view's nodes on every frame that reuses it (its
//!   prepaint replay doesn't replay them), so while a11y is active every cached view is
//!   drawn uncached. Inactive, it is exactly `.cached(style)`.
//! - [`inaccessible`]: the kill switch, `KEITORA_A11Y=off`.
//! - [`tab_stop`]: a keyboard stop with the rail's focus ring that a mouse press never
//!   focuses; [`Stops`] keeps a surface's stops by element id.

pub mod labels;

use std::collections::HashMap;

use gpui_kit::prelude::*;
use gpui_kit::{
    accesskit, div, point, px, AnyElement, AnyView, App, Bounds, BoxShadow, Element, ElementId,
    FocusHandle, Global, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId,
    MouseButton, Pixels, SharedString, StyleRefinement, Window,
};

/// Whether `KEITORA_A11Y` asks for the app without AccessKit (`off`, `0`, `false`).
pub fn inaccessible(value: Option<&str>) -> bool {
    matches!(
        value.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("off" | "0" | "false")
    )
}

// ── Node flags ───────────────────────────────────────────────────────────────

/// An element whose AccessKit node also carries the flags GPUI has no setter for.
pub struct A11yFlags<E> {
    inner: E,
    live: bool,
    modal: bool,
    disabled: bool,
    read_only: bool,
}

/// Node flags on an element with an id and a role. Put them before `.test_support()`: the
/// observation then sees `disabled`, and every flag reaches the node GPUI builds for the
/// element (a test reads `live` and `modal` through [`Element::write_a11y_info`]). The
/// wrapper forwards the element's interactivity, style and children, so the builder chain
/// goes on after it.
pub trait A11yFlagsExt: Element + Sized {
    /// A polite live region (`aria-live="polite"`): a screen reader speaks its name when it
    /// appears with one or when the name changes.
    fn a11y_live(self) -> A11yFlags<Self> {
        A11yFlags::new(self).with(|f| f.live = true)
    }

    /// A modal dialog (`aria-modal="true"`).
    fn a11y_modal(self) -> A11yFlags<Self> {
        A11yFlags::new(self).with(|f| f.modal = true)
    }

    /// A control that takes no input while `disabled` (`aria-disabled`).
    fn a11y_disabled(self, disabled: bool) -> A11yFlags<Self> {
        A11yFlags::new(self).with(|f| f.disabled = disabled)
    }

    /// A value the user can read but not change (`readonly`): a field shown for reference.
    fn a11y_read_only(self) -> A11yFlags<Self> {
        A11yFlags::new(self).with(|f| f.read_only = true)
    }
}

impl<E: Element> A11yFlagsExt for E {}

impl<E> A11yFlags<E> {
    fn new(inner: E) -> Self {
        A11yFlags {
            inner,
            live: false,
            modal: false,
            disabled: false,
            read_only: false,
        }
    }

    fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

impl<E: InteractiveElement> InteractiveElement for A11yFlags<E> {
    fn interactivity(&mut self) -> &mut gpui_kit::Interactivity {
        self.inner.interactivity()
    }
}

impl<E: StatefulInteractiveElement> StatefulInteractiveElement for A11yFlags<E> {}

impl<E: Styled> Styled for A11yFlags<E> {
    fn style(&mut self) -> &mut StyleRefinement {
        self.inner.style()
    }
}

impl<E: ParentElement> ParentElement for A11yFlags<E> {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.inner.extend(elements);
    }
}

impl<E: Element> Element for A11yFlags<E> {
    type RequestLayoutState = E::RequestLayoutState;
    type PrepaintState = E::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        self.inner.id()
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        self.inner.source_location()
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.inner.request_layout(id, inspector, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.inner
            .prepaint(id, inspector, bounds, layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner
            .paint(id, inspector, bounds, layout, prepaint, window, cx)
    }

    fn a11y_role(&self) -> Option<gpui_kit::Role> {
        self.inner.a11y_role()
    }

    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        self.inner.write_a11y_info(node);
        if self.live {
            node.set_live(accesskit::Live::Polite);
        }
        if self.modal {
            node.set_modal();
        }
        if self.disabled {
            node.set_disabled();
        }
        if self.read_only {
            node.set_read_only();
        }
    }

    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut Self::PrepaintState,
        builder: &mut gpui_kit::A11ySubtreeBuilder,
    ) {
        self.inner.a11y_synthetic_children(prepaint, builder);
    }
}

/// A two-state control's checked state (`aria-pressed`, `aria-checked`) from a bool.
pub fn toggled(on: bool) -> gpui_kit::Toggled {
    if on {
        gpui_kit::Toggled::True
    } else {
        gpui_kit::Toggled::False
    }
}

// ── Cached views ─────────────────────────────────────────────────────────────

/// Draws every cached view uncached, as if a UIA client were attached: tests set it to
/// render the a11y-active path (a11y is never active under the test platform).
#[derive(Default)]
pub struct ForceA11y;

impl Global for ForceA11y {}

/// Whether cached views are drawn uncached this frame: a test forces it ([`ForceA11y`]), or
/// a UIA client reads the tree while the core patch's replay is off
/// (`KEITORA_GPUI_A11Y=stock`), so a reused view would drop its nodes. With the replay on, a
/// reused view keeps its nodes and stays cached under a screen reader.
pub fn uncached(window: &Window, cx: &App) -> bool {
    cx.has_global::<ForceA11y>() || (window.is_a11y_active() && !gpui_kit::keitora_a11y_replay())
}

/// `view` drawn cached at `style`, except when `uncached` (from [`uncached`]): then it's
/// drawn uncached in a box with the same style, so its nodes are in every frame's tree.
pub fn cached_view(view: impl Into<AnyView>, style: StyleRefinement, uncached: bool) -> AnyElement {
    let view: AnyView = view.into();
    if uncached {
        let mut host = div();
        *host.style() = style;
        host.child(view).into_any_element()
    } else {
        view.cached(style).into_any_element()
    }
}

// ── Keyboard stops ───────────────────────────────────────────────────────────

/// `e` as a keyboard stop on `focus` (a handle made with `.tab_stop(true)`): Tab reaches it,
/// Enter and Space click it (GPUI's keyboard click), and while the keyboard is on it it shows
/// the rail's focus ring ([`focus_ring`]). Call it
/// after `.test_support()`, so a test sees the focus. A mouse press doesn't move the keyboard
/// to it, so clicking a rail button leaves the keyboard where it was (in the pane, typically).
pub fn tab_stop<E: InteractiveElement + Styled>(e: E, focus: &FocusHandle, ring: Hsla) -> E {
    e.track_focus(focus)
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .focus_visible(move |s| s.shadow(vec![focus_ring(ring)]))
}

/// A surface's keyboard stops (the settings drawer's sections, a dialog's buttons): one
/// handle per control, by its element id, made the first time the control is drawn and kept
/// while the surface is open (a control that comes back, as Remove after Cancel, gets its old
/// handle).
#[derive(Default)]
pub(crate) struct Stops(HashMap<SharedString, FocusHandle>);

impl Stops {
    /// The stop for the control `id`.
    pub fn of(&mut self, id: impl Into<SharedString>, cx: &App) -> FocusHandle {
        self.0
            .entry(id.into())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    /// The stop for the control `id`, if it has been drawn.
    #[cfg(test)]
    pub fn get(&self, id: &str) -> Option<FocusHandle> {
        self.0.get(id).cloned()
    }

    /// The stop that has the keyboard, if one has.
    pub fn focused(&self, window: &Window) -> Option<FocusHandle> {
        self.0.values().find(|h| h.is_focused(window)).cloned()
    }
}

/// [`tab_stop`] for a region holding controls of its own (the board's cards): a press
/// anywhere in it gives the region the keyboard, unless a control inside took it, so the
/// region's keys work after a click (or a drag's press) on what it contains.
pub fn tab_stop_region<E: InteractiveElement + Styled>(e: E, focus: &FocusHandle, ring: Hsla) -> E {
    let region = focus.clone();
    e.track_focus(focus)
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.prevent_default();
            if !region.contains_focused(window, cx) {
                window.focus(&region, cx);
            }
        })
        .focus_visible(move |s| s.shadow(vec![focus_ring(ring)]))
}

/// The focus ring (React's `:focus-visible` outline, 1.5 px inset in `accent-text`): an inset
/// shadow, so it changes no layout and follows the element's corners.
pub fn focus_ring(color: Hsla) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.5),
        inset: true,
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Role, StatefulInteractiveElement as _, TestSupportExt as _};

    use super::*;

    /// The node an element writes (gpui-base's own `node_of`).
    fn node_of(element: impl IntoElement) -> accesskit::Node {
        let element = element.into_element();
        let mut node = accesskit::Node::new(element.a11y_role().unwrap_or(Role::Unknown));
        element.write_a11y_info(&mut node);
        node
    }

    #[test]
    fn live_marks_the_node_polite_and_keeps_its_role_and_name() {
        let node = node_of(
            div()
                .id("announcer")
                .role(Role::Status)
                .aria_label("Picked up proj, position 1 of 3.")
                .a11y_live(),
        );
        assert_eq!(node.role(), Role::Status);
        assert_eq!(node.label(), Some("Picked up proj, position 1 of 3."));
        assert_eq!(node.live(), Some(accesskit::Live::Polite));
        assert!(!node.is_modal());
    }

    #[test]
    fn modal_marks_the_node_modal_and_not_live() {
        let node = node_of(
            div()
                .id("help")
                .role(Role::Dialog)
                .aria_label("Keyboard shortcuts")
                .a11y_modal(),
        );
        assert_eq!(node.role(), Role::Dialog);
        assert!(node.is_modal());
        assert_eq!(node.live(), None);
    }

    #[test]
    fn disabled_marks_the_node_disabled_only_while_disabled() {
        let off = node_of(div().id("b").role(Role::Button).a11y_disabled(true));
        assert!(off.is_disabled());
        let on = node_of(div().id("b").role(Role::Button).a11y_disabled(false));
        assert!(!on.is_disabled());
    }

    #[test]
    fn flags_combine_and_the_chain_goes_on() {
        let node = node_of(
            div()
                .id("help")
                .role(Role::Dialog)
                .a11y_modal()
                .a11y_live()
                .aria_label("Keyboard shortcuts"),
        );
        assert!(node.is_modal());
        assert_eq!(node.live(), Some(accesskit::Live::Polite));
        assert_eq!(node.label(), Some("Keyboard shortcuts"));
    }

    #[test]
    fn chained_flags_combine() {
        let flagged = div()
            .id("d")
            .role(Role::Dialog)
            .a11y_live()
            .a11y_modal()
            .a11y_disabled(true)
            .a11y_live();
        let node = node_of(flagged);
        assert!(node.is_modal() && node.is_disabled());
        assert_eq!(node.live(), Some(accesskit::Live::Polite));
    }

    struct Probe;

    impl gpui_kit::Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            div().size_full().child(
                div()
                    .id("probe")
                    .role(Role::Button)
                    .aria_label("Go")
                    .a11y_disabled(true)
                    .test_support()
                    .size(gpui_kit::px(10.)),
            )
        }
    }

    /// Flags placed before `.test_support()` reach the observation the tests read.
    #[gpui::test]
    fn flags_before_test_support_reach_the_observation(cx: &mut gpui::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        cx.update(gpui_kit::init);
        let (handle, _) = cx.update(|cx| {
            gpui_kit::open_window(gpui::WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| Probe)
            })
            .unwrap()
        });
        let probe = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.find("probe")
            })
            .unwrap();
        assert_eq!(probe.role(), Some(Role::Button));
        assert_eq!(probe.label(), Some("Go"));
        assert_eq!(probe.disabled(), Some(true));
    }

    #[test]
    fn read_only_marks_the_node_read_only_and_keeps_its_value() {
        let node = node_of(
            div()
                .id("name")
                .role(Role::TextInput)
                .aria_label("Name (read-only)")
                .aria_value("proj")
                .a11y_read_only(),
        );
        assert!(node.is_read_only());
        assert_eq!(node.value(), Some("proj"));
        assert!(!node.is_disabled());
    }

    #[test]
    fn a_plain_element_writes_no_flags() {
        let node = node_of(div().id("plain").role(Role::Button).aria_label("Go"));
        assert!(!node.is_modal() && !node.is_read_only());
        assert_eq!(node.live(), None);
    }

    #[test]
    fn the_wrapper_keeps_the_element_id() {
        let flagged = div().id("announcer").role(Role::Status).a11y_live();
        assert_eq!(
            Element::id(&flagged),
            Some(ElementId::Name("announcer".into()))
        );
    }

    /// The vendored gpui-base and gpui-component carry the accessibility patches (their own
    /// tests don't run in the workspace).
    #[test]
    fn the_patched_crates_report_their_patches() {
        let base = gpui_kit::base::KEITORA_PATCHES;
        assert!(base.contains(&"gpui-base/0001-dialog-a11y"));
        assert!(base.contains(&"gpui-base/0002-input-description"));
        assert!(gpui_kit::KEITORA_PATCHES.contains(&"gpui-pre/0002-a11y-cached-view-replay"));
        assert!(
            gpui_kit::keitora_a11y_replay(),
            "a cached view replays its nodes unless KEITORA_GPUI_A11Y=stock"
        );
        let component = gpui_kit::component::KEITORA_PATCHES;
        assert!(component.contains(&"gpui-component/0001-dialog-a11y"));
        assert!(component.contains(&"gpui-component/0002-menu-item-names"));
        assert!(component.contains(&"gpui-component/0003-input-description"));
        assert!(
            gpui_kit::base::keitora_a11y_patches(),
            "on unless KEITORA_GPUI_A11Y=stock"
        );
    }

    #[test]
    fn the_kill_switch_reads_off_0_and_false() {
        for v in ["off", "OFF", " 0 ", "false"] {
            assert!(inaccessible(Some(v)), "{v:?}");
        }
        for v in [None, Some(""), Some("on"), Some("1")] {
            assert!(!inaccessible(v), "{v:?}");
        }
    }
}
