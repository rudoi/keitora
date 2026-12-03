//! The new-worktree dialog (`CreateWorktreeDialog.tsx`): a name field with the focus, and
//! Cancel and Create. Enter submits (the field ignores its own Enter; it reaches the
//! dialog's confirm). While the worktree is created the field and Cancel are disabled,
//! Escape and the backdrop do nothing, and a line says it can take a moment; a refusal
//! shows inline under the field and keeps the name. Success closes it with the name.
//!
//! The form is its own view, so typing (and the caret's blink) redraws it alone; only a
//! change of busy state rebuilds the dialog (Escape and the backdrop read it).

use std::future::Future;
use std::sync::Arc;

use gpui_kit::base::TestTextExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, App, Context, Entity, Focusable, Render, SharedString, Subscription, TestSupportExt,
    Window,
};
use keitora_surfaces::Projects;

use super::frame::{error_line, footer, frame, on, section_label, Button, Frame, Tone};
use super::{Ctl, Host, Keys, Reply};
use crate::assets::UI_FONT;
use crate::ids;
use crate::theme::{hsla, RailTheme};

/// React's width.
pub const WIDTH: f32 = 400.;
pub const TITLE: &str = "New worktree";
pub const DESCRIPTION: &str = "Enter a name for the new git worktree.";
pub const BUSY_NOTE: &str = "Creating worktree… this can take a moment.";

/// Ask for a name and create the worktree in project `key` (registry key): the created
/// worktree's name, or `None` when the user cancelled.
pub fn ask(
    host: &Host,
    projects: Arc<dyn Projects>,
    key: String,
    cx: &mut App,
) -> impl Future<Output = Option<String>> {
    let (reply, rx) = Reply::new();
    host.open(
        Box::new(move |ctl, window, cx| {
            reply.release_with(&ctl);
            let keys = Keys::new();
            let k = keys.clone();
            let form = cx.new(|cx| Form::new(projects, key, reply, ctl.clone(), k, window, cx));
            let focus = form.read(cx).input.read(cx).focus_handle(cx);
            keys.open_dialog(window, cx, move |dialog, _, cx| {
                let busy = form.read(cx).busy;
                let f = Frame::new(TITLE, WIDTH).description(DESCRIPTION).busy(busy);
                let submit = form.downgrade();
                frame(
                    dialog,
                    &f,
                    &ctl,
                    Some(form.clone().into_any_element()),
                    None,
                    cx,
                )
                // It closes itself once the worktree exists.
                .on_ok(move |_, _, cx| {
                    let _ = submit.update(cx, |f, cx| f.submit(cx));
                    false
                })
            });
            focus.focus(window, cx);
        }),
        cx,
    );
    async move { rx.await.ok() }
}

struct Form {
    input: Entity<InputState>,
    busy: bool,
    error: Option<SharedString>,
    projects: Arc<dyn Projects>,
    key: String,
    reply: Reply<String>,
    ctl: Ctl,
    keys: Keys,
    _input: Subscription,
}

impl Form {
    fn new(
        projects: Arc<dyn Projects>,
        key: String,
        reply: Reply<String>,
        ctl: Ctl,
        keys: Keys,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("my-feature"));
        // The Create button follows the text.
        let sub = cx.subscribe(&input, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        Form {
            input,
            busy: false,
            error: None,
            projects,
            key,
            reply,
            ctl,
            keys,
            _input: sub,
        }
    }

    fn name(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_string()
    }

    /// Busy or not: Escape and the backdrop read it when the dialog is built.
    fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        self.busy = busy;
        cx.notify();
        self.ctl.refresh(cx);
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let name = self.name(cx);
        if self.busy || name.is_empty() {
            return;
        }
        self.error = None;
        self.set_busy(true, cx);
        let create = self.projects.create_worktree(&self.key, &name);
        cx.spawn(async move |this, cx| {
            let result = create.await;
            let _ = this.update(cx, |f, cx| {
                // Gone meanwhile (the quit dialog preempted it): the result is ignored.
                if !f.ctl.is_current() {
                    return;
                }
                match result {
                    Ok(created) => {
                        f.reply.send(created);
                        f.ctl.close(cx);
                    }
                    Err(e) => {
                        f.error = Some(e.message().to_string().into());
                        f.set_busy(false, cx);
                    }
                }
            });
        })
        .detach();
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let busy = self.busy;
        let empty = self.name(cx).is_empty();
        let this = cx.weak_entity();
        let ctl = self.ctl.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .mt(px(8.))
            .font_family(UI_FONT)
            .child(section_label("Name", None, 0., cx))
            .child(
                div()
                    .id(ids::CREATE_WORKTREE_NAME)
                    .aria_label("Name")
                    .child(Input::new(&self.input).disabled(busy))
                    .test_support(),
            )
            .when(busy, |d| {
                d.child(
                    div()
                        .text_size(px(11.))
                        .text_color(hsla(t.tx3))
                        .child(BUSY_NOTE)
                        .test_text(BUSY_NOTE),
                )
            })
            .children(
                self.error
                    .clone()
                    .map(|e| error_line(ids::CREATE_WORKTREE_ERROR, e, cx)),
            )
            .child(
                div().mt(px(14.)).child(footer([
                    Button::new(ids::CREATE_WORKTREE_CANCEL, "Cancel", Tone::Ghost)
                        .disabled(busy)
                        .stop(&self.keys, cx)
                        .on_click(move |_, cx| ctl.close(cx)),
                    Button::new(
                        ids::CREATE_WORKTREE_OK,
                        if busy { "Creating…" } else { "Create" },
                        Tone::Primary,
                    )
                    .disabled(busy || empty)
                    .stop(&self.keys, cx)
                    .on_click(on(&this, |f, cx| f.submit(cx))),
                ])),
            )
    }
}
