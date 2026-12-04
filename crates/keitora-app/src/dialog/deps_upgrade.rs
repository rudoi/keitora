//! The herdr upgrade dialog (`DepsUpgradeDialog.tsx`, `dialogModel`): the backend's
//! upgrade prompt or an Upgrade button elsewhere. A hard prompt has no Later; a herdr from
//! a package manager shows that manager's command and offers a Keitora-managed copy; a
//! failed run offers Copy details and Retry or Try direct download.
//!
//! Its two questions are **steps inside this one frame**, never a second dialog (the host
//! would queue it behind this one): upgrading under live sessions asks first
//! ([`Step::ConfirmRestart`], `upgradeConfirmCopy`), then an install that would replace a
//! herdr Keitora didn't install asks "Replace existing herdr?" ([`Step::ConfirmOverwrite`]).
//! Cancel, Escape and the backdrop in a question go back to the main step.
//!
//! The flow is an entity (as `add_project.rs`'s is): the builder reads its step for the
//! title, the description and the footer. Its content is the deps controller's
//! (`DepsController::dialog_model`), so the controller opens and closes it.

use std::rc::Rc;

use crate::settings::deps_copy::{
    asks_overwrite, overwrite_install, overwrite_question, upgrade_confirm_copy, DialogModel,
    InstallRequest, OverwriteChoice,
};
use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, App, Context, Entity, Render, Role, SharedString, Subscription, TestSupportExt,
    WeakEntity, Window,
};
use keitora_surfaces::DepsTier;

use super::frame::{footer, frame, on, Button, Frame, Tone, CHIP_RADIUS};
use super::{Ctl, Host, Keys, Token};
use crate::a11y::A11yFlagsExt as _;
use crate::assets::{MONO_FONT, UI_FONT};
use crate::deps_ctl::DepsController;
use crate::ids;
use crate::spinner::busy_line;
use crate::theme::{hsla, RailTheme};

/// React's width (`w-[460px]`); the live-session question is the restart confirm's 420.
pub const WIDTH: f32 = 460.;
pub const CONFIRM_WIDTH: f32 = 420.;
/// The line above an external install's command.
pub const EXTERNAL_NOTE: &str = "This herdr came from a package manager. Upgrade it there:";
/// The note while sessions run.
pub const LIVE_NOTE: &str = "Upgrading restarts herdr; running sessions resume afterwards.";

/// Where the flow is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Main,
    /// Upgrading restarts live sessions: confirm, then install on this tier.
    ConfirmRestart(Option<DepsTier>),
    /// The install on this tier would replace a herdr Keitora didn't install.
    ConfirmOverwrite(Option<DepsTier>),
}

/// The flow inside the dialog.
pub struct DepsUpgrade {
    deps: WeakEntity<DepsController>,
    /// Set once the host opened the dialog.
    ctl: Option<Ctl>,
    step: Step,
    /// What the surface was last built from ([`DepsUpgrade::surface`]).
    surface: Option<Surface>,
    /// The dialog's keyboard (each step has its own buttons).
    keys: Keys,
    /// Surface rebuilds asked of the host (tests).
    #[cfg(test)]
    refreshes: u64,
    _sub: Subscription,
}

/// What the surface (title, description, footer) is built from: the step, the content
/// with the running line's text left out, and the overwrite target. Anything else (an
/// install's progress) redraws only the flow's body.
type Surface = (Step, Option<DialogModel>, Option<String>);

/// Queue the dialog behind any open one; the controller keeps the token and the flow.
pub fn open(
    host: &Host,
    deps: Entity<DepsController>,
    cx: &mut App,
) -> (Token, Entity<DepsUpgrade>) {
    let flow = cx.new(|cx| DepsUpgrade::new(&deps, cx));
    let f = flow.clone();
    let token = host.open(
        Box::new(move |ctl, window, cx| {
            f.update(cx, |f, cx| {
                f.ctl = Some(ctl.clone());
                f.surface = Some(f.surface(cx));
            });
            // It lost its content while it waited its turn.
            if f.read(cx).model(cx).is_none() {
                ctl.close(cx);
                return;
            }
            let keys = f.read(cx).keys.clone();
            keys.open_dialog(window, cx, move |dialog, _, cx| build(dialog, &f, &ctl, cx));
        }),
        cx,
    );
    (token, flow)
}

/// The surface for the flow's step.
fn build(
    dialog: gpui_kit::component::dialog::Dialog,
    flow: &Entity<DepsUpgrade>,
    ctl: &Ctl,
    cx: &mut App,
) -> gpui_kit::component::dialog::Dialog {
    let f = flow.read(cx);
    let model = f.model(cx);
    let target = f.target(cx).unwrap_or_default();
    let weak = flow.downgrade();
    let (frame_, body, buttons) = match (f.step, &model) {
        // Momentarily, before the controller closes it.
        (_, None) => (Frame::untitled(WIDTH), None, Vec::new()),
        (Step::Main, Some(m)) => {
            let fr = Frame::new(m.title.clone(), WIDTH).description(m.body.clone());
            let body = has_body(m).then(|| flow.clone().into_any_element());
            (fr, body, main_buttons(m, &weak))
        }
        (Step::ConfirmRestart(_), Some(m)) => {
            let c = upgrade_confirm_copy(m.live_sessions);
            let fr = Frame::new(c.title, CONFIRM_WIDTH).description(c.description);
            let buttons = vec![
                Button::new(ids::CONFIRM_CANCEL, "Cancel", Tone::Ghost)
                    .on_click(on(&weak, DepsUpgrade::back)),
                Button::new(ids::CONFIRM_OK, c.confirm_label, Tone::Primary)
                    .on_click(on(&weak, DepsUpgrade::restart_confirmed)),
            ];
            (fr, None, buttons)
        }
        (Step::ConfirmOverwrite(_), Some(_)) => {
            let q = overwrite_question(&target);
            let fr = Frame::new(q.title, WIDTH).description(q.body);
            let buttons = vec![
                Button::new(ids::CONFIRM_CANCEL, q.cancel_label, Tone::Ghost)
                    .on_click(on(&weak, DepsUpgrade::back)),
                Button::new(ids::CONFIRM_ALT, q.alt_label, Tone::Ghost)
                    .bold(true)
                    .on_click(on(&weak, DepsUpgrade::keep)),
                Button::new(ids::CONFIRM_OK, q.confirm_label, Tone::Accent)
                    .on_click(on(&weak, DepsUpgrade::replace)),
            ];
            (fr, None, buttons)
        }
    };
    let buttons: Vec<Button> = buttons
        .into_iter()
        .map(|b| b.stop(&flow.read(cx).keys, cx))
        .collect();
    let footer_ = (!buttons.is_empty()).then(|| footer(buttons));
    let (cancel, ok) = (flow.downgrade(), flow.downgrade());
    frame(dialog, &frame_, ctl, body, footer_, cx)
        // Escape and the backdrop: back to the main step from a question, else the
        // dialog's own close (snooze or hide).
        .on_cancel(move |_, _, cx| cancel.update(cx, |f, cx| f.cancel(cx)).unwrap_or(true))
        // Enter in a question presses its Cancel (Radix focuses Cancel first); the main
        // step does nothing on it.
        .on_ok(move |_, _, cx| {
            let _ = ok.update(cx, |f, cx| {
                if f.step != Step::Main {
                    f.back(cx);
                }
            });
            false
        })
}

/// Whether the main step draws anything under its description.
fn has_body(m: &DialogModel) -> bool {
    m.external.is_some() || m.live_sessions > 0 || m.running.is_some() || m.failure.is_some()
}

/// The main step's footer: Copy details, Re-check, Later / Hide, then the main button.
fn main_buttons(m: &DialogModel, flow: &WeakEntity<DepsUpgrade>) -> Vec<Button> {
    let busy = m.running.is_some();
    let mut out = Vec::new();
    if m.failure.is_some() && !busy {
        out.push(
            Button::new(ids::DEPS_UPGRADE_COPY, "Copy details", Tone::Ghost)
                .on_click(on(flow, DepsUpgrade::copy_details)),
        );
    }
    if m.external.is_some() {
        out.push(
            Button::new(ids::DEPS_UPGRADE_RECHECK, "Re-check", Tone::Ghost)
                .disabled(busy)
                .on_click(on(flow, DepsUpgrade::recheck)),
        );
    }
    if !m.hard {
        out.push(
            Button::new(
                ids::DEPS_UPGRADE_LATER,
                if busy { "Hide" } else { "Later" },
                Tone::Ghost,
            )
            .on_click(on(flow, DepsUpgrade::later)),
        );
    }
    out.push(
        Button::new(ids::DEPS_UPGRADE_PRIMARY, primary_label(m), Tone::Primary)
            .disabled(busy)
            .on_click(on(flow, DepsUpgrade::primary)),
    );
    out
}

impl DepsUpgrade {
    fn new(deps: &Entity<DepsController>, cx: &mut Context<Self>) -> Self {
        // The controller's content changed: draw it, and rebuild the surface.
        let sub = cx.observe(deps, |f, _, cx| f.changed(cx));
        DepsUpgrade {
            deps: deps.downgrade(),
            ctl: None,
            step: Step::Main,
            surface: None,
            keys: Keys::new(),
            #[cfg(test)]
            refreshes: 0,
            _sub: sub,
        }
    }

    /// The content, from the controller.
    pub fn model(&self, cx: &App) -> Option<Rc<DialogModel>> {
        self.deps.upgrade().and_then(|d| d.read(cx).dialog_model())
    }

    /// The herdr an install would replace, from the controller.
    fn target(&self, cx: &App) -> Option<String> {
        self.deps
            .upgrade()
            .and_then(|d| d.read(cx).overwrite_target().map(str::to_string))
    }

    fn surface(&self, cx: &App) -> Surface {
        let model = self.model(cx).map(|m| DialogModel {
            running: m.running.as_ref().map(|_| String::new()),
            ..(*m).clone()
        });
        (self.step, model, self.target(cx))
    }

    #[cfg(test)]
    pub fn step(&self) -> Step {
        self.step
    }

    #[cfg(test)]
    pub fn refreshes(&self) -> u64 {
        self.refreshes
    }

    /// Redraw the body; rebuild the surface (a window refresh) only when what it is built
    /// from changed.
    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(ctl) = self.ctl.clone() else {
            return;
        };
        let surface = self.surface(cx);
        if self.surface.as_ref() != Some(&surface) {
            self.surface = Some(surface);
            #[cfg(test)]
            {
                self.refreshes += 1;
            }
            ctl.refresh(cx);
        }
    }

    fn set_step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        self.changed(cx);
    }

    /// The controller closes it (nothing left to show).
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(ctl) = &self.ctl {
            ctl.close(cx);
        }
    }

    fn with_deps(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut DepsController, &mut Context<DepsController>),
    ) {
        if let Some(d) = self.deps.upgrade() {
            d.update(cx, f);
        }
    }

    /// The main button: on `tier`, asking first under live sessions.
    fn start(&mut self, tier: Option<DepsTier>, cx: &mut Context<Self>) {
        let live = self.model(cx).map_or(0, |m| m.live_sessions);
        if live > 0 {
            self.set_step(Step::ConfirmRestart(tier), cx);
        } else {
            self.proceed(tier, cx);
        }
    }

    /// Past the live-session question: ask about the overwrite, or install.
    fn proceed(&mut self, tier: Option<DepsTier>, cx: &mut Context<Self>) {
        if asks_overwrite(self.target(cx).as_deref(), tier) {
            self.set_step(Step::ConfirmOverwrite(tier), cx);
        } else {
            self.install(
                InstallRequest {
                    tier,
                    confirm_overwrite: false,
                },
                cx,
            );
        }
    }

    fn install(&mut self, req: InstallRequest, cx: &mut Context<Self>) {
        self.set_step(Step::Main, cx);
        self.with_deps(cx, |d, cx| d.start_install(req, cx));
    }

    fn primary(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.model(cx) else { return };
        let busy = m.running.is_some();
        let tier = match &m.failure {
            Some(f) if f.try_direct && !busy => Some(DepsTier::Direct),
            _ => m.primary.tier,
        };
        if !busy {
            self.start(tier, cx);
        }
    }

    fn restart_confirmed(&mut self, cx: &mut Context<Self>) {
        if let Step::ConfirmRestart(tier) = self.step {
            self.proceed(tier, cx);
        }
    }

    fn answer(&mut self, choice: OverwriteChoice, cx: &mut Context<Self>) {
        let Step::ConfirmOverwrite(tier) = self.step else {
            return;
        };
        match overwrite_install(choice, tier) {
            Some(req) => self.install(req, cx),
            None => self.set_step(Step::Main, cx),
        }
    }

    fn replace(&mut self, cx: &mut Context<Self>) {
        self.answer(OverwriteChoice::Replace, cx);
    }

    fn keep(&mut self, cx: &mut Context<Self>) {
        self.answer(OverwriteChoice::Keep, cx);
    }

    /// A question's Cancel: back to the main step.
    fn back(&mut self, cx: &mut Context<Self>) {
        self.set_step(Step::Main, cx);
    }

    /// Escape or the backdrop: whether the dialog closes.
    fn cancel(&mut self, cx: &mut Context<Self>) -> bool {
        if self.step != Step::Main {
            self.back(cx);
            return false;
        }
        self.with_deps(cx, |d, cx| d.dismissed(cx));
        true
    }

    /// Later / Hide.
    fn later(&mut self, cx: &mut Context<Self>) {
        self.with_deps(cx, |d, cx| d.dismissed(cx));
        self.close(cx);
    }

    fn recheck(&mut self, cx: &mut Context<Self>) {
        self.with_deps(cx, |d, cx| d.recheck(true, cx));
    }

    fn copy_details(&mut self, cx: &mut Context<Self>) {
        self.with_deps(cx, |d, cx| d.copy_details(cx));
    }
}

impl Render for DepsUpgrade {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let Some(m) = self.model(cx) else {
            return div().into_any_element();
        };
        let busy = m.running.is_some();
        let external = m.external.clone().map(|cmd| {
            div()
                .mt(px(4.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(hsla(t.tx3))
                        .child(EXTERNAL_NOTE)
                        .test_text(EXTERNAL_NOTE),
                )
                .child(
                    div()
                        .id(ids::DEPS_UPGRADE_EXTERNAL)
                        .rounded(px(CHIP_RADIUS))
                        .border_1()
                        .border_color(hsla(t.line))
                        .bg(hsla(t.bg2))
                        .px(px(12.))
                        .py(px(8.))
                        .font_family(MONO_FONT)
                        .text_size(px(11.))
                        .text_color(hsla(t.tx1))
                        .whitespace_normal()
                        .child(div().child(cmd.clone()).test_text(cmd))
                        .test_support(),
                )
        });
        let live = (m.live_sessions > 0 && !busy).then(|| {
            div()
                .mt(px(4.))
                .text_size(px(11.))
                .text_color(hsla(t.tx3))
                .child(LIVE_NOTE)
                .test_text(LIVE_NOTE)
        });
        // The install's progress, spoken as it moves (a polite live region).
        let running = m.running.clone().map(|label| {
            div()
                .id(ids::DEPS_UPGRADE_RUNNING)
                .role(Role::Status)
                .aria_label(label.clone())
                .mt(px(4.))
                .child(busy_line(
                    ids::DEPS_UPGRADE_SPINNER,
                    label,
                    12.,
                    hsla(t.tx2),
                ))
                .a11y_live()
                .test_support()
        });
        let failure = m.failure.clone().filter(|_| !busy).map(|f| {
            div()
                .mt(px(4.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(hsla(t.urgent))
                        .child(f.text.clone())
                        .test_text(f.text),
                )
                .when(!f.message.is_empty(), |d| {
                    d.child(
                        div()
                            .font_family(MONO_FONT)
                            .text_size(px(11.))
                            .text_color(hsla(t.tx3))
                            .whitespace_normal()
                            .child(f.message.clone())
                            .test_text(f.message),
                    )
                })
        });
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .font_family(UI_FONT)
            .children(external)
            .children(live)
            .children(running)
            .children(failure)
            .into_any_element()
    }
}

/// A label for the main button: Retry after a failed run of a managed install, else the
/// model's.
pub fn primary_label(m: &DialogModel) -> SharedString {
    let busy = m.running.is_some();
    match &m.failure {
        Some(f) if f.try_direct && !busy => "Try direct download".into(),
        Some(_) if !busy && m.external.is_none() => "Retry".into(),
        _ => m.primary.label.clone().into(),
    }
}
