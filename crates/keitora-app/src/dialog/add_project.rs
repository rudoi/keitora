//! The add-project dialog (`AddProjectDialog.tsx` around `AddProjectFlow.tsx`): choose a
//! folder (or import a legacy config when one was found), check it, then pick the
//! worktrees to track. Steps: entry → checking → error (with "Try again") or the picker.
//! Escape, the backdrop and the ✕ close it at any step, as React's do.
//!
//! The folder chooser is the platform's directory prompt behind [`PathPicker`], a
//! global that tests and demos replace.

use std::rc::Rc;
use std::sync::Arc;

use crate::dialog::copy::PickerVariant;
use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{div, px, App, Context, Entity, Render, SharedString, Window};
use keitora_surfaces::Projects;

use super::frame::{error_line, frame, heading, on, Button, Frame, Size, Tone};
use super::path_picker::PathPicker;
use super::worktree_picker::Picker;
use super::{Ctl, Host, Keys};
use crate::assets::{MONO_FONT, UI_FONT};
use crate::ids;
use crate::theme::{hsla, RailTheme};

/// React's width.
pub const WIDTH: f32 = 480.;
pub const TITLE: &str = "Add project";
pub const NO_PROJECT: &str = "No project configured";
pub const CHOOSE: &str = "Choose project folder…";
pub const IMPORT: &str = "Import existing task-config.json";
pub const CHECKING: &str = "Checking folder…";
pub const TRY_AGAIN: &str = "Try again";
/// The folder prompt's title.
pub const CHOOSE_PROMPT: &str = "Choose project folder";

enum Step {
    Entry,
    Checking,
    Error(SharedString),
    Pick(Entity<Picker>),
}

/// The flow inside the dialog.
pub struct AddProject {
    projects: Arc<dyn Projects>,
    ctl: Ctl,
    step: Step,
    /// A legacy config the user can import.
    legacy: Option<String>,
    /// The folder prompt is up: Choose and Import wait for it.
    choosing: bool,
    /// The dialog's keyboard, shared with the picker step.
    keys: Keys,
}

/// Open the add-project dialog (after any dialog already open). The rail follows the
/// backend's events, so nothing waits on it.
pub fn open(host: &Host, projects: Arc<dyn Projects>, cx: &mut App) {
    host.open(
        Box::new(move |ctl, window, cx| {
            let keys = Keys::new();
            let flow = cx.new(|cx| AddProject::new(projects, ctl.clone(), keys.clone(), cx));
            keys.open_dialog(window, cx, move |dialog, _, cx| {
                let close = ctl.clone();
                let f = Frame::new(TITLE, WIDTH).close(move |_, cx| close.close(cx));
                frame(
                    dialog,
                    &f,
                    &ctl,
                    Some(flow.clone().into_any_element()),
                    None,
                    cx,
                )
            });
        }),
        cx,
    );
}

impl AddProject {
    fn new(projects: Arc<dyn Projects>, ctl: Ctl, keys: Keys, cx: &mut Context<Self>) -> Self {
        // Detection is best-effort: the folder chooser is always there.
        let found = projects.detect_legacy();
        cx.spawn(async move |this, cx| {
            if let Ok(legacy) = found.await {
                let _ = this.update(cx, |f, cx| {
                    f.legacy = legacy;
                    cx.notify();
                });
            }
        })
        .detach();
        AddProject {
            projects,
            ctl,
            step: Step::Entry,
            legacy: None,
            choosing: false,
            keys,
        }
    }

    /// Whether Choose and Import can start (one at a time, from the entry or error step).
    fn idle(&self) -> bool {
        !self.choosing && matches!(self.step, Step::Entry | Step::Error(_))
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        self.choosing = true;
        let picked = PathPicker::folder(CHOOSE_PROMPT, cx);
        let projects = self.projects.clone();
        cx.spawn(async move |this, cx| {
            let picked = picked.await;
            // Onboard only while the dialog is still up: one dismissed (or preempted)
            // during the prompt adds nothing.
            let go = this.update(cx, |f, cx| {
                f.choosing = false;
                let go = matches!(picked, Ok(Some(_))) && f.ctl.is_current();
                if go {
                    f.set_step(Step::Checking, cx);
                }
                go
            });
            // Cancelled: stay on the entry step.
            let (Ok(true), Ok(Some(path))) = (go, picked) else {
                return;
            };
            let path = path.to_string_lossy().into_owned();
            let result = projects.onboard_project(&path).await;
            let _ = this.update(cx, |f, cx| match result {
                Ok(project) => {
                    let ctl = f.ctl.clone();
                    let keys = f.keys.clone();
                    let picker = cx.new(|cx| {
                        Picker::new(
                            f.projects.clone(),
                            project.name,
                            project.root,
                            PickerVariant::Onboarding,
                            Rc::new(move |cx| ctl.close(cx)),
                            keys,
                            cx,
                        )
                    });
                    f.set_step(Step::Pick(picker), cx);
                }
                Err(e) => f.set_step(Step::Error(e.message().to_string().into()), cx),
            });
        })
        .detach();
    }

    fn import_legacy(&mut self, cx: &mut Context<Self>) {
        if !self.idle() {
            return;
        }
        self.set_step(Step::Checking, cx);
        let migrate = self.projects.migrate_legacy();
        cx.spawn(async move |this, cx| {
            let result = migrate.await;
            let _ = this.update(cx, |f, cx| match result {
                Ok(Some(_)) => f.ctl.close(cx),
                // Gone between detection and import: back to the entry step.
                Ok(None) => {
                    f.legacy = None;
                    f.set_step(Step::Entry, cx);
                }
                Err(e) => f.set_step(Step::Error(e.message().to_string().into()), cx),
            });
        })
        .detach();
    }

    fn set_step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        cx.notify();
    }
}

impl Render for AddProject {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let this = cx.weak_entity();
        let card = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .w_full()
            .font_family(UI_FONT)
            .text_size(px(12.))
            .text_color(hsla(t.tx2));
        let error = match &self.step {
            Step::Checking => {
                return card
                    .child(div().child(CHECKING).test_text(CHECKING))
                    .into_any_element()
            }
            Step::Pick(picker) => return picker.clone().into_any_element(),
            Step::Error(e) => Some(e.clone()),
            Step::Entry => None,
        };
        let ctl = self.ctl.clone();
        card.child(heading(NO_PROJECT, None, cx))
            .children(
                error
                    .clone()
                    .map(|e| error_line(ids::ADD_PROJECT_ERROR, e, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .mt(px(2.))
                    .w_full()
                    .child(
                        Button::new(ids::ADD_PROJECT_CHOOSE, CHOOSE, Tone::Primary)
                            .size(Size::Wide)
                            .stop(&self.keys, cx)
                            .on_click(on(&this, |f, cx| f.choose_folder(cx))),
                    )
                    .children(self.legacy.is_some().then(|| {
                        Button::new(ids::ADD_PROJECT_IMPORT, IMPORT, Tone::Primary)
                            .size(Size::Wide)
                            .stop(&self.keys, cx)
                            .on_click(on(&this, |f, cx| f.import_legacy(cx)))
                    }))
                    .child(
                        Button::new(ids::ADD_PROJECT_CANCEL, "Cancel", Tone::Quiet)
                            .size(Size::Wide)
                            .stop(&self.keys, cx)
                            .on_click(move |_, cx| ctl.close(cx)),
                    ),
            )
            .children(self.legacy.clone().map(|path| {
                let line = format!("Found a legacy config at {path}");
                div()
                    .font_family(MONO_FONT)
                    .text_size(px(11.))
                    .opacity(0.7)
                    .child(line.clone())
                    .test_text(line)
            }))
            .children(error.is_some().then(|| {
                Button::new(ids::ADD_PROJECT_RETRY, TRY_AGAIN, Tone::Primary)
                    .size(Size::Wide)
                    .stop(&self.keys, cx)
                    .on_click(on(&this, |f, cx| f.set_step(Step::Entry, cx)))
            }))
            .into_any_element()
    }
}
