//! The drawer's User section (`SettingsDrawer.tsx`): the default CLI buttons (an
//! unavailable one disabled, the selected one pressed even then), `Save user`, the Active
//! project select, the registered projects with an inline Remove confirm (never on the
//! active one), and `Add project…`.

use crate::settings::form::rules::{default_cli_buttons, default_cli_unavailable_title};
use gpui_kit::base::TestTextExt;
use gpui_kit::component::select::Select;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, App, Context, Entity, FontWeight, Render, Role, Subscription, TestSupportExt,
    WeakEntity, Window,
};
use keitora_surfaces::providers::cli_title;
use keitora_surfaces::rules;
use keitora_surfaces::settings::SettingsUserProject;

use super::form::SettingsForm;
use super::{
    field_label, field_look, labeled, labeled_row, note, panel, section, section_title, Stops,
};
use crate::dialog::frame::{on, on_in, Button, Size, Tone, CHIP_RADIUS};
use crate::ids;
use crate::theme::{hsla, RailTheme};

pub const DEFAULT_CLI_NOTE: &str =
    "Which CLI a worktree launches when it has no explicit CLI of its own.";

pub struct UserSection {
    form: Entity<SettingsForm>,
    stops: Stops,
    _sub: Subscription,
}

impl UserSection {
    pub fn new(form: &Entity<SettingsForm>, cx: &mut Context<Self>) -> Self {
        UserSection {
            form: form.clone(),
            stops: Stops::default(),
            _sub: cx.observe(form, |_, _, cx| cx.notify()),
        }
    }
}

/// One registered project: its name (and the `active` chip), its root, and Remove or the
/// Confirm / Cancel it asks.
fn project_row(
    p: &SettingsUserProject,
    active: Option<&str>,
    confirming: bool,
    form: &WeakEntity<SettingsForm>,
    stops: &mut Stops,
    t: &RailTheme,
    cx: &App,
) -> impl IntoElement {
    let name = p.name.clone();
    let actions = if confirming {
        let (confirm, cancel) = (name.clone(), name.clone());
        let (confirm_id, cancel_id) = (
            ids::settings_remove_confirm(&confirm),
            ids::settings_remove_cancel(&cancel),
        );
        div()
            .flex()
            .flex_none()
            .gap(px(6.))
            .child(
                Button::new(confirm_id.clone(), "Confirm", Tone::Ghost)
                    .a11y(Role::Button, format!("Confirm removing {name}"))
                    .focus(stops.of(confirm_id, cx))
                    .on_click(on_in(form, move |f, w, cx| {
                        f.remove(confirm.clone(), w, cx)
                    })),
            )
            .child(
                Button::new(cancel_id.clone(), "Cancel", Tone::Ghost)
                    .focus(stops.of(cancel_id, cx))
                    .on_click(on(form, |f, cx| f.ask_remove(None, cx))),
            )
            .into_any_element()
    } else {
        let ask = name.clone();
        let id = ids::settings_remove(&name);
        let refusal = rules::remove_project_refusal(&name, active);
        Button::new(id.clone(), "Remove", Tone::Ghost)
            .a11y(Role::Button, format!("Remove {name}"))
            .focus(stops.of(id, cx))
            .disabled(refusal.is_some())
            .title(refusal.unwrap_or_else(|| "Remove from registry".to_string()))
            .on_click(on(form, move |f, cx| f.ask_remove(Some(ask.clone()), cx)))
            .into_any_element()
    };
    let chip = p.active.then(|| {
        div()
            .rounded(px(CHIP_RADIUS))
            .bg(hsla(t.accent_dim))
            .px(px(6.))
            .py(px(2.))
            .text_size(px(9.5))
            .text_color(hsla(t.accent_text))
            .child("ACTIVE")
            .test_text("active")
    });
    panel(t)
        .flex()
        .items_center()
        .gap(px(8.))
        .py(px(8.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.5))
                        .text_color(hsla(t.tx1))
                        .child(div().child(name.clone()).test_text(name))
                        .children(chip),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(10.5))
                        .text_color(hsla(t.tx3))
                        .child(p.root.clone())
                        .test_text(p.root.clone()),
                ),
        )
        .child(actions)
}

impl Render for UserSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let form = self.form.downgrade();
        let f = self.form.read(cx);
        let Some(s) = f.snapshot() else {
            return div().into_any_element();
        };
        let buttons: Vec<_> = default_cli_buttons(&s.user.available, f.user.default_cli)
            .into_iter()
            .map(|b| {
                let cli = b.cli;
                let id = ids::settings_default_cli(cli.as_str());
                let button = Button::new(
                    id.clone(),
                    cli_title(cli),
                    if b.pressed {
                        Tone::Primary
                    } else {
                        Tone::Ghost
                    },
                )
                .bold(false)
                // React's `aria-pressed` toggle buttons.
                .toggled(b.pressed)
                .focus(self.stops.of(id, cx))
                .disabled(b.disabled)
                .on_click(on(&form, move |f, cx| f.set_default_cli(cli, cx)));
                if b.disabled {
                    button.title(default_cli_unavailable_title(cli))
                } else {
                    button
                }
            })
            .collect();
        // React's `role="group" aria-label="Default CLI"`.
        let default_cli = labeled_row(
            "Default CLI",
            div()
                .id(ids::SETTINGS_DEFAULT_CLI)
                .role(Role::Group)
                .aria_label("Default CLI")
                .flex()
                .gap(px(6.))
                .children(buttons)
                .test_support(),
            &t,
        );
        let saving = f.user.saving;
        let save = div().flex().justify_end().child(
            Button::new(
                ids::SETTINGS_SAVE_USER,
                if saving { "Saving…" } else { "Save user" },
                Tone::Primary,
            )
            .disabled(saving)
            .focus(self.stops.of(ids::SETTINGS_SAVE_USER, cx))
            .on_click(on_in(&form, SettingsForm::save_user)),
        );
        let active = labeled(
            "Active project",
            div()
                .id(ids::SETTINGS_ACTIVE_PROJECT)
                .child(field_look(
                    Select::new(&f.user.active)
                        .placeholder("(none)")
                        .accessibility_label("Active project"),
                    &t,
                ))
                .test_support(),
            &t,
        )
        .mt(px(8.));
        let rows: Vec<_> = s
            .user
            .projects
            .iter()
            .map(|p| {
                let confirming = f.user.confirm_remove.as_deref() == Some(p.name.as_str());
                let active = s.user.active.as_deref();
                project_row(p, active, confirming, &form, &mut self.stops, &t, cx)
                    .into_any_element()
            })
            .collect();
        let registered = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(field_label("Registered projects", &t))
            .child(div().flex().flex_col().gap(px(4.)).children(rows))
            .child(
                Button::new(ids::SETTINGS_ADD_PROJECT, "Add project…", Tone::Ghost)
                    .size(Size::Wide)
                    .focus(self.stops.of(ids::SETTINGS_ADD_PROJECT, cx))
                    .on_click(on(&form, |f, cx| f.add_project(cx))),
            );
        section(ids::SETTINGS_USER)
            .child(section_title(ids::SETTINGS_USER, "User", &t))
            .child(default_cli)
            .child(note(DEFAULT_CLI_NOTE, &t))
            .child(save)
            .child(active)
            .child(registered)
            .font_weight(FontWeight::NORMAL)
            .test_support()
            .into_any_element()
    }
}
