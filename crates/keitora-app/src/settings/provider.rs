//! One provider's group in the drawer (`ProviderSettingsGroup.tsx`): the not-found hint,
//! the user-level and project-level paths (the project one read-only without a committed
//! `keitora.toml`), the dispatch ritual (the editor while the provider is available), the
//! autonomy toggle with its warning, and the warning when the project's file forces
//! autonomy. Then the shared restart prompt an autonomy toggle raises.

use crate::settings::dispatch::steps::steps_summary;
use crate::settings::form::rules::{
    not_found_copy, project_forces_copy, provider_group_state, PROVIDER_COPY,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, Context, Entity, Render, Role, SharedString, Subscription, TestSupportExt, Window,
};
use keitora_surfaces::providers::cli_title;
use keitora_surfaces::CliKind;

use super::form::SettingsForm;
use super::{
    field, field_label, labeled, labeled_row, note, panel, section, section_title, warn, Stops,
};
use crate::dialog::frame::{on, Button, Tone};
use crate::ids;
use crate::theme::{hsla, RailTheme};

pub const RESTART_PROMPT: &str = "New sessions use this setting automatically. To apply it to sessions that are already running, restart the daemon — running agents are interrupted mid-turn and resume with the new setting (their transcript is kept).";

pub struct ProviderGroup {
    cli: CliKind,
    form: Entity<SettingsForm>,
    stops: Stops,
    _sub: Subscription,
}

impl ProviderGroup {
    pub fn new(cli: CliKind, form: &Entity<SettingsForm>, cx: &mut Context<Self>) -> Self {
        ProviderGroup {
            cli,
            form: form.clone(),
            stops: Stops::default(),
            _sub: cx.observe(form, |_, _, cx| cx.notify()),
        }
    }
}

impl Render for ProviderGroup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let cli = self.cli;
        let form = self.form.downgrade();
        let f = self.form.read(cx);
        let Some(s) = f.snapshot() else {
            return div().into_any_element();
        };
        let title = cli_title(cli);
        let copy = PROVIDER_COPY.get(cli);
        let st = provider_group_state(
            cli,
            *s.user.available.get(cli),
            s.project.has_committed_file,
        );
        let fields = f.providers.get(cli);
        let enabled = fields.autonomy;
        let user_label = SharedString::from(format!("{title} path (user default)"));
        let user_path = labeled(
            user_label.clone(),
            div()
                .id(ids::settings_user_path(cli.as_str()))
                .child(field(&fields.user_path, &t).aria_label(user_label))
                .test_support(),
            &t,
        );
        let proj_label = SharedString::from(format!("{title} path (project override)"));
        let proj_input = field(&fields.proj_path, &t)
            .aria_label(proj_label.clone())
            .disabled(st.project_path_disabled)
            .when(st.project_path_disabled, |i| {
                i.bg(hsla(t.bg2)).text_color(hsla(t.tx3))
            });
        let proj_path = labeled(
            proj_label,
            div()
                .id(ids::settings_proj_path(cli.as_str()))
                .child(proj_input)
                .test_support(),
            &t,
        )
        .when(st.show_commit_note, |d| {
            d.child(note(
                format!(
                    "A project-level {title} override requires a committed keitora.toml. Commit a file below, or set the user-level default above."
                ),
                &t,
            ))
        });
        let ritual = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(field_label("Dispatch ritual", &t))
            .child(if st.show_editor {
                fields.steps.clone().into_any_element()
            } else {
                let n = fields.steps.read(cx).len();
                note(steps_summary(n), &t).into_any_element()
            });
        let autonomy_id = ids::settings_autonomy(cli.as_str());
        // A switch named by its row's label; its on/off is its state, not its name.
        let toggle = labeled_row(
            copy.autonomy_label,
            Button::new(
                autonomy_id.clone(),
                if enabled { "Enabled" } else { "Disabled" },
                if enabled { Tone::Primary } else { Tone::Ghost },
            )
            .bold(false)
            .a11y(Role::Switch, copy.autonomy_label)
            .toggled(enabled)
            .focus(self.stops.of(autonomy_id, cx))
            .disabled(st.autonomy_disabled)
            .on_click(on(&form, move |f, cx| f.toggle_autonomy(cli, cx))),
            &t,
        );
        let launches = format!("Launches {title} with {}, {}", copy.flag, copy.warning);
        let forced = s.project.providers.get(cli).autonomy.then(|| {
            warn(
                format!(
                    "This project's keitora.toml {}, so its sessions launch with the flag regardless of the toggle above.",
                    project_forces_copy(cli)
                ),
                t.busy,
            )
        });
        section(ids::settings_provider(cli.as_str()))
            .child(section_title(
                &ids::settings_provider(cli.as_str()),
                title,
                &t,
            ))
            .when(st.show_not_found, |d| {
                d.child(note(not_found_copy(cli), &t))
            })
            .child(user_path)
            .child(proj_path)
            .child(ritual)
            .child(toggle)
            .child(warn(launches, t.tx3))
            .children(forced)
            .test_support()
            .into_any_element()
    }
}

/// The shared restart prompt (every autonomy toggle raises the same one: one daemon
/// restart applies them all to the running sessions).
pub struct RestartPrompt {
    form: Entity<SettingsForm>,
    stops: Stops,
    _sub: Subscription,
}

impl RestartPrompt {
    pub fn new(form: &Entity<SettingsForm>, cx: &mut Context<Self>) -> Self {
        RestartPrompt {
            form: form.clone(),
            stops: Stops::default(),
            _sub: cx.observe(form, |_, _, cx| cx.notify()),
        }
    }
}

impl Render for RestartPrompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        if !self.form.read(cx).restart_prompt {
            return div().into_any_element();
        }
        let form = self.form.downgrade();
        panel(&t)
            .id(ids::SETTINGS_RESTART_PROMPT)
            .flex()
            .flex_col()
            .gap(px(8.))
            .py(px(10.))
            .child(warn(RESTART_PROMPT, t.busy))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        Button::new(ids::SETTINGS_RESTART, "Restart daemon", Tone::Primary)
                            .focus(self.stops.of(ids::SETTINGS_RESTART, cx))
                            .on_click(on(&form, |f, cx| f.restart(cx))),
                    )
                    .child(
                        Button::new(ids::SETTINGS_RESTART_LATER, "Later", Tone::Ghost)
                            .focus(self.stops.of(ids::SETTINGS_RESTART_LATER, cx))
                            .on_click(on(&form, |f, cx| f.dismiss_restart(cx))),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}
