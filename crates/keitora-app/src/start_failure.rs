//! The installed Keitora's window when its real projects couldn't open: the cause, Retry and
//! Quit, never the demo data (which, with no switch to turn it off, would look like
//! the user's projects had gone).
//!
//! Retry checks the same choice again off the UI thread. Still failing, the window shows the
//! new cause; passing, it hands over to `on_ready` (the app quits and starts afresh,
//! `crate::relaunch`), since the whole app is built around the chosen projects at start-up.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{div, px, App, Context, Render, SharedString, TestSupportExt, Window};

use crate::banners::Button;
use crate::theme::{hsla, RailTheme};

pub const ROOT: &str = "start-failure";
pub const CAUSE: &str = "start-failure-cause";
pub const RETRY: &str = "start-failure-retry";
pub const QUIT: &str = "start-failure-quit";
pub const COPY: &str = "start-failure-copy";

pub const TITLE: &str = "Keitora couldn't open your projects";
pub const HINT: &str = "Fix the cause, then Retry. Your projects and tasks are untouched.";
pub const RETRY_LABEL: &str = "Retry";
pub const CHECKING_LABEL: &str = "Checking…";
pub const QUIT_LABEL: &str = "Quit";
pub const COPY_LABEL: &str = "Copy the cause";

/// The check Retry runs (off the UI thread): `Ok` once the projects would open.
pub type Check = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

pub struct StartFailure {
    cause: SharedString,
    checking: bool,
    check: Check,
    /// What a passing Retry does (the app: relaunch).
    on_ready: Rc<dyn Fn(&mut App)>,
}

impl StartFailure {
    pub fn new(
        cause: impl Into<SharedString>,
        check: Check,
        on_ready: Rc<dyn Fn(&mut App)>,
    ) -> Self {
        StartFailure {
            cause: cause.into(),
            checking: false,
            check,
            on_ready,
        }
    }

    /// The cause shown now.
    #[cfg(test)]
    pub fn cause(&self) -> &str {
        &self.cause
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        self.checking = true;
        cx.notify();
        let check = Arc::clone(&self.check);
        let task = cx.background_executor().spawn(async move { check() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.checking = false;
                match result {
                    Ok(()) => (s.on_ready.clone())(cx),
                    Err(e) => s.cause = e.into(),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for StartFailure {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let me = cx.weak_entity();
        let retry = Button::new(
            RETRY,
            if self.checking {
                CHECKING_LABEL
            } else {
                RETRY_LABEL
            },
            hsla(t.accent),
        )
        .enabled(!self.checking)
        .render(&t, move |_, _, cx| {
            let _ = me.update(cx, |s, cx| s.retry(cx));
        });
        let quit = Button::new(QUIT, QUIT_LABEL, hsla(t.line)).render(&t, |_, _, cx| cx.quit());
        let cause = self.cause.to_string();
        let copy = Button::new(COPY, COPY_LABEL, hsla(t.line)).render(&t, move |_, _, cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(cause.clone()));
        });
        div()
            .id(ROOT)
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(14.))
            .p(px(32.))
            .bg(hsla(t.bg0))
            .text_color(hsla(t.tx1))
            .child(div().text_size(px(18.)).child(TITLE))
            .child(
                div()
                    .id(CAUSE)
                    .text_color(hsla(t.urgent))
                    .child(self.cause.clone())
                    .test_support()
                    .test_text(self.cause.to_string()),
            )
            .child(div().text_size(px(12.)).text_color(hsla(t.tx3)).child(HINT))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(retry)
                    .child(copy)
                    .child(quit),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{size, Bounds, Point, TestAppContext, WindowBounds, WindowOptions};
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::Entity;

    use super::*;

    fn open(
        cx: &mut TestAppContext,
        check: Check,
        ready: Rc<Cell<u32>>,
    ) -> (gpui::AnyWindowHandle, Entity<StartFailure>) {
        cx.update(gpui_kit::init);
        let (handle, view) = cx.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Point::default(),
                        size: size(px(700.), px(400.)),
                    })),
                    ..Default::default()
                },
                cx,
                move |_, cx| {
                    cx.new(|_| {
                        StartFailure::new(
                            "the data folder isn't there",
                            check,
                            Rc::new(move |_| ready.set(ready.get() + 1)),
                        )
                    })
                },
            )
            .unwrap()
        });
        cx.run_until_parked();
        (handle, view)
    }

    fn click(cx: &mut TestAppContext, handle: gpui::AnyWindowHandle, id: &'static str) {
        cx.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            w.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// The cause is shown; a Retry that still fails shows the new cause and relaunches
    /// nothing.
    #[gpui::test]
    fn a_retry_that_still_fails_shows_the_new_cause(cx: &mut TestAppContext) {
        let ready = Rc::new(Cell::new(0));
        let check: Check = Arc::new(|| Err("the registry can't be read".into()));
        let (handle, view) = open(cx, check, ready.clone());
        cx.read(|cx| assert_eq!(view.read(cx).cause(), "the data folder isn't there"));
        click(cx, handle, RETRY);
        cx.read(|cx| assert_eq!(view.read(cx).cause(), "the registry can't be read"));
        assert_eq!(ready.get(), 0);
    }

    /// The cause can be copied out.
    #[gpui::test]
    fn the_cause_can_be_copied(cx: &mut TestAppContext) {
        let check: Check = Arc::new(|| Err("x".into()));
        let (handle, _) = open(cx, check, Rc::new(Cell::new(0)));
        click(cx, handle, COPY);
        let text = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(text.as_deref(), Some("the data folder isn't there"));
    }

    /// A Retry that passes hands over to the relaunch, once.
    #[gpui::test]
    fn a_retry_that_passes_relaunches(cx: &mut TestAppContext) {
        let ready = Rc::new(Cell::new(0));
        let check: Check = Arc::new(|| Ok(()));
        let (handle, _) = open(cx, check, ready.clone());
        click(cx, handle, RETRY);
        assert_eq!(ready.get(), 1);
    }
}
