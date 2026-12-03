//! The quit dialog (`QuitConfirmModal.tsx`), the window close guard's question when the
//! daemon holds live sessions: quit and leave them running, stop them all and quit, or
//! stay. It preempts whatever dialog is open (closing the window outranks it).
//!
//! Enter presses "Quit anyway" (its first, non-destructive button, which Radix focuses).
//! "Stop all & quit" leaves the dialog up and busy while the sessions stop: every button
//! is disabled and Escape and the backdrop do nothing, until the window closes.

use std::cell::Cell;
use std::future::Future;
use std::rc::Rc;

use crate::shell::close::guard::{QuitChoice, QuitPrompt};
use gpui_kit::prelude::*;
use gpui_kit::{div, px, App, Window};

use super::frame::{footer, frame, Button, Frame, Size, Tone};
use super::{Host, Keys, Reply};
use crate::ids;

/// React's quit dialog width.
pub const WIDTH: f32 = 420.;

/// Ask, now (preempting any open dialog), for a daemon holding `live` sessions.
pub fn ask(host: &Host, live: u32, cx: &mut App) -> impl Future<Output = QuitChoice> {
    let (reply, rx) = Reply::new();
    host.preempt(
        Box::new(move |ctl, window, cx| {
            reply.release_with(&ctl);
            let prompt = QuitPrompt::new(live);
            let busy = Rc::new(Cell::new(false));
            let keys = Keys::new();
            let k = keys.clone();
            keys.open_dialog(window, cx, move |dialog, _, cx| {
                let keep = reply.answer(&ctl, QuitChoice::Keep);
                let stop = {
                    let (reply, busy) = (reply.clone(), busy.clone());
                    move |window: &mut Window, _: &mut App| {
                        busy.set(true);
                        reply.send(QuitChoice::Stop);
                        // The busy state is read when the dialog is built.
                        window.refresh();
                    }
                };
                let is_busy = busy.get();
                let choices = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .mt(px(12.))
                    .child(
                        Button::new(ids::QUIT_KEEP, QuitPrompt::KEEP, Tone::Ghost)
                            .size(Size::Row)
                            .bold(true)
                            .suffix(QuitPrompt::KEEP_NOTE)
                            .disabled(is_busy)
                            .stop(&k, cx)
                            .on_click(reply.answer(&ctl, QuitChoice::Keep)),
                    )
                    .child(
                        Button::new(ids::QUIT_STOP, QuitPrompt::STOP, Tone::Danger)
                            .size(Size::Row)
                            .disabled(is_busy)
                            .stop(&k, cx)
                            .on_click(stop),
                    )
                    .into_any_element();
                let cancel = Button::new(ids::QUIT_CANCEL, QuitPrompt::CANCEL, Tone::Ghost)
                    .disabled(is_busy)
                    .stop(&k, cx)
                    .on_click(reply.answer(&ctl, QuitChoice::Cancel));
                let f = Frame::new(prompt.title, WIDTH)
                    .description(prompt.detail.clone())
                    .busy(is_busy);
                let busy = busy.clone();
                frame(dialog, &f, &ctl, Some(choices), Some(footer([cancel])), cx)
                    // Enter quits anyway (its first button), through the host.
                    .on_ok(move |_, window, cx| {
                        if !busy.get() {
                            keep(window, cx);
                        }
                        false
                    })
            });
        }),
        cx,
    );
    async move { rx.await.unwrap_or(QuitChoice::Cancel) }
}
