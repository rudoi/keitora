//! The app's toasts (`Toast.tsx` and `AttentionBanners.tsx`): one layer per app, drawn by
//! the window's root view above everything else, fed from anywhere through [`show`].
//!
//! The queue and its timing are `crate::toast::queue::ToastStack`; this module owns the
//! clock, the callbacks and the cards. A toast shows bottom-right (info, success, error) or
//! top-right (attention), one per corner; a newer one replaces it. Each corner's timer is one
//! GPUI task armed for its deadline, so nothing runs while no toast shows. The pointer over a
//! card pauses its corner and an inactive window pauses both (Radix's pause on hover and on
//! window blur). Nothing animates, as React's toasts are `animate-none`, so reduced motion
//! needs nothing extra.
//!
//! The layer is the "Notifications" region, last in F6's cycle and in Tab order. A card's
//! close, its action and an attention card's body are keyboard stops (Enter and Space press
//! them). Their handles belong to the corner and the element, not to the toast, so a newer
//! toast replacing the focused one keeps the keyboard on the same button. The keyboard on a
//! card pauses its corner like the pointer does, watched through a per-corner card handle
//! that a click never focuses (a press on a toast leaves the keyboard where it was). A
//! focused button that goes away leaves the keyboard to the shell's focus-lost fallback.
//!
//! gpui-component's `Notification` was not used: its fixed 5 s timeout ignores the longer
//! times React gives a toast with an action and an attention toast, it always slides in,
//! it polls on a 50 ms timer while shown, and it needs the window wrapped in its `Root`.

pub mod queue;

use std::rc::Rc;
use std::time::{Duration, Instant};

pub use crate::toast::queue::{Region, Toast, ToastId, ToastKind, REGIONS};
use crate::toast::queue::{Shown, ToastStack};
use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    deferred, div, point, px, relative, svg, AnyWindowHandle, App, BoxShadow, Context, Entity,
    FocusHandle, FontWeight, Global, Hsla, MouseButton, Render, Role, SharedString, Subscription,
    Task, TestSupportExt, Window,
};
use keitora_surfaces::BackendError;

use crate::a11y;
use crate::assets::icon;
use crate::ids;
use crate::theme::{hsla, RailTheme};

/// Paint order of the layer: above gpui-component's popups and our modals, as React's
/// toasts sit above dialogs and menus (`crate::layers`).
pub use crate::layers::TOAST as LAYER_PRIORITY;

/// A card's width and its distance from the window's corner.
pub const WIDTH: f32 = 320.;
pub const INSET: f32 = 16.;

/// The × button's hover group.
const CLOSE_GROUP: &str = "toast-close";

/// What a toast's buttons do, besides closing it.
pub type Callback = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone, Default)]
pub struct Handlers {
    /// The action button.
    pub on_action: Option<Callback>,
    /// A click on an attention toast's body (jump to the worktree).
    pub on_click: Option<Callback>,
}

impl Handlers {
    pub fn on_action(f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Handlers {
            on_action: Some(Rc::new(f)),
            on_click: None,
        }
    }

    pub fn on_click(f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Handlers {
            on_action: None,
            on_click: Some(Rc::new(f)),
        }
    }
}

struct ToastCenter(Entity<ToastLayer>);

impl Global for ToastCenter {}

/// The app's toast layer, made on first use.
pub fn layer(cx: &mut App) -> Entity<ToastLayer> {
    if let Some(c) = cx.try_global::<ToastCenter>() {
        return c.0.clone();
    }
    let layer = cx.new(ToastLayer::new);
    cx.set_global(ToastCenter(layer.clone()));
    layer
}

/// The layer for the window's root view to draw. Every host window is watched: the toasts
/// pause while none of them is active, and the keyboard on a toast in any of them pauses
/// its corner.
pub fn host(window: &mut Window, cx: &mut App) -> Entity<ToastLayer> {
    let layer = layer(cx);
    layer.update(cx, |l, cx| l.watch(window, cx));
    layer
}

/// Show a toast.
pub fn show(cx: &mut App, toast: Toast) -> ToastId {
    show_with(cx, toast, Handlers::default())
}

/// Show a toast whose action or body does something.
pub fn show_with(cx: &mut App, toast: Toast, handlers: Handlers) -> ToastId {
    layer(cx).update(cx, |l, cx| l.push(toast, handlers, cx))
}

/// Toast a failure, verbatim.
pub fn error(cx: &mut App, message: impl Into<String>) -> ToastId {
    show(cx, Toast::error(message))
}

/// Toast a backend failure: its message, after `prefix` when there is one (as the error's `Display` reads).
pub fn failure(cx: &mut App, prefix: Option<&str>, e: &BackendError) -> ToastId {
    error(
        cx,
        match prefix {
            Some(p) => format!("{p}: {}", e.message()),
            None => e.message().to_string(),
        },
    )
}

/// What a corner shows (tests, screenshots and the perf runs).
#[cfg(any(test, feature = "screenshot", feature = "perf"))]
pub fn shown(cx: &App, region: Region) -> Option<Toast> {
    cx.try_global::<ToastCenter>()
        .and_then(|c| c.0.read(cx).stack.shown(region).map(|s| s.toast.clone()))
}

/// A card's keyboard stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Element {
    /// The × ("Dismiss notification").
    Close = 0,
    /// The action button.
    Action = 1,
    /// An attention card's body (jump to the worktree).
    Body = 2,
}

impl Element {
    /// Its stop's place in a corner's handles.
    fn index(self) -> usize {
        self as usize
    }
}

/// A corner's focus handles: its card's (tracked, never a Tab stop) and its buttons'.
struct CornerFocus {
    card: FocusHandle,
    stops: [FocusHandle; 3],
}

impl CornerFocus {
    fn new(cx: &App) -> Self {
        CornerFocus {
            card: cx.focus_handle(),
            stops: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
        }
    }
}

pub struct ToastLayer {
    stack: ToastStack,
    /// Each corner's focus handles, kept for the layer's life.
    focus: [CornerFocus; 2],
    /// The windows drawing the layer.
    hosts: Vec<HostWindow>,
    /// Each region's toast's handlers, replaced by every push to it.
    handlers: [Handlers; 2],
    /// The layer's clock starts here (the executor's clock, so tests can advance it).
    base: Instant,
    timers: [Option<Task<()>>; 2],
}

/// A window drawing the layer: whether it is active, and its activation and card focus
/// subscriptions.
struct HostWindow {
    handle: AnyWindowHandle,
    active: bool,
    _subs: Vec<Subscription>,
}

impl ToastLayer {
    fn new(cx: &mut Context<Self>) -> Self {
        ToastLayer {
            stack: ToastStack::new(),
            focus: [CornerFocus::new(cx), CornerFocus::new(cx)],
            hosts: Vec::new(),
            handlers: Default::default(),
            base: cx.background_executor().now(),
            timers: [None, None],
        }
    }

    fn now(&self, cx: &App) -> u64 {
        let d = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.base);
        u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
    }

    /// Watch `window` (once): its activation, and the keyboard coming to and leaving the
    /// cards drawn in it.
    fn watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = window.window_handle();
        if self.hosts.iter().any(|h| h.handle == handle) {
            return;
        }
        let mut subs = vec![cx.observe_window_activation(window, move |l, window, cx| {
            l.set_host_active(handle, window.is_window_active(), cx)
        })];
        for region in REGIONS {
            let card = self.focus[region.index()].card.clone();
            subs.push(cx.on_focus_in(&card, window, move |l, _, cx| {
                l.set_focused(region, true, cx)
            }));
            subs.push(cx.on_focus_out(&card, window, move |l, _, _, cx| {
                l.set_focused(region, false, cx)
            }));
        }
        self.hosts.push(HostWindow {
            handle,
            active: false,
            _subs: subs,
        });
        self.set_host_active(handle, window.is_window_active(), cx);
    }

    /// Host window `handle` became active or inactive: the toasts run while any open host
    /// is active.
    fn set_host_active(&mut self, handle: AnyWindowHandle, active: bool, cx: &mut Context<Self>) {
        // Forget closed hosts (`handle` itself may be opening, not listed yet).
        let open = cx.windows();
        self.hosts
            .retain(|h| h.handle == handle || open.contains(&h.handle));
        if let Some(h) = self.hosts.iter_mut().find(|h| h.handle == handle) {
            h.active = active;
        }
        let now = self.now(cx);
        let any = self.hosts.iter().any(|h| h.active);
        self.stack.set_window_active(any, now);
        self.arm_all(cx);
    }

    fn set_focused(&mut self, region: Region, focused: bool, cx: &mut Context<Self>) {
        let now = self.now(cx);
        self.stack.set_focused(region, focused, now);
        self.arm(region, cx);
    }

    /// The keyboard stop of `region`'s `element`.
    pub fn stop(&self, region: Region, element: Element) -> &FocusHandle {
        &self.focus[region.index()].stops[element.index()]
    }

    /// Whether a toast's button has the keyboard.
    pub fn has_keyboard(&self, window: &Window) -> bool {
        self.focus
            .iter()
            .flat_map(|f| &f.stops)
            .any(|h| h.is_focused(window))
    }

    /// Where F6 lands in the toasts: the newest toast's action, else an attention toast's
    /// body, else its close; none while no toast shows.
    pub fn landing(&self) -> Option<FocusHandle> {
        let shown = self.stack.newest()?;
        let region = shown.toast.kind.region();
        let element = if shown.toast.action.is_some() {
            Element::Action
        } else if region == Region::Attention {
            Element::Body
        } else {
            Element::Close
        };
        Some(self.stop(region, element).clone())
    }

    /// Whether `handle` is a card's own handle: focus falling back to it (a focused button
    /// gone while its card stays) is focus the shell should place.
    pub fn is_card(&self, handle: &FocusHandle) -> bool {
        self.focus.iter().any(|f| &f.card == handle)
    }

    fn push(&mut self, toast: Toast, handlers: Handlers, cx: &mut Context<Self>) -> ToastId {
        let region = toast.kind.region();
        let id = self.stack.push(toast, self.now(cx)).id();
        self.handlers[region.index()] = handlers;
        self.arm(region, cx);
        cx.notify();
        id
    }

    /// Close toast `id` (its × button, or after its action ran).
    pub fn dismiss(&mut self, id: ToastId, cx: &mut Context<Self>) {
        if self.stack.dismiss(id) {
            self.arm_all(cx);
            cx.notify();
        }
    }

    fn hover(&mut self, region: Region, hovered: bool, cx: &mut Context<Self>) {
        let now = self.now(cx);
        self.stack.set_hovered(region, hovered, now);
        self.arm(region, cx);
    }

    fn arm_all(&mut self, cx: &mut Context<Self>) {
        for r in REGIONS {
            self.arm(r, cx);
        }
    }

    /// (Re)arm a corner's timer for its toast's deadline; none while it is paused or empty.
    fn arm(&mut self, region: Region, cx: &mut Context<Self>) {
        let deadline = self.stack.shown(region).and_then(Shown::deadline);
        self.timers[region.index()] = deadline.map(|d| {
            let wait = Duration::from_millis(d.saturating_sub(self.now(cx)));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |l, cx| l.expire(cx));
            })
        });
    }

    fn expire(&mut self, cx: &mut Context<Self>) {
        if !self.stack.expire(self.now(cx)).is_empty() {
            cx.notify();
        }
        self.arm_all(cx);
    }

    /// Run the toast's action or body click, then close it.
    fn activate(&mut self, id: ToastId, action: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(region) = self.stack.get(id).map(|s| s.toast.kind.region()) else {
            return;
        };
        let h = self.handlers[region.index()].clone();
        self.dismiss(id, cx);
        let f = if action { h.on_action } else { h.on_click };
        if let Some(f) = f {
            cx.defer_in(window, move |_, window, cx| f(window, cx));
        }
    }
}

/// A kind's border and text colours.
fn colors(kind: ToastKind, t: &RailTheme) -> (Hsla, Hsla) {
    match kind {
        ToastKind::Error => (hsla(t.urgent).opacity(0.3), hsla(t.urgent)),
        ToastKind::Success => (hsla(t.idle).opacity(0.35), hsla(t.idle)),
        ToastKind::Info => (hsla(t.accent).opacity(0.3), hsla(t.accent_text)),
        ToastKind::Attention => (hsla(t.accent).opacity(0.4), hsla(t.tx1)),
    }
}

/// One line of an attention card, cut with an ellipsis.
fn line(text: String, color: Hsla, weight: FontWeight) -> impl IntoElement {
    div()
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .font_weight(weight)
        .text_color(color)
        .child(SharedString::from(text.clone()))
        .test_text(text)
}

impl ToastLayer {
    fn card(&self, shown: &Shown, t: &RailTheme, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, toast) = (shown.id, &shown.toast);
        let region = toast.kind.region();
        let attention = region == Region::Attention;
        let (border, text) = colors(toast.kind, t);
        let (card_id, close_id) = if attention {
            (ids::TOAST_ATTENTION, ids::TOAST_ATTENTION_CLOSE)
        } else {
            (ids::TOAST_NOTICE, ids::TOAST_NOTICE_CLOSE)
        };
        let focus = &self.focus[region.index()];
        let stop = |e: Element| focus.stops[e.index()].clone();
        let ring = hsla(t.accent_text);
        let close = div()
            .id(close_id)
            .role(Role::Button)
            .aria_label("Dismiss notification")
            .flex_none()
            .mt(px(2.))
            .cursor_pointer()
            .group(CLOSE_GROUP)
            .on_click(cx.listener(move |l, _, _, cx| l.dismiss(id, cx)))
            // An svg paints only its own text colour, so the hover lives on it.
            .child(
                svg()
                    .path(icon("x"))
                    .size(px(13.))
                    .text_color(hsla(t.tx3))
                    .group_hover(CLOSE_GROUP, |s| s.text_color(hsla(t.tx1))),
            )
            .test_support();
        let close = a11y::tab_stop(close, &stop(Element::Close), ring);
        let body: gpui_kit::AnyElement = if attention {
            let title = toast.title.clone().unwrap_or_default();
            let name = if title.is_empty() {
                toast.body.clone()
            } else {
                format!("{title}: {}", toast.body)
            };
            let body = div()
                .id(ids::TOAST_ATTENTION_BODY)
                .role(Role::Button)
                .aria_label(name)
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .on_click(cx.listener(move |l, _, window, cx| l.activate(id, false, window, cx)))
                .child(line(title, hsla(t.tx1), FontWeight::SEMIBOLD))
                .child(line(toast.body.clone(), hsla(t.tx2), FontWeight::NORMAL))
                .test_support();
            a11y::tab_stop(body, &stop(Element::Body), ring).into_any_element()
        } else {
            div()
                .flex_1()
                .min_w_0()
                .text_color(text)
                .child(SharedString::from(toast.body.clone()))
                .test_text(toast.body.clone())
                .into_any_element()
        };
        let action = toast.action.clone().map(|label| {
            let action = div()
                .id(ids::TOAST_NOTICE_ACTION)
                .role(Role::Button)
                .aria_label(label.clone())
                .flex_none()
                .px(px(10.))
                .py(px(3.))
                .rounded(px(6.))
                .border_1()
                .border_color(hsla(t.line))
                .bg(hsla(t.bg3))
                .text_color(hsla(t.tx1))
                .cursor_pointer()
                .hover(|s| s.bg(hsla(t.line)))
                .on_click(cx.listener(move |l, _, window, cx| l.activate(id, true, window, cx)))
                .child(SharedString::from(label.clone()))
                .test_text(label)
                .test_support();
            a11y::tab_stop(action, &stop(Element::Action), ring)
        });
        let shadow = BoxShadow {
            color: gpui_kit::hsla(0., 0., 0., if t.dark { 0.4 } else { 0.18 }),
            offset: point(px(0.), px(4.)),
            blur_radius: px(20.),
            spread_radius: px(0.),
            inset: false,
        };
        div()
            .id(card_id)
            .absolute()
            .right(px(INSET))
            .map(|d| {
                if attention {
                    d.top(px(INSET))
                } else {
                    d.bottom(px(INSET))
                }
            })
            .w(px(WIDTH))
            .max_w(relative(0.9))
            .flex()
            .items_start()
            .gap(px(if attention { 8. } else { 12. }))
            .px(px(14.))
            .py(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(hsla(t.bg2))
            .shadow(vec![shadow])
            .text_size(px(12.))
            .line_height(relative(1.375))
            .occlude()
            .on_hover(cx.listener(move |l, hovered: &bool, _, cx| l.hover(region, *hovered, cx)))
            .child(body)
            .children(action)
            .child(close)
            .test_support()
            // Tracked so the keyboard on a button pauses the corner (its focus-in and -out);
            // a press on the card never focuses it.
            .track_focus(&focus.card)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
    }
}

impl Render for ToastLayer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.stack.is_empty() {
            return div().into_any_element();
        }
        let t = *RailTheme::of(cx);
        let cards: Vec<_> = REGIONS
            .iter()
            .filter_map(|r| self.stack.shown(*r).cloned())
            .map(|s| self.card(&s, &t, cx).into_any_element())
            .collect();
        deferred(
            div()
                .id(ids::TOASTS)
                .role(Role::Region)
                .aria_label("Notifications")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .children(cards)
                .test_support(),
        )
        .with_priority(LAYER_PRIORITY)
        .into_any_element()
    }
}

#[cfg(test)]
#[path = "toast_tests.rs"]
mod tests;
