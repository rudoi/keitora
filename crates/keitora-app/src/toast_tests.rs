//! Headless tests for the toast layer under a bare root view: each kind's card, closing,
//! the three auto-hide times on the test clock, the hover and inactive-window pauses,
//! an action, an attention click, key de-duplication, and the keyboard stops (named, pressed
//! from the keyboard, pausing their corner, kept by a replacing toast, never taken by a click).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use crate::toast::queue::{ACTION_MS, ATTENTION_MS, NOTICE_MS};
use gpui::{
    size, AnyWindowHandle, Bounds, Point, TestAppContext, VisualTestContext, WindowBounds,
    WindowOptions,
};
use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    div, px, App, AppContext, Context, Entity, FocusHandle, Render, Role, TestSupportExt, Window,
};

use super::{
    host, layer, show, show_with, shown, Element, Handlers, Region, Toast, ToastKind, ToastLayer,
};
use crate::ids;

const ELSEWHERE: &str = "elsewhere";

struct Host {
    layer: Entity<ToastLayer>,
    /// Somewhere else for the keyboard to be.
    elsewhere: FocusHandle,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(
                div()
                    .id(ELSEWHERE)
                    .size(px(40.))
                    .test_support()
                    .track_focus(&self.elsewhere),
            )
            .child(self.layer.clone())
    }
}

struct Rig {
    handle: AnyWindowHandle,
    elsewhere: FocusHandle,
}

fn open(cx: &mut TestAppContext) -> Rig {
    cx.update(gpui_kit::init);
    open_window(cx)
}

/// Another window hosting the layer, made active.
fn open_window(cx: &mut TestAppContext) -> Rig {
    let elsewhere = cx.update(|cx| cx.focus_handle());
    let focus = elsewhere.clone();
    let handle = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(900.), px(600.)),
                })),
                ..Default::default()
            },
            cx,
            |window, cx| {
                let layer = host(window, cx);
                cx.new(|_| Host {
                    layer,
                    elsewhere: focus,
                })
            },
        )
        .unwrap()
        .0
    });
    // Test windows start inactive, which pauses every toast.
    cx.update_window(handle, |_, window, _| window.activate_window())
        .unwrap();
    cx.run_until_parked();
    Rig { handle, elsewhere }
}

impl Rig {
    fn win<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let r = cx
            .update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                f(window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        r
    }

    fn exists(&self, cx: &mut TestAppContext, id: &'static str) -> bool {
        self.win(cx, |w, _| w.try_find(id).is_some())
    }

    fn texts(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.win(cx, |w, _| {
            gpui_kit::base::test_support::texts(w)
                .iter()
                .map(|t| t.text().to_string())
                .collect()
        })
    }

    fn click(&self, cx: &mut TestAppContext, id: &'static str) {
        self.win(cx, |w, cx| w.click(id, cx));
    }

    fn hover(&self, cx: &mut TestAppContext, id: &'static str) {
        self.win(cx, |w, cx| w.hover(id, cx));
    }

    fn stop(&self, cx: &mut TestAppContext, region: Region, e: Element) -> FocusHandle {
        cx.update(|cx| layer(cx).read(cx).stop(region, e).clone())
    }

    /// Give `h` the keyboard and draw, so the focus listeners run.
    fn focus(&self, cx: &mut TestAppContext, h: &FocusHandle) {
        self.win(cx, |w, cx| w.focus(h, cx));
        self.win(cx, |_, _| ());
    }

    fn has_keyboard(&self, cx: &mut TestAppContext, h: &FocusHandle) -> bool {
        self.win(cx, |w, _| h.is_focused(w))
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.win(cx, |w, cx| w.press(key, cx));
        self.win(cx, |_, _| ());
    }

    fn landing(&self, cx: &mut TestAppContext) -> Option<FocusHandle> {
        cx.update(|cx| layer(cx).read(cx).landing())
    }
}

fn advance(cx: &mut TestAppContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
}

fn push(cx: &mut TestAppContext, toast: Toast) {
    cx.update(|cx| show(cx, toast));
    cx.run_until_parked();
}

#[gpui::test]
fn each_kind_shows_its_text_in_its_corner(cx: &mut TestAppContext) {
    let r = open(cx);
    assert!(!r.exists(cx, ids::TOASTS), "nothing until a toast");
    push(cx, Toast::error("Could not restart daemon: down"));
    assert!(r.exists(cx, ids::TOAST_NOTICE));
    assert!(r
        .texts(cx)
        .contains(&"Could not restart daemon: down".to_string()));
    push(cx, Toast::attention("Keitora — alpha", "Fix the build"));
    let texts = r.texts(cx);
    assert!(texts.contains(&"Keitora — alpha".to_string()));
    assert!(texts.contains(&"Fix the build".to_string()));
    // Bottom-right and top-right.
    let (notice, attention) = r.win(cx, |w, _| {
        (
            w.find(ids::TOAST_NOTICE).bounds(),
            w.find(ids::TOAST_ATTENTION).bounds(),
        )
    });
    assert_eq!(notice.size.width, px(super::WIDTH));
    assert_eq!(notice.right(), px(900. - super::INSET));
    assert_eq!(notice.bottom(), px(600. - super::INSET));
    assert_eq!(attention.top(), px(super::INSET));
    assert_eq!(attention.right(), px(900. - super::INSET));
    // A success and an info replace the error: one toast per corner.
    push(cx, Toast::success("Removed proj from the registry."));
    push(cx, Toast::info("Queued #2 — @main busy"));
    let texts = r.texts(cx);
    assert!(texts.contains(&"Queued #2 — @main busy".to_string()));
    assert!(!texts.iter().any(|t| t.starts_with("Removed")));
    assert_eq!(r.win(cx, |w, _| w.find_all(ids::TOAST_NOTICE).len()), 1);
}

#[gpui::test]
fn the_close_button_hides_it(cx: &mut TestAppContext) {
    let r = open(cx);
    push(cx, Toast::error("boom"));
    r.click(cx, ids::TOAST_NOTICE_CLOSE);
    assert!(!r.exists(cx, ids::TOAST_NOTICE));
    assert!(cx.read(|cx| shown(cx, Region::Notices)).is_none());
}

#[gpui::test]
fn toasts_hide_after_react_s_times(cx: &mut TestAppContext) {
    let r = open(cx);
    push(cx, Toast::error("plain"));
    advance(cx, NOTICE_MS - 1);
    assert!(r.exists(cx, ids::TOAST_NOTICE));
    advance(cx, 1);
    assert!(!r.exists(cx, ids::TOAST_NOTICE));

    push(cx, Toast::error("with an action").action("Retry"));
    advance(cx, NOTICE_MS);
    assert!(
        r.exists(cx, ids::TOAST_NOTICE),
        "an action keeps it up longer"
    );
    advance(cx, ACTION_MS - NOTICE_MS);
    assert!(!r.exists(cx, ids::TOAST_NOTICE));

    push(cx, Toast::attention("Keitora — alpha", "needs attention"));
    advance(cx, ATTENTION_MS - 1);
    assert!(r.exists(cx, ids::TOAST_ATTENTION));
    advance(cx, 1);
    assert!(!r.exists(cx, ids::TOAST_ATTENTION));
}

#[gpui::test]
fn the_pointer_over_a_card_pauses_its_timer(cx: &mut TestAppContext) {
    let r = open(cx);
    push(cx, Toast::error("hovered"));
    push(cx, Toast::attention("Keitora — alpha", "not hovered"));
    advance(cx, 1_000);
    r.hover(cx, ids::TOAST_NOTICE);
    advance(cx, 60_000);
    assert!(r.exists(cx, ids::TOAST_NOTICE), "paused while hovered");
    assert!(
        !r.exists(cx, ids::TOAST_ATTENTION),
        "the other corner kept going"
    );
    r.hover(cx, ELSEWHERE);
    advance(cx, NOTICE_MS - 1_001);
    assert!(r.exists(cx, ids::TOAST_NOTICE), "the time left is kept");
    advance(cx, 1);
    assert!(!r.exists(cx, ids::TOAST_NOTICE));
}

#[gpui::test]
fn an_inactive_window_pauses_every_toast(cx: &mut TestAppContext) {
    let r = open(cx);
    push(cx, Toast::error("e"));
    push(cx, Toast::attention("t", "b"));
    let mut vcx = VisualTestContext::from_window(r.handle, cx);
    vcx.deactivate_window();
    advance(cx, 60_000);
    assert!(r.exists(cx, ids::TOAST_NOTICE) && r.exists(cx, ids::TOAST_ATTENTION));
    cx.update_window(r.handle, |_, window, _| window.activate_window())
        .unwrap();
    cx.run_until_parked();
    advance(cx, ATTENTION_MS);
    assert!(!r.exists(cx, ids::TOAST_NOTICE) && !r.exists(cx, ids::TOAST_ATTENTION));
}

#[gpui::test]
fn an_action_runs_and_closes_the_toast(cx: &mut TestAppContext) {
    let r = open(cx);
    let ran = Rc::new(Cell::new(0));
    let seen = ran.clone();
    cx.update(|cx| {
        show_with(
            cx,
            Toast::error("Resume failed").action("Retry"),
            Handlers::on_action(move |_, _| seen.set(seen.get() + 1)),
        )
    });
    assert!(r.texts(cx).contains(&"Retry".to_string()));
    r.click(cx, ids::TOAST_NOTICE_ACTION);
    assert_eq!(ran.get(), 1);
    assert!(!r.exists(cx, ids::TOAST_NOTICE));
}

#[gpui::test]
fn an_attention_click_runs_its_jump_and_closes(cx: &mut TestAppContext) {
    let r = open(cx);
    let ran = Rc::new(Cell::new(false));
    let seen = ran.clone();
    cx.update(|cx| {
        show_with(
            cx,
            Toast::attention("Keitora — alpha", "needs attention"),
            Handlers::on_click(move |_, _| seen.set(true)),
        )
    });
    r.click(cx, ids::TOAST_ATTENTION_BODY);
    assert!(ran.get());
    assert!(!r.exists(cx, ids::TOAST_ATTENTION));
    // The close button closes without jumping.
    ran.set(false);
    let seen = ran.clone();
    cx.update(|cx| {
        show_with(
            cx,
            Toast::attention("Keitora — alpha", "needs attention"),
            Handlers::on_click(move |_, _| seen.set(true)),
        )
    });
    r.click(cx, ids::TOAST_ATTENTION_CLOSE);
    assert!(!ran.get());
    assert!(!r.exists(cx, ids::TOAST_ATTENTION));
}

#[gpui::test]
fn the_same_key_updates_one_card_and_restarts_its_timer(cx: &mut TestAppContext) {
    let r = open(cx);
    let a = cx.update(|cx| show(cx, Toast::info("Queued #2 — @main busy").key("q")));
    advance(cx, 4_000);
    let b = cx.update(|cx| show(cx, Toast::info("Queued #3 — @main busy").key("q")));
    assert_eq!(a, b, "one toast");
    let texts = r.texts(cx);
    assert!(texts.contains(&"Queued #3 — @main busy".to_string()));
    assert!(!texts.contains(&"Queued #2 — @main busy".to_string()));
    advance(cx, NOTICE_MS - 1);
    assert!(r.exists(cx, ids::TOAST_NOTICE));
    advance(cx, 1);
    assert!(!r.exists(cx, ids::TOAST_NOTICE));
    let kind = cx.read(|cx| shown(cx, Region::Notices).map(|t| t.kind));
    assert_eq!(kind, None::<ToastKind>);
}

// ── Keyboard stops ───────────────────────────────────────────────────────────

/// The close, the action and an attention body are named buttons; the layer is the
/// "Notifications" region.
#[gpui::test]
fn toast_buttons_are_named(cx: &mut TestAppContext) {
    let r = open(cx);
    push(cx, Toast::error("Resume failed").action("Retry"));
    push(cx, Toast::attention("Keitora — alpha", "needs attention"));
    let named = |cx: &mut TestAppContext, id: &'static str| {
        r.win(cx, |w, _| {
            let n = w.find(id);
            (n.role(), n.label().map(str::to_string))
        })
    };
    let button = |name: &str| (Some(Role::Button), Some(name.to_string()));
    assert_eq!(
        named(cx, ids::TOAST_NOTICE_CLOSE),
        button("Dismiss notification")
    );
    assert_eq!(named(cx, ids::TOAST_NOTICE_ACTION), button("Retry"));
    assert_eq!(
        named(cx, ids::TOAST_ATTENTION_BODY),
        button("Keitora — alpha: needs attention")
    );
    assert_eq!(
        named(cx, ids::TOAST_ATTENTION_CLOSE),
        button("Dismiss notification")
    );
    assert_eq!(
        named(cx, ids::TOASTS),
        (Some(Role::Region), Some("Notifications".to_string()))
    );
}

/// Tab goes from the action to the close; the layer knows it has the keyboard; Enter on the
/// action runs it and closes the toast.
#[gpui::test]
fn tab_and_enter_work_on_toast_buttons(cx: &mut TestAppContext) {
    let r = open(cx);
    let ran = Rc::new(Cell::new(0));
    let seen = ran.clone();
    cx.update(|cx| {
        show_with(
            cx,
            Toast::error("Resume failed").action("Retry"),
            Handlers::on_action(move |_, _| seen.set(seen.get() + 1)),
        )
    });
    let action = r.stop(cx, Region::Notices, Element::Action);
    let close = r.stop(cx, Region::Notices, Element::Close);
    r.focus(cx, &action);
    assert!(r.win(cx, |w, cx| layer(cx).read(cx).has_keyboard(w)));
    r.press(cx, "tab");
    assert!(r.has_keyboard(cx, &close), "Tab: the close");
    r.press(cx, "shift-tab");
    assert!(r.has_keyboard(cx, &action), "Shift+Tab: the action");
    r.press(cx, "enter");
    assert_eq!(ran.get(), 1, "Enter ran the action");
    assert!(!r.exists(cx, ids::TOAST_NOTICE));
}

/// F6 lands on the newest toast's action, else an attention toast's body, else its close.
#[gpui::test]
fn the_landing_is_the_newest_toasts_main_button(cx: &mut TestAppContext) {
    let r = open(cx);
    assert_eq!(r.landing(cx), None, "no toast, nowhere to land");
    push(cx, Toast::error("plain"));
    let close = r.stop(cx, Region::Notices, Element::Close);
    assert_eq!(r.landing(cx), Some(close), "no action: the close");
    push(cx, Toast::attention("Keitora — alpha", "needs attention"));
    let body = r.stop(cx, Region::Attention, Element::Body);
    assert_eq!(
        r.landing(cx),
        Some(body),
        "the newer attention toast's body"
    );
    push(cx, Toast::error("Resume failed").action("Retry"));
    let action = r.stop(cx, Region::Notices, Element::Action);
    assert_eq!(r.landing(cx), Some(action), "the newer notice's action");
}

/// A toast updated in place by its key is the newest: F6 lands on it, though its id is older.
#[gpui::test]
fn the_landing_follows_a_toast_updated_by_key(cx: &mut TestAppContext) {
    let r = open(cx);
    push(
        cx,
        Toast::attention("Keitora — alpha", "needs attention").key("alpha"),
    );
    push(cx, Toast::error("plain"));
    let close = r.stop(cx, Region::Notices, Element::Close);
    assert_eq!(r.landing(cx), Some(close), "the newer notice");
    push(
        cx,
        Toast::attention("Keitora — alpha", "still waiting").key("alpha"),
    );
    let body = r.stop(cx, Region::Attention, Element::Body);
    assert_eq!(r.landing(cx), Some(body), "the re-pushed attention toast");
}

/// A toast whose button has the keyboard doesn't expire; once the keyboard leaves, it runs
/// out the time it had left.
#[gpui::test]
fn a_focused_toast_waits_until_the_keyboard_leaves(cx: &mut TestAppContext) {
    let r = open(cx);
    push(cx, Toast::error("focused"));
    let close = r.stop(cx, Region::Notices, Element::Close);
    r.focus(cx, &close);
    advance(cx, 60_000);
    assert!(r.exists(cx, ids::TOAST_NOTICE), "paused while focused");
    let elsewhere = r.elsewhere.clone();
    r.focus(cx, &elsewhere);
    advance(cx, NOTICE_MS - 1);
    assert!(r.exists(cx, ids::TOAST_NOTICE), "the time left is kept");
    advance(cx, 1);
    assert!(!r.exists(cx, ids::TOAST_NOTICE));
}

/// A press on a toast (its card, its action) leaves the keyboard where it was.
#[gpui::test]
fn a_click_on_a_toast_does_not_move_the_keyboard(cx: &mut TestAppContext) {
    let r = open(cx);
    let elsewhere = r.elsewhere.clone();
    r.focus(cx, &elsewhere);
    push(cx, Toast::error("Resume failed").action("Retry"));
    r.click(cx, ids::TOAST_NOTICE);
    assert!(r.has_keyboard(cx, &elsewhere), "a click on the card");
    r.hover(cx, ELSEWHERE);
    advance(cx, ACTION_MS);
    assert!(
        !r.exists(cx, ids::TOAST_NOTICE),
        "the card never took the keyboard, so it didn't pause"
    );
    push(cx, Toast::error("Resume failed").action("Retry"));
    r.click(cx, ids::TOAST_NOTICE_ACTION);
    assert!(r.has_keyboard(cx, &elsewhere), "a click on the action");
}

/// A newer toast replacing the focused one keeps the keyboard on the same button, and waits.
#[gpui::test]
fn a_replacing_toast_keeps_the_keyboard_on_its_slot(cx: &mut TestAppContext) {
    let r = open(cx);
    push(cx, Toast::error("one").action("Retry"));
    let action = r.stop(cx, Region::Notices, Element::Action);
    r.focus(cx, &action);
    push(cx, Toast::error("two").action("Undo"));
    assert!(r.texts(cx).contains(&"two".to_string()));
    assert!(
        r.has_keyboard(cx, &action),
        "the same slot keeps the keyboard"
    );
    advance(cx, 60_000);
    assert!(r.exists(cx, ids::TOAST_NOTICE), "the newer toast waits too");
}

/// Every window hosting the layer is watched: in a second one, the toasts run while it is
/// active and the keyboard on a toast pauses its corner.
#[gpui::test]
fn a_second_host_window_is_watched_too(cx: &mut TestAppContext) {
    let _first = open(cx);
    let second = open_window(cx);
    push(cx, Toast::error("unfocused"));
    advance(cx, NOTICE_MS);
    assert!(
        !second.exists(cx, ids::TOAST_NOTICE),
        "runs while the second window is active"
    );
    push(cx, Toast::error("focused"));
    let close = second.stop(cx, Region::Notices, Element::Close);
    second.focus(cx, &close);
    advance(cx, 60_000);
    assert!(
        second.exists(cx, ids::TOAST_NOTICE),
        "paused while the keyboard is on it"
    );
    let elsewhere = second.elsewhere.clone();
    second.focus(cx, &elsewhere);
    advance(cx, NOTICE_MS);
    assert!(!second.exists(cx, ids::TOAST_NOTICE), "then runs out");
}
