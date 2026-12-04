//! The agent CLI update dialog (`AgentUpdateDialog.tsx`): runs a CLI's update and reports how
//! it went. On Windows a running CLI holds its executable open, so with live sessions it
//! first offers to stop them (`should_ask_to_stop`); then `agent_update_run` starts the
//! update and the outcome arrives as `Event::AgentUpdateRun`, which counts only when it is
//! newer than this run's start. On success it offers `restart {cli} sessions` (the banner's
//! own restart). Closing while the command runs asks first, inline (`interrupt_run_copy`,
//! `keep running` / `close anyway`); closing after a run started closes the update pane
//! (`agent_update_close`).
//!
//! **Departure:** React embeds a terminal pane on the reserved update session; here a panel
//! shows `Running <command>` and the outcome. The live pane belongs with the real terminal
//! flows, and the step machine is complete so it can drop in.
//!
//! The flow is an entity (as `deps_upgrade.rs`'s is): the frame shows the title and the
//! flow draws the step. The banner's `update` opens it through the shell.
//!
//! **Accessibility:** the progress lines (`Starting the update…`, `Stopping … sessions…`,
//! `Updating…` and then the outcome) are polite live regions (React's `role="status"
//! aria-live="polite"`). The interrupt confirm is an inline row, not a second dialog, so it
//! takes React's own semantics: `role="alertdialog"` named `Interrupt the update?` and
//! described by its line. gpui-base's `AlertDialog` (which takes no name) isn't used.

use std::sync::Arc;

use crate::banners::agent_update::{
    ask_to_stop_copy, close_interrupts_run, interrupt_run_copy, run_outcome_copy,
    should_ask_to_stop, stop_sessions_label, AgentUpdateStep, OutcomeCopy,
};
use crate::banners::update::BannerTone;
use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, AnyElement, App, Context, Entity, Render, Role, SharedString, Subscription,
    TestSupportExt, WeakEntity, Window,
};
use keitora_surfaces::providers::cli_title;
use keitora_surfaces::AgentUpdates;
use keitora_surfaces::CliKind;

use super::frame::{footer, frame, on, Button, Frame, Tone, CHIP_RADIUS};
use super::{Ctl, Host, Keys, Token};
use crate::a11y::A11yFlagsExt as _;
use crate::assets::{MONO_FONT, UI_FONT};
use crate::banners::BannerStack;
use crate::ids;
use crate::spinner;
use crate::theme::{hsla, RailTheme};

/// The surface's width. React's is 760 px around its terminal pane; without the pane the
/// panel needs less.
pub const WIDTH: f32 = 560.;
pub const STARTING: &str = "Starting the update…";
pub const UPDATING: &str = "Updating…";
/// The interrupt confirm's accessible name (React's `aria-label`).
pub const INTERRUPT_NAME: &str = "Interrupt the update?";

/// The dialog's title.
pub fn title(cli: CliKind) -> String {
    format!("Update {}", cli_title(cli))
}

/// The flow inside the dialog.
pub struct AgentUpdate {
    cli: CliKind,
    agent_updates: Arc<dyn AgentUpdates>,
    banners: WeakEntity<BannerStack>,
    /// Set once the host opened the dialog.
    ctl: Option<Ctl>,
    step: AgentUpdateStep,
    /// The run outcome number seen when this run started; only a newer one is this run's.
    base_seq: Option<u64>,
    /// The backend has an update pane to close.
    started: bool,
    /// Closing mid-run asked to confirm.
    confirm_close: bool,
    /// The dialog's keyboard (its buttons come and go with the steps).
    keys: Keys,
    _sub: Subscription,
}

/// Queue the dialog for `cli` behind any open one; on Windows (`windows`) it first asks to
/// stop live sessions. The caller keeps the token and the flow.
pub fn open(
    host: &Host,
    cli: CliKind,
    banners: &Entity<BannerStack>,
    agent_updates: Arc<dyn AgentUpdates>,
    windows: bool,
    cx: &mut App,
) -> (Token, Entity<AgentUpdate>) {
    let flow = cx.new(|cx| AgentUpdate::new(cli, banners, agent_updates, cx));
    let f = flow.clone();
    let token = host.open(
        Box::new(move |ctl, window, cx| {
            f.update(cx, |f, cx| {
                f.ctl = Some(ctl.clone());
                f.prepare(windows, cx);
            });
            let keys = f.read(cx).keys.clone();
            keys.open_dialog(window, cx, move |dialog, _, cx| build(dialog, &f, &ctl, cx));
        }),
        cx,
    );
    (token, flow)
}

fn build(
    dialog: gpui_kit::component::dialog::Dialog,
    flow: &Entity<AgentUpdate>,
    ctl: &Ctl,
    cx: &mut App,
) -> gpui_kit::component::dialog::Dialog {
    let f = flow.read(cx);
    let fr = Frame::new(title(f.cli), WIDTH);
    let (cancel, closed, ended) = (flow.downgrade(), ctl.clone(), flow.downgrade());
    frame(
        dialog,
        &fr,
        ctl,
        Some(flow.clone().into_any_element()),
        None,
        cx,
    )
    // Escape and the backdrop: mid-run, ask first; otherwise close.
    .on_cancel(move |_, _, cx| cancel.update(cx, |f, cx| f.cancel(cx)).unwrap_or(true))
    .on_close(move |_, _, cx| {
        closed.closed(cx);
        let _ = ended.update(cx, |f, cx| f.ended(cx));
    })
}

impl AgentUpdate {
    fn new(
        cli: CliKind,
        banners: &Entity<BannerStack>,
        agent_updates: Arc<dyn AgentUpdates>,
        cx: &mut Context<Self>,
    ) -> Self {
        // A run outcome lands in the banners' store.
        let sub = cx.observe(banners, |_, _, cx| cx.notify());
        AgentUpdate {
            cli,
            agent_updates,
            banners: banners.downgrade(),
            ctl: None,
            step: AgentUpdateStep::Preparing,
            base_seq: None,
            started: false,
            confirm_close: false,
            keys: Keys::new(),
            _sub: sub,
        }
    }

    #[cfg(test)]
    pub fn step(&self) -> &AgentUpdateStep {
        &self.step
    }

    fn set_step(&mut self, step: AgentUpdateStep, cx: &mut Context<Self>) {
        self.step = step;
        self.confirm_close = false;
        cx.notify();
    }

    /// The first step: on Windows, ask before updating under live sessions.
    fn prepare(&mut self, windows: bool, cx: &mut Context<Self>) {
        let live = windows.then(|| self.agent_updates.agent_update_live_sessions(self.cli));
        cx.spawn(async move |this, cx| {
            // Can't tell: update, and let the run show any failure.
            let live = match live {
                Some(live) => live.await.unwrap_or_default(),
                None => Vec::new(),
            };
            let _ = this.update(cx, |f, cx| {
                if f.step != AgentUpdateStep::Preparing {
                    return;
                }
                if should_ask_to_stop(windows, &live) {
                    f.set_step(AgentUpdateStep::Ask { count: live.len() }, cx);
                } else {
                    f.run(cx);
                }
            });
        })
        .detach();
    }

    /// Start the update; the plan's command shows while it runs.
    fn run(&mut self, cx: &mut Context<Self>) {
        self.set_step(AgentUpdateStep::Preparing, cx);
        self.started = true;
        self.base_seq = Some(self.run_seq(cx));
        let ran = self.agent_updates.agent_update_run(self.cli);
        cx.spawn(async move |this, cx| {
            let r = ran.await;
            let _ = this.update(cx, |f, cx| match r {
                Ok(plan) => f.set_step(AgentUpdateStep::Running(plan), cx),
                Err(e) => f.set_step(
                    AgentUpdateStep::Error {
                        message: e.message().to_string(),
                    },
                    cx,
                ),
            });
        })
        .detach();
    }

    /// `stop N sessions and update`.
    fn stop_then_run(&mut self, cx: &mut Context<Self>) {
        self.set_step(AgentUpdateStep::Stopping, cx);
        let stopped = self.agent_updates.agent_update_stop(self.cli);
        cx.spawn(async move |this, cx| {
            let r = stopped.await;
            let _ = this.update(cx, |f, cx| match r {
                Ok(_) => f.run(cx),
                Err(e) => f.set_step(
                    AgentUpdateStep::Error {
                        message: format!("Could not stop sessions: {}", e.message()),
                    },
                    cx,
                ),
            });
        })
        .detach();
    }

    fn run_seq(&self, cx: &App) -> u64 {
        self.banners.upgrade().map_or(0, |b| b.read(cx).run_seq())
    }

    /// This run's outcome, once one newer than its start arrived for this CLI.
    pub fn outcome(&self, cx: &App) -> Option<OutcomeCopy> {
        let base = self.base_seq?;
        let banners = self.banners.upgrade()?;
        let (seq, run) = banners.read(cx).run_for(self.cli)?;
        (seq > base).then(|| run_outcome_copy(self.cli, &run.outcome))
    }

    fn interrupts(&self, cx: &App) -> bool {
        close_interrupts_run(&self.step, self.outcome(cx).is_some())
    }

    /// `close`: mid-run, ask first; otherwise close.
    fn request_close(&mut self, cx: &mut Context<Self>) {
        if self.interrupts(cx) {
            self.confirm_close = true;
            cx.notify();
        } else {
            self.close(cx);
        }
    }

    /// Escape or the backdrop: whether the dialog closes.
    fn cancel(&mut self, cx: &mut Context<Self>) -> bool {
        if self.interrupts(cx) {
            self.confirm_close = true;
            cx.notify();
            return false;
        }
        true
    }

    /// Close the dialog (and the update pane, if a run started).
    fn close(&mut self, cx: &mut Context<Self>) {
        self.ended(cx);
        if let Some(ctl) = &self.ctl {
            ctl.close(cx);
        }
    }

    /// The dialog went, however it went: close the update pane once, if a run started.
    fn ended(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.started) {
            return;
        }
        let closed = self.agent_updates.agent_update_close();
        cx.spawn(async move |_, _| {
            let _ = closed.await;
        })
        .detach();
    }

    fn keep_running(&mut self, cx: &mut Context<Self>) {
        self.confirm_close = false;
        cx.notify();
    }

    /// `restart {cli} sessions`: the banner's restart, then close.
    fn restart_sessions(&mut self, cx: &mut Context<Self>) {
        let cli = self.cli;
        if let Some(b) = self.banners.upgrade() {
            b.update(cx, |b, cx| b.restart(cli, cx));
        }
        self.close(cx);
    }
}

/// A line with the spinner before it (`Loader2` + text, 12 px, `tx-3`).
fn busy_line(text: impl Into<SharedString>, t: &RailTheme) -> gpui_kit::Div {
    spinner::busy_line(ids::AGENT_UPDATE_SPINNER, text, 12., hsla(t.tx3))
}

/// A progress line as a polite live region named by its text, spoken as it changes.
fn progress(text: impl Into<SharedString>, t: &RailTheme) -> AnyElement {
    let text = text.into();
    div()
        .id(ids::AGENT_UPDATE_PROGRESS)
        .role(Role::Status)
        .aria_label(text.clone())
        .child(busy_line(text, t))
        .a11y_live()
        .test_support()
        .into_any_element()
}

impl Render for AgentUpdate {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let me = cx.weak_entity();
        let keys = self.keys.clone();
        let cli = self.cli;
        let mut rows: Vec<AnyElement> = Vec::new();
        match &self.step {
            AgentUpdateStep::Preparing => rows.push(progress(STARTING, &t)),
            AgentUpdateStep::Ask { count } => {
                let text = ask_to_stop_copy(cli, *count);
                rows.push(
                    div()
                        .text_size(px(12.))
                        .line_height(px(19.5))
                        .text_color(hsla(t.tx2))
                        .whitespace_normal()
                        .child(text.clone())
                        .test_text(text)
                        .into_any_element(),
                );
                rows.push(footer(vec![
                    Button::new(ids::AGENT_UPDATE_CANCEL, "cancel", Tone::Ghost)
                        .stop(&keys, cx)
                        .on_click(on(&me, |f, cx| f.close(cx))),
                    Button::new(ids::AGENT_UPDATE_ANYWAY, "update anyway", Tone::Ghost)
                        .stop(&keys, cx)
                        .on_click(on(&me, |f, cx| f.run(cx))),
                    Button::new(
                        ids::AGENT_UPDATE_STOP,
                        stop_sessions_label(*count),
                        Tone::Primary,
                    )
                    .stop(&keys, cx)
                    .on_click(on(&me, |f, cx| f.stop_then_run(cx))),
                ]));
            }
            AgentUpdateStep::Stopping => {
                rows.push(progress(format!("Stopping {} sessions…", cli.as_str()), &t))
            }
            AgentUpdateStep::Error { message } => {
                rows.push(
                    div()
                        .id(ids::AGENT_UPDATE_ERROR)
                        .text_size(px(12.))
                        .text_color(hsla(t.urgent))
                        .whitespace_normal()
                        .child(message.clone())
                        .test_text(message.clone())
                        .test_support()
                        .into_any_element(),
                );
                rows.push(footer(vec![Button::new(
                    ids::AGENT_UPDATE_CLOSE,
                    "close",
                    Tone::Ghost,
                )
                .stop(&keys, cx)
                .on_click(on(&me, |f, cx| f.close(cx)))]));
            }
            AgentUpdateStep::Running(plan) => {
                let command = plan.command.clone();
                rows.push(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(hsla(t.tx3))
                        .child("Running")
                        .child(
                            div()
                                .id(ids::AGENT_UPDATE_COMMAND)
                                .rounded(px(CHIP_RADIUS))
                                .border_1()
                                .border_color(hsla(t.line))
                                .bg(hsla(t.bg2))
                                .px(px(6.))
                                .py(px(1.))
                                .font_family(MONO_FONT)
                                .text_size(px(11.))
                                .text_color(hsla(t.tx1))
                                .child(command.clone())
                                .test_text(command.clone())
                                .test_support(),
                        )
                        .test_text(format!("Running {command}"))
                        .into_any_element(),
                );
                let outcome = self.outcome(cx);
                let status_name: SharedString = outcome
                    .as_ref()
                    .map_or(UPDATING.into(), |o| o.text.clone().into());
                let status = match &outcome {
                    Some(o) => div()
                        .text_size(px(12.))
                        .text_color(hsla(if o.tone == BannerTone::Error {
                            t.urgent
                        } else {
                            t.tx2
                        }))
                        .whitespace_normal()
                        .child(o.text.clone())
                        .test_text(o.text.clone())
                        .into_any_element(),
                    None => busy_line(UPDATING, &t).into_any_element(),
                };
                let restart = outcome.as_ref().filter(|o| o.can_restart).map(|_| {
                    Button::new(
                        ids::AGENT_UPDATE_RESTART,
                        format!("restart {} sessions", cli.as_str()),
                        Tone::Primary,
                    )
                    .stop(&keys, cx)
                    .on_click(on(&me, |f, cx| f.restart_sessions(cx)))
                });
                rows.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            // React's `role="status" aria-live="polite"`.
                            div()
                                .id(ids::AGENT_UPDATE_STATUS)
                                .role(Role::Status)
                                .aria_label(status_name)
                                .flex_1()
                                .min_w_0()
                                .child(status)
                                .a11y_live()
                                .test_support(),
                        )
                        .children(restart)
                        .child(
                            Button::new(ids::AGENT_UPDATE_CLOSE, "close", Tone::Ghost)
                                .stop(&keys, cx)
                                .on_click(on(&me, |f, cx| f.request_close(cx))),
                        )
                        .into_any_element(),
                );
                if self.confirm_close && outcome.is_none() {
                    let text = interrupt_run_copy(cli);
                    rows.push(
                        // React's `role="alertdialog" aria-label="Interrupt the update?"`.
                        div()
                            .id(ids::AGENT_UPDATE_INTERRUPT)
                            .role(Role::AlertDialog)
                            .aria_label(INTERRUPT_NAME)
                            .aria_description(text.clone())
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.))
                                    .text_color(hsla(t.urgent))
                                    .whitespace_normal()
                                    .child(text.clone())
                                    .test_text(text),
                            )
                            .child(
                                Button::new(ids::AGENT_UPDATE_KEEP, "keep running", Tone::Ghost)
                                    .stop(&keys, cx)
                                    .on_click(on(&me, |f, cx| f.keep_running(cx))),
                            )
                            .child(
                                Button::new(
                                    ids::AGENT_UPDATE_CLOSE_ANYWAY,
                                    "close anyway",
                                    Tone::Primary,
                                )
                                .stop(&keys, cx)
                                .on_click(on(&me, |f, cx| f.close(cx))),
                            )
                            .test_support()
                            .into_any_element(),
                    );
                }
            }
        }
        div()
            .id(ids::AGENT_UPDATE_BODY)
            .flex()
            .flex_col()
            .gap(px(12.))
            .font_family(UI_FONT)
            .children(rows)
            .test_support()
    }
}
