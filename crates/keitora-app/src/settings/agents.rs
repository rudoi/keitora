//! The drawer's Agent CLI updates section (`SettingsDrawer.tsx`'s `AgentUpdatesSection`):
//! per CLI its status (`entry_status_line`) and `installed · latest · via`; the check
//! interval, saved on blur or Enter (`parse_check_hours`; an invalid value goes back to the
//! saved one, and so does a failed save, which toasts); `check now`; `last checked …`.
//!
//! The snapshot and the manual check are the banner stack's (the app's agent update store);
//! the interval is a backend setting (`set_agent_update_check_hours`), seeded from the
//! drawer's settings read. Until a read lands (and when it fails) the interval is unknown:
//! the field is empty under `—`, and any valid value saves (React shows `?? 6`, which a
//! blur then never saves).

use std::sync::Arc;

use crate::banners::agent_update::{
    entry_status_line, last_checked_line, parse_check_hours, versions_line,
};
use gpui_kit::base::TestTextExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, Context, Entity, FontWeight, Render, Subscription, TestSupportExt, Window,
};
use keitora_surfaces::format::parse_iso_zoned;
use keitora_surfaces::providers::cli_title;
use keitora_surfaces::AgentUpdates;
use keitora_surfaces::CLI_KINDS;

use super::form::SettingsForm;
use super::{field, labeled, note, section, section_title, Stops, HOURS_INVALID};
use crate::banners::BannerStack;
use crate::dialog::frame::{on, Button, Tone};
use crate::ids;
use crate::local_time::local_offset_min_at;
use crate::theme::{hsla, RailTheme};
use crate::toast;

pub const TITLE: &str = "agent cli updates";
pub const HOURS_LABEL: &str = "check every (hours, 0 = app start only)";
pub const CHECK_NOW: &str = "check now";
pub const CHECKING: &str = "checking…";
/// The field's placeholder while the saved interval is unknown.
pub const UNKNOWN: &str = "—";
/// The input's width (`w-24`).
const HOURS_W: f32 = 96.;

pub struct AgentsSection {
    agent_updates: Arc<dyn AgentUpdates>,
    banners: Entity<BannerStack>,
    form: Entity<SettingsForm>,
    hours: Entity<InputState>,
    /// The interval as last saved (or seeded); `None` until a read or a save says.
    saved: Option<u32>,
    /// The settings read's interval the input was last seeded from.
    seeded: Option<u32>,
    stops: Stops,
    _subs: Vec<Subscription>,
}

impl AgentsSection {
    pub fn new(
        agent_updates: Arc<dyn AgentUpdates>,
        banners: &Entity<BannerStack>,
        form: &Entity<SettingsForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hours = cx.new(|cx| InputState::new(window, cx).placeholder(UNKNOWN));
        let subs = vec![
            cx.observe(banners, |_, _, cx| cx.notify()),
            cx.observe_in(form, window, |s, _, window, cx| s.seed(window, cx)),
            cx.subscribe_in(
                &hours,
                window,
                |s, _, ev: &InputEvent, window, cx| match ev {
                    InputEvent::Blur | InputEvent::PressEnter { .. } => s.save(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
        ];
        let mut s = AgentsSection {
            agent_updates,
            banners: banners.clone(),
            form: form.clone(),
            hours,
            saved: None,
            seeded: None,
            stops: Stops::default(),
            _subs: subs,
        };
        s.seed(window, cx);
        s
    }

    /// The settings read landed or changed: take its interval when it differs from what
    /// the input was seeded from.
    fn seed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = self
            .form
            .read(cx)
            .snapshot()
            .map(|s| s.user.agent_update_check_hours);
        if read.is_none() || read == self.seeded {
            return;
        }
        self.seeded = read;
        self.saved = read;
        self.set_text(read, window, cx);
    }

    /// The field shows `hours`, or nothing (under `—`) when unknown.
    fn set_text(&self, hours: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        let text = hours.map(|h| h.to_string()).unwrap_or_default();
        self.hours.update(cx, |s, cx| s.set_value(text, window, cx));
        cx.notify();
    }

    fn text(&self, cx: &Context<Self>) -> String {
        self.hours.read(cx).value().to_string()
    }

    /// Blur or Enter: an invalid value goes back to the saved one (or to unknown); a new
    /// one is saved (any valid one while the saved one is unknown), and a failed save goes
    /// back and toasts.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hours) = parse_check_hours(&self.text(cx)) else {
            self.set_text(self.saved, window, cx);
            return;
        };
        if self.saved == Some(hours) {
            return;
        }
        let prev = self.saved;
        self.saved = Some(hours);
        let saved = self.agent_updates.set_agent_update_check_hours(hours);
        cx.spawn_in(window, async move |this, cx| {
            if let Err(e) = saved.await {
                let _ = this.update_in(cx, |s, window, cx| {
                    s.saved = prev;
                    s.set_text(prev, window, cx);
                    toast::error(cx, format!("Could not save setting: {}", e.message()));
                });
            }
        })
        .detach();
    }

    /// The interval as saved (tests).
    #[cfg(test)]
    pub fn saved_hours(&self) -> Option<u32> {
        self.saved
    }

    /// The input (tests type into it).
    #[cfg(test)]
    pub fn hours_input(&self) -> &Entity<InputState> {
        &self.hours
    }
}

/// The local offset in force when `at` (an ISO time) was; UTC when it doesn't parse (the
/// line then shows `at` as it is).
fn checked_offset(at: &str) -> i32 {
    parse_iso_zoned(at).map_or(0, local_offset_min_at)
}

impl Render for AgentsSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let b = self.banners.read(cx);
        let snapshot = b.agent_snapshot();
        let checking = b.checking();
        let rows: Vec<_> = CLI_KINDS
            .into_iter()
            .map(|cli| {
                let entry = snapshot.and_then(|s| s.agents.get(&cli));
                let status = entry.map_or_else(|| "not checked yet".to_string(), entry_status_line);
                let versions = versions_line(entry);
                let title = cli_title(cli);
                div()
                    .id(ids::settings_agent(cli.as_str()))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(hsla(t.tx1))
                                    .child(title)
                                    .test_text(title),
                            )
                            .child(note(status, &t)),
                    )
                    .child(note(versions, &t))
                    .test_support()
            })
            .collect();
        let last = snapshot
            .and_then(|s| s.checked_at.as_deref())
            .map(|at| last_checked_line(at, checked_offset(at)))
            .map(|line| note(line, &t));
        // Empty while unknown is the placeholder, not a mistake.
        let text = self.text(cx);
        let unknown = text.is_empty() && self.saved.is_none();
        let invalid = !unknown && parse_check_hours(&text).is_none();
        // React's `aria-invalid`, as the field's description.
        let input = field(&self.hours, &t)
            .aria_label(HOURS_LABEL)
            .when(invalid, |i| {
                i.border_color(hsla(t.urgent))
                    .aria_description(HOURS_INVALID)
            });
        let banners = self.banners.downgrade();
        let check = Button::new(
            ids::SETTINGS_AGENTS_CHECK,
            if checking { CHECKING } else { CHECK_NOW },
            Tone::Ghost,
        )
        .busy(checking)
        .focus(self.stops.of(ids::SETTINGS_AGENTS_CHECK, cx))
        .on_click(on(&banners, |b, cx| b.check_agents(cx)));
        section(ids::SETTINGS_AGENTS)
            .child(section_title(ids::SETTINGS_AGENTS, TITLE, &t))
            .children(rows)
            .child(labeled(
                HOURS_LABEL,
                div()
                    .id(ids::SETTINGS_AGENTS_HOURS)
                    .w(px(HOURS_W))
                    .child(input)
                    .test_support(),
                &t,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(check)
                    .children(last),
            )
            .test_support()
    }
}
