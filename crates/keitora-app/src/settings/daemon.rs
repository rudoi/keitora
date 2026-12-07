//! The drawer's Daemon section (`SettingsDrawer.tsx`'s `DaemonSection`): the daemon's
//! actions. The live read-out (state, PID, uptime, sessions) lives in the rail's dock.
//!
//! - `Reveal log in Finder` (when the daemon has a log) asks the backend
//!   (`reveal_daemon_log`); a failure toasts `Could not reveal log: …`.
//! - `Restart daemon` is the rail's one restart path: its restart confirm, then the restart,
//!   watched by the rail until recovery says how it went (`restart_outcome`, the toasts);
//!   meanwhile the button reads `Restarting…`.
//! - `Stop daemon` asks inline (`Confirm` / `Cancel` and the urgent line), then
//!   `daemon_shutdown`; a refusal (the real backend never stops a server) toasts
//!   `Could not stop daemon: …`. `Confirm` is disabled until the call settles.
//!
//! It reads the App model's store and follows the model's daemon slice.

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, App, Context, Entity, Render, Subscription, TestSupportExt, WeakEntity, Window,
};
use keitora_surfaces::Sessions;
use keitora_surfaces::{DaemonInfo, DaemonState};

use super::{line, note, section, section_title, Stops};
use crate::dialog::frame::{on, Button, Tone};
use crate::ids;
use crate::model::{AppModel, ModelEvent};
use crate::theme::RailTheme;
use crate::toast;

pub const TITLE: &str = "Daemon";
pub const NOTE: &str = "Live status, CPU, memory, and uptime are shown in the side rail.";
pub const REVEAL: &str = "Reveal log in Finder";
pub const RESTART: &str = "Restart daemon";
pub const RESTARTING: &str = "Restarting…";
pub const STOP: &str = "Stop daemon";
pub const NOT_CONNECTED: &str = "Daemon not connected";

/// The inline stop confirm's line.
pub fn confirm_stop_line(sessions: u32) -> String {
    format!("Confirm stop — {sessions} session(s) will be lost")
}

pub struct DaemonSection {
    model: WeakEntity<AppModel>,
    sessions: Arc<dyn Sessions>,
    /// The inline stop confirm is showing.
    confirm_stop: bool,
    /// The stop is in flight: `Confirm` waits for it.
    stopping: bool,
    stops: Stops,
    _sub: Subscription,
}

impl DaemonSection {
    pub fn new(
        model: &Entity<AppModel>,
        sessions: Arc<dyn Sessions>,
        cx: &mut Context<Self>,
    ) -> Self {
        let sub = cx.subscribe(model, |_, _, ev: &ModelEvent, cx| {
            if matches!(ev, ModelEvent::Changed { slices, .. } if slices.daemon) {
                cx.notify();
            }
        });
        DaemonSection {
            model: model.downgrade(),
            sessions,
            confirm_stop: false,
            stopping: false,
            stops: Stops::default(),
            _sub: sub,
        }
    }

    /// The daemon's status and whether the drawer's restart is being watched.
    fn read(&self, cx: &App) -> (Option<DaemonInfo>, bool) {
        self.model.upgrade().map_or((None, false), |m| {
            let m = m.read(cx);
            (m.store().daemon().cloned(), m.restart_watched())
        })
    }

    fn reveal_log(&mut self, cx: &mut Context<Self>) {
        let revealed = self.sessions.reveal_daemon_log();
        cx.spawn(async move |_, cx| {
            if let Err(e) = revealed.await {
                cx.update(|cx| toast::failure(cx, Some("Could not reveal log"), &e));
            }
        })
        .detach();
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        if let Some(model) = self.model.upgrade() {
            model.update(cx, |m, cx| m.restart_daemon(true, cx));
        }
    }

    fn set_confirm_stop(&mut self, on: bool, cx: &mut Context<Self>) {
        self.confirm_stop = on;
        cx.notify();
    }

    /// `Confirm`: shut the daemon down once; either way the confirm goes when it settles.
    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.stopping {
            return;
        }
        self.stopping = true;
        cx.notify();
        let stopped = self.sessions.daemon_shutdown();
        cx.spawn(async move |this, cx| {
            let r = stopped.await;
            let _ = this.update(cx, |s, cx| {
                if let Err(e) = r {
                    toast::failure(cx, Some("Could not stop daemon"), &e);
                }
                s.stopping = false;
                s.set_confirm_stop(false, cx);
            });
        })
        .detach();
    }
}

impl Render for DaemonSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let me = cx.weak_entity();
        let (info, restarting) = self.read(cx);
        let state = info.as_ref().map(|i| i.state);
        let connected = state == Some(DaemonState::Connected);
        // Restart also recovers an unavailable herdr; only the pre-connect state has
        // nothing to restart.
        let can_restart = state.is_some_and(|s| s != DaemonState::NeverStarted);
        let sessions = info.as_ref().map_or(0, |i| i.session_count);
        let reason = (info.as_ref())
            .and_then(|i| i.reason.clone())
            .map(|r| line(r, 11., t.busy));
        let reveal = info.as_ref().and_then(|i| i.log_path.as_ref()).map(|_| {
            Button::new(ids::SETTINGS_DAEMON_REVEAL, REVEAL, Tone::Ghost)
                .title(REVEAL)
                .focus(self.stops.of(ids::SETTINGS_DAEMON_REVEAL, cx))
                .on_click(on(&me, |s, cx| s.reveal_log(cx)))
        });
        let restart = Button::new(
            ids::SETTINGS_DAEMON_RESTART,
            if restarting { RESTARTING } else { RESTART },
            Tone::Ghost,
        )
        .busy(restarting)
        .disabled(!can_restart)
        .focus(self.stops.of(ids::SETTINGS_DAEMON_RESTART, cx))
        .on_click(on(&me, |s, cx| s.restart(cx)));
        let restart = if restarting {
            restart
        } else {
            restart.title(if can_restart {
                "Restart the daemon"
            } else {
                NOT_CONNECTED
            })
        };
        let stop = if self.confirm_stop {
            div()
                .flex()
                .flex_none()
                .gap(px(6.))
                .child(
                    Button::new(ids::SETTINGS_DAEMON_STOP_CONFIRM, "Confirm", Tone::Ghost)
                        .a11y(gpui_kit::Role::Button, "Confirm stop daemon")
                        .focus(self.stops.of(ids::SETTINGS_DAEMON_STOP_CONFIRM, cx))
                        .disabled(self.stopping)
                        .on_click(on(&me, |s, cx| s.stop(cx))),
                )
                .child(
                    Button::new(ids::SETTINGS_DAEMON_STOP_CANCEL, "Cancel", Tone::Ghost)
                        .focus(self.stops.of(ids::SETTINGS_DAEMON_STOP_CANCEL, cx))
                        .on_click(on(&me, |s, cx| s.set_confirm_stop(false, cx))),
                )
                .into_any_element()
        } else {
            Button::new(ids::SETTINGS_DAEMON_STOP, STOP, Tone::Ghost)
                .focus(self.stops.of(ids::SETTINGS_DAEMON_STOP, cx))
                .disabled(!connected)
                .title(if connected {
                    format!("Stop daemon — {sessions} session(s) will be lost")
                } else {
                    NOT_CONNECTED.to_string()
                })
                .on_click(on(&me, |s, cx| s.set_confirm_stop(true, cx)))
                .into_any_element()
        };
        let confirm_line =
            (self.confirm_stop).then(|| line(confirm_stop_line(sessions), 11., t.urgent));
        section(ids::SETTINGS_DAEMON)
            .child(section_title(ids::SETTINGS_DAEMON, TITLE, &t))
            .child(note(NOTE, &t))
            .children(reason)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(reveal)
                    .child(restart)
                    .child(stop),
            )
            .children(confirm_line)
            .test_support()
    }
}
