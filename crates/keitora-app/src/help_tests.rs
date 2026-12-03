//! Headless tests for the help overlay under a bare root view: its content (title, close
//! label, sections and rows in table order, footer), its focus and its close events.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{size, AnyWindowHandle, Bounds, Point, TestAppContext, WindowBounds, WindowOptions};
use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{div, px, App, AppContext, Context, Entity, Render, Subscription, Window};

use super::{HelpEvent, HelpOverlay};
use crate::ids;

struct Host {
    help: Entity<HelpOverlay>,
    closes: Rc<RefCell<usize>>,
    _sub: Subscription,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().relative().child(self.help.clone())
    }
}

struct Rig {
    handle: AnyWindowHandle,
    host: Entity<Host>,
}

fn open(cx: &mut TestAppContext) -> Rig {
    cx.update(gpui_kit::init);
    let (handle, host) = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(1000.), px(800.)),
                })),
                ..Default::default()
            },
            cx,
            |window, cx| {
                let help = cx.new(|cx| HelpOverlay::new(window, cx));
                let closes = Rc::new(RefCell::new(0));
                let sink = closes.clone();
                let sub = cx.subscribe(&help, move |_, ev: &HelpEvent, _| match ev {
                    HelpEvent::Close => *sink.borrow_mut() += 1,
                });
                cx.new(|_| Host {
                    help,
                    closes,
                    _sub: sub,
                })
            },
        )
        .unwrap()
    });
    cx.run_until_parked();
    Rig { handle, host }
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

    fn texts(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.win(cx, |w, _| {
            gpui_kit::base::test_support::texts(w)
                .iter()
                .map(|t| t.text().to_string())
                .collect()
        })
    }

    fn closes(&self, cx: &mut TestAppContext) -> usize {
        cx.read(|cx| *self.host.read(cx).closes.borrow())
    }

    fn top_of(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> f32 {
        let id = id.into();
        self.win(cx, |w, _| f32::from(w.find(id).bounds().origin.y))
    }
}

/// The card: `Keyboard shortcuts`, a ✕ labelled `Close`, the `Global` section with the
/// keymap's rows in table order and the app's additions (F6) after them, then `Board` with
/// `d`, and the footer.
#[gpui::test]
fn shows_the_title_close_label_and_rows_in_order(cx: &mut TestAppContext) {
    let r = open(cx);
    let texts = r.texts(cx);
    for t in [
        "Keyboard shortcuts",
        "Close",
        "Global",
        "Terminal search",
        "Select worktree (1–9)",
        "Press ? or Esc to close",
    ] {
        assert!(texts.iter().any(|x| x == t), "{t}: {texts:?}");
    }
    for t in [
        "Board",
        "Dispatch selected card",
        "Previous project",
        "Open diff view",
        "Next region",
        "Previous region",
    ] {
        assert!(texts.iter().any(|x| x == t), "{t}: {texts:?}");
    }
    assert!(!texts.iter().any(|x| x == "Select worktree 2"));
    let ids_in_order = [
        "worktree.prev",
        "worktree.next",
        "diff.open",
        "search.open",
        "terminal.scrollUp",
        "terminal.scrollDown",
        "terminal.scrollToLive",
        "font.increase",
        "font.decrease",
        "font.reset",
        "perf.toggle",
        "help.toggle",
        "worktree.select.1",
        "project.prev",
        "project.next",
        "region.next",
        "region.prev",
        "board.dispatch",
    ];
    let tops: Vec<f32> = ids_in_order
        .iter()
        .map(|id| r.top_of(cx, ids::help_row(id)))
        .collect();
    assert!(tops.windows(2).all(|w| w[0] < w[1]), "{tops:?}");
    // The lane row's chips: Ctrl 1 – 9, the dash plain.
    let chips = r.win(cx, |w, _| {
        gpui_kit::base::test_support::texts(w)
            .iter()
            .filter(|t| {
                t.path()
                    .contains(&gpui::ElementId::from(ids::help_row("worktree.select.1")))
            })
            .map(|t| t.text().to_string())
            .collect::<Vec<_>>()
    });
    let mod_key = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl"
    };
    assert_eq!(
        chips,
        [mod_key, "1", "–", "9", "Select worktree (1–9)"],
        "{chips:?}"
    );
}

/// The help takes the keyboard on open.
#[gpui::test]
fn takes_focus_on_open(cx: &mut TestAppContext) {
    let r = open(cx);
    let help = cx.read(|cx| r.host.read(cx).help.clone());
    assert!(r.win(cx, |w, cx| help.read(cx).focus_handle().is_focused(w)));
}

/// ✕ and the backdrop ask to close; a click on the card doesn't.
#[gpui::test]
fn the_close_button_and_the_backdrop_emit_close(cx: &mut TestAppContext) {
    let r = open(cx);
    r.win(cx, |w, cx| w.click(ids::HELP_CARD, cx));
    assert_eq!(r.closes(cx), 0);
    r.win(cx, |w, cx| w.click(ids::HELP_CLOSE, cx));
    assert_eq!(r.closes(cx), 1);
    r.win(cx, |w, cx| {
        w.click_at(ids::HELP_BACKDROP, gpui::point(px(4.), px(4.)), cx)
    });
    assert_eq!(r.closes(cx), 2);
}

/// For assistive technology the card is a dialog named "Keyboard shortcuts" and its ✕ a
/// button named "Close".
#[gpui::test]
fn the_card_is_a_named_dialog_with_a_named_close(cx: &mut TestAppContext) {
    let r = open(cx);
    let (card, close) = r.win(cx, |w, _| (w.find(ids::HELP_CARD), w.find(ids::HELP_CLOSE)));
    assert_eq!(card.role(), Some(gpui_kit::Role::Dialog));
    assert_eq!(card.label(), Some("Keyboard shortcuts"));
    assert_eq!(close.role(), Some(gpui_kit::Role::Button));
    assert_eq!(close.label(), Some("Close"));
}
