//! The confirm dialog (`ConfirmDialog.tsx`'s `confirmDialog` / `choiceDialog`): a title, a
//! body that keeps its line breaks, and Cancel, an optional second choice, and the
//! confirm button (outlined in accent, or in urgent when it is destructive). Escape and the
//! backdrop cancel; Enter presses Cancel, as Radix focuses the first button, Cancel.

use std::future::Future;
use std::rc::Rc;

use gpui_kit::{App, SharedString, Window};

use super::frame::{footer, frame, Button, Frame, Tone};
use super::{Ctl, Host, Keys, Reply};
use crate::dialog::copy::RestartCopy;
use crate::ids;

/// What the user picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Confirm,
    /// The second choice (`choiceDialog`'s `altLabel`).
    Alt,
    /// Cancel, Escape, the backdrop, Enter, or the dialog went away.
    Cancel,
}

/// What a confirm says.
#[derive(Clone, Debug)]
pub struct ConfirmOptions {
    pub title: SharedString,
    pub body: SharedString,
    pub confirm_label: SharedString,
    pub cancel_label: SharedString,
    /// The confirm button's look: accent outline, urgent when destructive, or a fill.
    pub tone: Tone,
    pub alt_label: Option<SharedString>,
    pub width: f32,
}

impl ConfirmOptions {
    pub fn new(
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        confirm_label: impl Into<SharedString>,
    ) -> Self {
        ConfirmOptions {
            title: title.into(),
            body: body.into(),
            confirm_label: confirm_label.into(),
            cancel_label: "Cancel".into(),
            tone: Tone::Accent,
            alt_label: None,
            width: WIDTH,
        }
    }

    /// Destructive: the confirm button is urgent.
    pub fn danger(mut self) -> Self {
        self.tone = Tone::Danger;
        self
    }

    /// `RestartDaemonDialog`: Cancel and a filled confirm, 420 px wide.
    pub fn restart(copy: RestartCopy) -> Self {
        ConfirmOptions {
            tone: Tone::Primary,
            width: 420.,
            ..ConfirmOptions::new(copy.title, copy.description, copy.confirm_label)
        }
    }

    /// A second choice between Cancel and the confirm (`choiceDialog`'s `altLabel`).
    pub fn alt(mut self, label: impl Into<SharedString>) -> Self {
        self.alt_label = Some(label.into());
        self
    }
}

/// React's confirm width.
pub const WIDTH: f32 = 460.;

/// Ask, after any dialog already open in `host`'s window.
pub fn confirm(host: &Host, opts: ConfirmOptions, cx: &mut App) -> impl Future<Output = Choice> {
    let (reply, rx) = Reply::new();
    host.open(
        Box::new(move |ctl, window, cx| open(opts, reply, ctl, window, cx)),
        cx,
    );
    async move { rx.await.unwrap_or(Choice::Cancel) }
}

fn open(opts: ConfirmOptions, reply: Reply<Choice>, ctl: Ctl, window: &mut Window, cx: &mut App) {
    reply.release_with(&ctl);
    let opts = Rc::new(opts);
    let keys = Keys::new();
    let k = keys.clone();
    keys.open_dialog(window, cx, move |dialog, _, cx| {
        let answer = |choice| reply.answer(&ctl, choice);
        let mut buttons =
            vec![
                Button::new(ids::CONFIRM_CANCEL, opts.cancel_label.clone(), Tone::Ghost)
                    .on_click(answer(Choice::Cancel)),
            ];
        if let Some(alt) = &opts.alt_label {
            buttons.push(
                Button::new(ids::CONFIRM_ALT, alt.clone(), Tone::Ghost)
                    .bold(true)
                    .on_click(answer(Choice::Alt)),
            );
        }
        buttons.push(
            Button::new(ids::CONFIRM_OK, opts.confirm_label.clone(), opts.tone)
                .on_click(answer(Choice::Confirm)),
        );
        let buttons = buttons.into_iter().map(|b| b.stop(&k, cx));
        let f = Frame::new(opts.title.clone(), opts.width).description(opts.body.clone());
        let on_ok = answer(Choice::Cancel);
        frame(dialog, &f, &ctl, None, Some(footer(buttons)), cx)
            // Closed through the host, as the buttons do, so the focus comes back at once
            // (gpui-component's own Enter close puts it back after its exit timer).
            .on_ok(move |_, window, cx| {
                on_ok(window, cx);
                false
            })
    });
}
