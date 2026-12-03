//! The drawer's Updates section (`SettingsDrawer.tsx`'s `UpdatesSection`): the app's
//! version, the auto-check toggle, `Check now` with the status line, and the install button
//! with the release notes when an update is available.
//!
//! The updater's state is the app's [`UpdatesStore`]'s (never the backend's directly); only
//! the toggle is the section's own: it writes the app's state file
//! (`"updates.auto_check"`, which the background checks read), never the user's
//! `keitora.toml`, so the app can't flip an older install's setting.

use crate::banners::update::{install_label, is_busy, status_line};
use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{div, px, Context, Entity, Render, Role, Subscription, TestSupportExt, Window};
use keitora_surfaces::updates::UpdateStatus;

use super::{flip_switch, labeled_row, line, panel, section, section_title, switch, Stops};
use crate::a11y::A11yFlagsExt as _;
use crate::dialog::frame::{on, Button, Tone};
use crate::ids;
use crate::state_file::StateFile;
use crate::theme::{hsla, RailTheme};
use crate::updates::{self, UpdatesStore};

pub const TITLE: &str = "Updates";
pub const AUTO_CHECK: &str = "Automatically check for updates";
pub const CHECK_NOW: &str = "Check now";
pub const CHECKING: &str = "Checking…";

pub struct UpdatesSection {
    store: Entity<UpdatesStore>,
    state: StateFile,
    /// The toggle, as last saved (or read).
    auto_check: bool,
    stops: Stops,
    _sub: Subscription,
}

impl UpdatesSection {
    /// Over the app's store (`updates::init` must have run) and its state file.
    pub fn new(state: StateFile, cx: &mut Context<Self>) -> Self {
        let store = updates::store(cx);
        let sub = cx.observe(&store, |_, _, cx| cx.notify());
        UpdatesSection {
            store,
            auto_check: state.load_auto_check(),
            state,
            stops: Stops::default(),
            _sub: sub,
        }
    }

    /// The toggle: save the flipped value; a failed save keeps the old one and toasts.
    fn toggle(&mut self, cx: &mut Context<Self>) {
        let state = &self.state;
        flip_switch(&mut self.auto_check, |on| state.save_auto_check(on), cx);
    }
}

impl Render for UpdatesSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let me = cx.weak_entity();
        let store = self.store.clone();
        let s = store.read(cx).state();
        let unsupported = s.status == UpdateStatus::Unsupported;
        let busy = is_busy(s);
        let version = format!(
            "Keitora {}",
            if s.current_version.is_empty() {
                "…"
            } else {
                s.current_version.as_str()
            }
        );
        let toggle = switch(
            ids::SETTINGS_UPDATES_AUTO,
            AUTO_CHECK,
            self.auto_check,
            &mut self.stops,
            cx,
        )
        .disabled(unsupported)
        .on_click(on(&me, |s, cx| s.toggle(cx)));
        let store = store.downgrade();
        let check = Button::new(
            ids::SETTINGS_UPDATES_CHECK,
            if s.checking { CHECKING } else { CHECK_NOW },
            Tone::Ghost,
        )
        .busy(s.checking)
        .disabled(unsupported || busy)
        .focus(self.stops.of(ids::SETTINGS_UPDATES_CHECK, cx))
        .on_click(on(&store, |s, cx| s.check(cx)));
        let status = status_line(&s.status);
        let failed = matches!(s.status, UpdateStatus::Failed { .. });
        let install_focus = self.stops.of(ids::SETTINGS_UPDATES_INSTALL, cx);
        let available = match &s.status {
            UpdateStatus::Available { notes, .. } => Some(notes.clone()),
            _ => None,
        };
        let install = available.map(|notes| {
            let label = install_label(s);
            // Busy, it reads as React's disabled ghost button.
            let button = Button::new(
                ids::SETTINGS_UPDATES_INSTALL,
                label,
                if busy { Tone::Ghost } else { Tone::Primary },
            )
            .busy(busy)
            .focus(install_focus)
            .on_click(on(&store, |s, cx| s.install(cx)));
            let error = (s.error.as_ref())
                .filter(|_| !busy)
                .map(|e| line(format!("Update failed: {e}"), 11., t.urgent));
            let notes = (!notes.trim().is_empty()).then(|| {
                panel(&t)
                    .id(ids::SETTINGS_UPDATES_NOTES)
                    .py(px(8.))
                    .text_size(px(11.))
                    .text_color(hsla(t.tx2))
                    .whitespace_normal()
                    .child(notes.clone())
                    .test_text(notes)
                    .test_support()
            });
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().flex().child(button))
                .children(error)
                .children(notes)
        });
        section(ids::SETTINGS_UPDATES)
            .child(section_title(ids::SETTINGS_UPDATES, TITLE, &t))
            .child(line(version, 12., t.tx1))
            .child(labeled_row(AUTO_CHECK, toggle, &t))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(check)
                    // The check's progress and result, spoken as they change.
                    .child(
                        div()
                            .id(ids::SETTINGS_UPDATES_STATUS)
                            .role(Role::Status)
                            .aria_label(status.clone())
                            .child(line(status, 11., if failed { t.urgent } else { t.tx3 }))
                            .a11y_live()
                            .test_support(),
                    ),
            )
            .children(install)
            .test_support()
    }
}
