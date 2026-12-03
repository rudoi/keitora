//! The host and the confirm dialog, headless: a bare window under gpui-kit's `Root`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{size, AnyWindowHandle, Bounds, Point, TestAppContext, WindowBounds, WindowOptions};
use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{div, px, App, Context, FocusHandle, Render, TestSupportExt, Window};

use super::confirm::{confirm, Choice, ConfirmOptions};
use super::*;
use crate::ids;

/// A window with one focusable element, the "trigger" a dialog returns focus to.
struct Bare {
    focus: FocusHandle,
}

impl Render for Bare {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("trigger")
            .track_focus(&self.focus)
            .size_full()
            .child("x")
            .test_support()
    }
}

pub(crate) struct Rig {
    pub handle: AnyWindowHandle,
    pub host: Host,
    focus: FocusHandle,
}

pub(crate) fn open(cx: &mut TestAppContext) -> Rig {
    cx.update(|cx| {
        gpui_kit::init(cx);
        super::bind_keys(cx);
        cx.set_reduce_motion(true);
    });
    let (handle, focus) = cx.update(|cx| {
        let (handle, view) = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(900.), px(700.)),
                })),
                ..Default::default()
            },
            cx,
            |_, cx| {
                cx.new(|cx| Bare {
                    // A Tab stop, so a dialog that didn't trap Tab would hand it back here.
                    focus: cx.focus_handle().tab_stop(true),
                })
            },
        )
        .unwrap();
        let focus = view.read(cx).focus.clone();
        (handle, focus)
    });
    let host = cx
        .update_window(handle, |_, window, cx| {
            focus.focus(window, cx);
            Host::for_window(window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    Rig {
        handle,
        host,
        focus,
    }
}

impl Rig {
    pub fn win<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            f(window, cx)
        })
        .unwrap()
    }

    pub fn act(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App)) {
        self.win(cx, f);
        cx.run_until_parked();
        self.win(cx, |_, _| ());
    }

    pub fn click(&self, cx: &mut TestAppContext, id: &'static str) {
        self.act(cx, |w, cx| w.click(id, cx));
    }

    pub fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.act(cx, |w, cx| w.press(key, cx));
    }

    pub fn exists(&self, cx: &mut TestAppContext, id: &'static str) -> bool {
        self.win(cx, |w, _| w.try_find(id).is_some())
    }

    pub fn texts(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.win(cx, |w, _| {
            gpui_kit::base::test_support::texts(w)
                .iter()
                .map(|t| t.text().to_string())
                .collect()
        })
    }

    /// Ask a confirm; its answer lands in the returned list.
    fn ask(&self, cx: &mut TestAppContext, opts: ConfirmOptions) -> Rc<RefCell<Vec<Choice>>> {
        let out = Rc::new(RefCell::new(Vec::new()));
        let sink = out.clone();
        let host = self.host.clone();
        cx.update(|cx| {
            let fut = confirm(&host, opts, cx);
            cx.spawn(async move |_| {
                let choice = fut.await;
                sink.borrow_mut().push(choice);
            })
            .detach();
        });
        cx.run_until_parked();
        self.win(cx, |_, _| ());
        out
    }

    /// Whether the element `id` is drawn and has the keyboard.
    pub fn focused(&self, cx: &mut TestAppContext, id: &str) -> bool {
        let id = gpui_kit::SharedString::from(id.to_string());
        self.win(cx, move |w, _| {
            w.try_find(id).and_then(|e| e.focused()) == Some(true)
        })
    }

    /// Which of `ids` has the keyboard.
    pub fn focused_of<'a>(&self, cx: &mut TestAppContext, ids: &[&'a str]) -> Option<&'a str> {
        ids.iter().copied().find(|id| self.focused(cx, id))
    }

    fn focus_is_on_trigger(&self, cx: &mut TestAppContext) -> bool {
        let focus = self.focus.clone();
        self.win(cx, |w, _| focus.is_focused(w))
    }
}

fn remove() -> ConfirmOptions {
    ConfirmOptions::new(
        "Remove proj?",
        "It is removed from Keitora's registry only. Files on disk are not touched.",
        "Remove",
    )
    .danger()
}

#[gpui::test]
fn a_confirm_shows_its_title_body_and_buttons(cx: &mut TestAppContext) {
    let r = open(cx);
    let _answer = r.ask(cx, remove().alt("Keep it"));
    let texts = r.texts(cx);
    for t in [
        "Remove proj?",
        "It is removed from Keitora's registry only. Files on disk are not touched.",
        "Cancel",
        "Keep it",
        "Remove",
    ] {
        assert!(texts.iter().any(|x| x == t), "{t} in {texts:?}");
    }
    for id in [ids::CONFIRM_CANCEL, ids::CONFIRM_ALT, ids::CONFIRM_OK] {
        assert!(r.exists(cx, id), "{id}");
    }
}

#[gpui::test]
fn each_button_answers_and_closes(cx: &mut TestAppContext) {
    let r = open(cx);
    for (id, want) in [
        (ids::CONFIRM_OK, Choice::Confirm),
        (ids::CONFIRM_ALT, Choice::Alt),
        (ids::CONFIRM_CANCEL, Choice::Cancel),
    ] {
        let answer = r.ask(cx, remove().alt("Other"));
        r.click(cx, id);
        assert_eq!(*answer.borrow(), [want], "{id}");
        assert!(!r.exists(cx, ids::CONFIRM_OK), "{id} closes it");
        assert_eq!(r.host.current(), None);
    }
}

#[gpui::test]
fn escape_and_enter_cancel(cx: &mut TestAppContext) {
    let r = open(cx);
    for key in ["escape", "enter"] {
        let answer = r.ask(cx, remove());
        r.press(cx, key);
        assert_eq!(*answer.borrow(), [Choice::Cancel], "{key}");
        assert!(!r.exists(cx, ids::CONFIRM_OK), "{key} closes it");
        assert_eq!(r.host.current(), None, "{key}");
    }
}

#[gpui::test]
fn focus_moves_into_the_dialog_and_back(cx: &mut TestAppContext) {
    let r = open(cx);
    assert!(r.focus_is_on_trigger(cx));
    let _answer = r.ask(cx, remove());
    assert!(!r.focus_is_on_trigger(cx), "the dialog holds the focus");
    r.click(cx, ids::CONFIRM_CANCEL);
    assert!(r.focus_is_on_trigger(cx), "focus returns to the trigger");
}

#[gpui::test]
fn confirms_wait_their_turn(cx: &mut TestAppContext) {
    let r = open(cx);
    let first = r.ask(cx, ConfirmOptions::new("First?", "1", "Yes"));
    let second = r.ask(cx, ConfirmOptions::new("Second?", "2", "Yes"));
    assert_eq!(r.host.waiting(), 1);
    let texts = r.texts(cx);
    assert!(texts.iter().any(|t| t == "First?"));
    assert!(!texts.iter().any(|t| t == "Second?"), "one at a time");

    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(*first.borrow(), [Choice::Confirm]);
    assert!(second.borrow().is_empty());
    let texts = r.texts(cx);
    assert!(texts.iter().any(|t| t == "Second?"), "the next one opens");
    assert!(!texts.iter().any(|t| t == "First?"));

    r.press(cx, "escape");
    assert_eq!(*second.borrow(), [Choice::Cancel]);
    assert_eq!(r.host.current(), None);
    assert!(!r.exists(cx, ids::CONFIRM_OK));
}

#[gpui::test]
fn a_preempting_dialog_cancels_the_open_and_waiting_ones(cx: &mut TestAppContext) {
    let r = open(cx);
    let open_one = r.ask(cx, ConfirmOptions::new("Open?", "1", "Yes"));
    let waiting = r.ask(cx, ConfirmOptions::new("Waiting?", "2", "Yes"));
    let (reply, rx) = Reply::<Choice>::new();
    let host = r.host.clone();
    cx.update(|cx| {
        host.preempt(
            Box::new(move |ctl, window, cx| {
                reply.release_with(&ctl);
                let opts = ConfirmOptions::new("Quit?", "now", "Quit");
                window.open_dialog(cx, move |d, _, cx| {
                    super::frame::frame(
                        d,
                        &super::frame::Frame::new(opts.title.clone(), 400.),
                        &ctl,
                        None,
                        None,
                        cx,
                    )
                });
            }),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(*open_one.borrow(), [Choice::Cancel]);
    assert_eq!(*waiting.borrow(), [Choice::Cancel]);
    let texts = r.texts(cx);
    assert!(texts.iter().any(|t| t == "Quit?"), "{texts:?}");
    assert!(!texts.iter().any(|t| t == "Open?" || t == "Waiting?"));
    // Only the preempting dialog is left on screen.
    assert!(r.win(cx, |w, cx| w.has_active_dialog(cx)));
    r.press(cx, "escape");
    assert!(!r.win(cx, |w, cx| w.has_active_dialog(cx)));
    drop(rx);
}

#[gpui::test]
fn a_stale_close_leaves_the_newer_dialog_open(cx: &mut TestAppContext) {
    let r = open(cx);
    // A dialog whose work finishes after it was dismissed.
    let stale: Rc<RefCell<Option<Ctl>>> = Rc::default();
    let slot = stale.clone();
    let host = r.host.clone();
    cx.update(|cx| {
        host.open(
            Box::new(move |ctl, window, cx| {
                *slot.borrow_mut() = Some(ctl.clone());
                window.open_dialog(cx, move |d, _, _| {
                    let ctl = ctl.clone();
                    d.on_close(move |_, _, cx| ctl.closed(cx))
                });
            }),
            cx,
        );
    });
    cx.run_until_parked();
    r.press(cx, "escape");
    let next = r.ask(cx, ConfirmOptions::new("Next?", "n", "Yes"));
    assert!(r.exists(cx, ids::CONFIRM_OK));
    // The old dialog's work completes now: it must not close "Next?".
    let ctl = stale.borrow().clone().unwrap();
    assert!(!ctl.is_current());
    r.act(cx, |_, cx| ctl.close(cx));
    assert!(r.exists(cx, ids::CONFIRM_OK), "the newer dialog stays");
    assert!(next.borrow().is_empty());
}

#[gpui::test]
fn closing_the_window_cancels_its_dialogs(cx: &mut TestAppContext) {
    let r = open(cx);
    let open_one = r.ask(cx, ConfirmOptions::new("Open?", "1", "Yes"));
    let waiting = r.ask(cx, ConfirmOptions::new("Waiting?", "2", "Yes"));
    r.win(cx, |w, _| w.remove_window());
    cx.run_until_parked();
    assert_eq!(*open_one.borrow(), [Choice::Cancel]);
    assert_eq!(*waiting.borrow(), [Choice::Cancel]);
}

// ── Accessibility ─────────────────────────────────────────────────────────────

/// The dialog host (gpui-component's `Role::Dialog` node) is named by the title and
/// described by the description, through the patched gpui-component and gpui-base.
#[gpui::test]
fn a_confirm_is_a_dialog_named_by_its_title_and_described(cx: &mut TestAppContext) {
    use gpui_kit::test::TestQueryExt;
    let r = open(cx);
    let _answer = r.ask(cx, remove());
    let dialogs = r.win(cx, |w, _| w.find_all_by_role(gpui_kit::Role::Dialog));
    assert_eq!(dialogs.len(), 1, "one dialog node");
    assert_eq!(dialogs[0].label(), Some("Remove proj?"));
    assert_eq!(
        dialogs[0].description(),
        Some("It is removed from Keitora's registry only. Files on disk are not touched.")
    );
    // Its buttons are named; a disabled one says so.
    let ok = r.win(cx, |w, _| w.find(ids::CONFIRM_OK));
    assert_eq!(
        (ok.role(), ok.label()),
        (Some(gpui_kit::Role::Button), Some("Remove"))
    );
    assert_eq!(ok.disabled(), None);
}

/// Tab inside an open dialog never reaches what is behind it (the focus trap), and closing
/// it gives the keyboard back to the element that had it.
#[gpui::test]
fn a_dialog_traps_tab_and_returns_focus(cx: &mut TestAppContext) {
    let r = open(cx);
    let _answer = r.ask(cx, remove());
    for _ in 0..4 {
        r.press(cx, "tab");
        assert!(!r.focus_is_on_trigger(cx), "Tab stays in the dialog");
        assert!(
            r.win(cx, |w, cx| w.focused(cx).is_some()),
            "something in it has focus"
        );
    }
    r.press(cx, "escape");
    assert!(r.focus_is_on_trigger(cx), "focus returns to the trigger");
}

/// The new-worktree dialog: named and described, its Name field labelled, Tab stays inside
/// it, and Escape gives the keyboard back to the trigger.
#[gpui::test]
fn the_new_worktree_dialog_is_named_traps_tab_and_returns_focus(cx: &mut TestAppContext) {
    use gpui_kit::test::TestQueryExt;
    use keitora_demo::Demo;
    use keitora_surfaces::ManualTimer;
    use std::sync::Arc;
    let r = open(cx);
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).unwrap();
    let projects = mock.keitora().projects;
    let host = r.host.clone();
    cx.update(|cx| {
        let fut = super::create_worktree::ask(&host, projects, "proj".into(), cx);
        cx.spawn(async move |_| {
            fut.await;
        })
        .detach();
    });
    cx.run_until_parked();
    let dialogs = r.win(cx, |w, _| w.find_all_by_role(gpui_kit::Role::Dialog));
    assert_eq!(dialogs.len(), 1);
    assert_eq!(dialogs[0].label(), Some(super::create_worktree::TITLE));
    assert_eq!(
        dialogs[0].description(),
        Some(super::create_worktree::DESCRIPTION)
    );
    assert_eq!(
        r.win(cx, |w, _| w.find(ids::CREATE_WORKTREE_NAME)).label(),
        Some("Name")
    );
    for _ in 0..3 {
        r.press(cx, "tab");
        assert!(!r.focus_is_on_trigger(cx), "Tab stays in the dialog");
    }
    r.press(cx, "escape");
    assert!(r.focus_is_on_trigger(cx), "focus returns to the trigger");
}

/// A dialog is outside the focus shell: with the app's keys bound, F6 and Shift+F6 in a
/// dialog do nothing (the dialog stays, with the keyboard).
#[gpui::test]
fn f6_is_inert_in_a_dialog(cx: &mut TestAppContext) {
    let r = open(cx);
    cx.update(|cx| {
        crate::rail::bind_keys(cx);
        crate::focus::bind_keys(cx);
    });
    let answer = r.ask(cx, remove());
    let before = r.win(cx, |w, cx| w.focused(cx));
    for key in ["f6", "shift-f6"] {
        r.press(cx, key);
        assert!(r.exists(cx, ids::CONFIRM_OK), "{key}: the dialog stays");
        assert_eq!(r.win(cx, |w, cx| w.focused(cx)), before, "{key}");
        assert!(answer.borrow().is_empty(), "{key}: no answer");
    }
    assert!(!r.focus_is_on_trigger(cx));
}

// ── Keyboard stops ────────────────────────────────────────────────────────────

const CONFIRM_BUTTONS: [&str; 3] = [ids::CONFIRM_CANCEL, ids::CONFIRM_ALT, ids::CONFIRM_OK];

/// Focus starts on the surface; Tab cycles Cancel, the second choice and the confirm, round
/// and back, and Shift+Tab goes the other way, never leaving the dialog.
#[gpui::test]
fn tab_cycles_a_confirms_buttons_inside_it(cx: &mut TestAppContext) {
    let r = open(cx);
    let _answer = r.ask(cx, remove().alt("Keep it"));
    assert_eq!(
        r.focused_of(cx, &CONFIRM_BUTTONS),
        None,
        "the surface first"
    );
    for want in [
        ids::CONFIRM_CANCEL,
        ids::CONFIRM_ALT,
        ids::CONFIRM_OK,
        ids::CONFIRM_CANCEL,
    ] {
        r.press(cx, "tab");
        assert_eq!(r.focused_of(cx, &CONFIRM_BUTTONS), Some(want));
        assert!(!r.focus_is_on_trigger(cx));
    }
    r.press(cx, "shift-tab");
    assert_eq!(r.focused_of(cx, &CONFIRM_BUTTONS), Some(ids::CONFIRM_OK));
}

/// Enter on a focused button gives that button's answer (not the surface's default,
/// Cancel), and Space does the same.
#[gpui::test]
fn enter_and_space_on_a_focused_confirm_button_press_it(cx: &mut TestAppContext) {
    let r = open(cx);
    for key in ["enter", "space"] {
        for (tabs, want) in [(1, Choice::Cancel), (2, Choice::Alt), (3, Choice::Confirm)] {
            let answer = r.ask(cx, remove().alt("Keep it"));
            for _ in 0..tabs {
                r.press(cx, "tab");
            }
            r.press(cx, key);
            assert_eq!(*answer.borrow(), [want], "{key} after {tabs} tabs");
            assert_eq!(r.host.current(), None, "{key}: it closed");
            assert!(r.focus_is_on_trigger(cx), "{key}: focus went back");
        }
    }
}

/// The quit dialog: Enter on its surface quits and keeps the sessions running; Tab reaches
/// its choices and Cancel, and Enter on the focused Cancel cancels.
#[gpui::test]
fn the_quit_dialog_keeps_enter_on_keep_and_tabs_its_choices(cx: &mut TestAppContext) {
    use crate::shell::close::guard::QuitChoice;
    let r = open(cx);
    let ask = |r: &Rig, cx: &mut TestAppContext| {
        let out = Rc::new(RefCell::new(Vec::new()));
        let sink = out.clone();
        let host = r.host.clone();
        cx.update(|cx| {
            let fut = super::quit::ask(&host, 2, cx);
            cx.spawn(async move |_| {
                let answer = fut.await;
                sink.borrow_mut().push(answer);
            })
            .detach();
        });
        cx.run_until_parked();
        r.win(cx, |_, _| ());
        out
    };
    let answer = ask(&r, cx);
    r.press(cx, "enter");
    assert_eq!(*answer.borrow(), [QuitChoice::Keep]);

    let answer = ask(&r, cx);
    let order = [ids::QUIT_KEEP, ids::QUIT_STOP, ids::QUIT_CANCEL];
    for want in order {
        r.press(cx, "tab");
        assert_eq!(r.focused_of(cx, &order), Some(want));
    }
    r.press(cx, "enter");
    assert_eq!(*answer.borrow(), [QuitChoice::Cancel], "the focused Cancel");
}

/// A dialog built on [`Keys`] with two buttons that count their presses, B disabled or
/// gone on demand, and an Enter default that counts too.
#[derive(Default)]
struct Probe {
    a: Cell<u32>,
    b: Cell<u32>,
    ok: Cell<u32>,
    b_disabled: Cell<bool>,
    b_gone: Cell<bool>,
    keys: RefCell<Option<Keys>>,
}

const PROBE_A: &str = "probe-a";
const PROBE_B: &str = "probe-b";

impl Probe {
    fn open(r: &Rig, cx: &mut TestAppContext) -> Rc<Probe> {
        use super::frame::{footer, frame, Button, Frame, Tone};
        let probe = Rc::new(Probe::default());
        let p = probe.clone();
        let host = r.host.clone();
        cx.update(|cx| {
            host.open(
                Box::new(move |ctl, window, cx| {
                    let keys = Keys::new();
                    *p.keys.borrow_mut() = Some(keys.clone());
                    let k = keys.clone();
                    keys.open_dialog(window, cx, move |d, _, cx| {
                        let (pa, pb, pok) = (p.clone(), p.clone(), p.clone());
                        let mut buttons = vec![Button::new(PROBE_A, "A", Tone::Ghost)
                            .stop(&k, cx)
                            .on_click(move |_, _| pa.a.set(pa.a.get() + 1))];
                        if !p.b_gone.get() {
                            buttons.push(
                                Button::new(PROBE_B, "B", Tone::Primary)
                                    .disabled(p.b_disabled.get())
                                    .stop(&k, cx)
                                    .on_click(move |_, _| pb.b.set(pb.b.get() + 1)),
                            );
                        }
                        frame(
                            d,
                            &Frame::new("Probe", 400.),
                            &ctl,
                            None,
                            Some(footer(buttons)),
                            cx,
                        )
                        .on_ok(move |_, _, _| {
                            pok.ok.set(pok.ok.get() + 1);
                            false
                        })
                    });
                }),
                cx,
            );
        });
        cx.run_until_parked();
        r.win(cx, |_, _| ());
        probe
    }

    fn counts(&self) -> (u32, u32, u32) {
        (self.a.get(), self.b.get(), self.ok.get())
    }

    fn surface_focused(&self, r: &Rig, cx: &mut TestAppContext) -> bool {
        let surface = self.keys.borrow().as_ref().and_then(|k| k.surface());
        let surface = surface.expect("the surface was taken");
        r.win(cx, |w, _| surface.is_focused(w))
    }
}

/// Enter on a focused button presses it exactly once, and the dialog's default doesn't run
/// with it; Enter on the surface runs the default alone. Space presses a focused button.
#[gpui::test]
fn enter_presses_a_focused_button_once_and_the_surface_keeps_its_default(cx: &mut TestAppContext) {
    let r = open(cx);
    let p = Probe::open(&r, cx);
    assert!(p.surface_focused(&r, cx), "focus starts on the surface");
    r.press(cx, "enter");
    assert_eq!(p.counts(), (0, 0, 1), "the surface: the default");
    r.press(cx, "tab");
    r.press(cx, "enter");
    assert_eq!(p.counts(), (1, 0, 1), "A, once, and no default");
    r.press(cx, "tab");
    r.press(cx, "enter");
    assert_eq!(p.counts(), (1, 1, 1), "B, once, and no default");
    r.press(cx, "space");
    assert_eq!(p.counts(), (1, 2, 1), "Space presses B too");
}

/// Tab passes a disabled button by.
#[gpui::test]
fn tab_skips_a_disabled_button(cx: &mut TestAppContext) {
    let r = open(cx);
    let p = Probe::open(&r, cx);
    p.b_disabled.set(true);
    r.act(cx, |w, _| w.refresh());
    for _ in 0..3 {
        r.press(cx, "tab");
        assert_eq!(r.focused_of(cx, &[PROBE_A, PROBE_B]), Some(PROBE_A));
    }
}

/// A focused button that turns disabled keeps the keyboard (in the dialog, not dropped);
/// Enter on it does nothing, and Escape still closes the dialog.
#[gpui::test]
fn a_focused_button_that_turns_disabled_keeps_the_keyboard(cx: &mut TestAppContext) {
    let r = open(cx);
    let p = Probe::open(&r, cx);
    r.press(cx, "tab");
    r.press(cx, "tab");
    assert!(r.focused(cx, PROBE_B));
    p.b_disabled.set(true);
    r.act(cx, |w, _| w.refresh());
    assert!(r.focused(cx, PROBE_B), "it keeps the keyboard");
    r.press(cx, "enter");
    assert_eq!(p.counts(), (0, 0, 0), "a disabled button does nothing");
    r.press(cx, "escape");
    assert_eq!(r.host.current(), None, "Escape closes it");
    assert!(r.focus_is_on_trigger(cx));
}

/// A focused button that goes away hands the keyboard to the surface: Enter is the default
/// again, Tab goes on from there, and Escape closes.
#[gpui::test]
fn a_focused_button_that_goes_hands_the_keyboard_to_the_surface(cx: &mut TestAppContext) {
    let r = open(cx);
    let p = Probe::open(&r, cx);
    r.press(cx, "tab");
    r.press(cx, "tab");
    assert!(r.focused(cx, PROBE_B));
    p.b_gone.set(true);
    r.act(cx, |w, _| w.refresh());
    assert!(!r.exists(cx, PROBE_B));
    assert!(p.surface_focused(&r, cx), "the surface has it");
    r.press(cx, "enter");
    assert_eq!(p.counts(), (0, 0, 1), "Enter: the default");
    r.press(cx, "tab");
    assert!(r.focused(cx, PROBE_A), "Tab goes on from the surface");
    r.press(cx, "escape");
    assert_eq!(r.host.current(), None);
    assert!(r.focus_is_on_trigger(cx));
}

/// The new-worktree dialog keeps its field focused on open; Tab skips Create while the name
/// is empty and reaches it once there is one; Enter on a focused Cancel cancels.
#[gpui::test]
fn the_new_worktree_dialog_starts_in_its_field_and_tabs_its_enabled_buttons(
    cx: &mut TestAppContext,
) {
    use keitora_demo::Demo;
    use keitora_surfaces::ManualTimer;
    use std::sync::Arc;
    let r = open(cx);
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).unwrap();
    let projects = mock.keitora().projects;
    let host = r.host.clone();
    let out: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
    let sink = out.clone();
    cx.update(|cx| {
        let fut = super::create_worktree::ask(&host, projects, "proj".into(), cx);
        cx.spawn(async move |_| {
            let answer = fut.await;
            sink.borrow_mut().push(answer);
        })
        .detach();
    });
    cx.run_until_parked();
    let buttons = [ids::CREATE_WORKTREE_CANCEL, ids::CREATE_WORKTREE_OK];
    assert_eq!(r.focused_of(cx, &buttons), None, "the field has it");
    let mut seen = Vec::new();
    for _ in 0..4 {
        r.press(cx, "tab");
        seen.push(r.focused_of(cx, &buttons));
    }
    assert!(
        seen.contains(&Some(ids::CREATE_WORKTREE_CANCEL)),
        "{seen:?}"
    );
    assert!(!seen.contains(&Some(ids::CREATE_WORKTREE_OK)), "{seen:?}");
    // Back to the field, type a name: Create joins the order.
    for _ in 0..4 {
        if r.focused_of(cx, &buttons).is_none() {
            break;
        }
        r.press(cx, "tab");
    }
    r.act(cx, |w, cx| w.input("feat", cx));
    let mut reached = false;
    for _ in 0..4 {
        r.press(cx, "tab");
        reached |= r.focused(cx, ids::CREATE_WORKTREE_OK);
    }
    assert!(reached, "Create is a stop once it is enabled");
    for _ in 0..4 {
        if r.focused(cx, ids::CREATE_WORKTREE_CANCEL) {
            break;
        }
        r.press(cx, "tab");
    }
    r.press(cx, "enter");
    assert_eq!(*out.borrow(), [None], "the focused Cancel cancels");
    assert!(r.focus_is_on_trigger(cx));
}
