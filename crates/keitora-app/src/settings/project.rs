//! The drawer's Project section (`SettingsDrawer.tsx`): the active project's read-only
//! name, task DB path and worktrees, `Re-discover worktrees`, the worktrees directory (with
//! its warning while it differs from the saved one), archive and log retention days, the
//! project's diff base, `Save project`, and the commit-to-file box.

use crate::settings::form::rules::{pos_int, DiffBaseKind};
use gpui_kit::component::input::InputState;
use gpui_kit::component::select::Select;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, Context, Entity, Render, SharedString, Subscription, TestSupportExt, Window,
};

use super::form::SettingsForm;
use super::{
    field, field_look, labeled, note, panel, readonly, section, section_title, warn, Stops,
    DAYS_INVALID,
};
use crate::dialog::frame::{on_in, Button, Size, Tone};
use crate::ids;
use crate::theme::RailTheme;

pub const DIR_WARNING: &str = "Changing this re-points where Keitora resolves every tracked worktree — the current worktrees will immediately appear disconnected (their files stay under the old path).";
pub const DIFF_BASE_NOTE: &str = "What the diff view compares against. A per-worktree override (set from the diff header) wins over this.";
pub const COMMITTED_NOTE: &str = "Settings are stored in a keitora.toml in this project's root — they can be committed to the repo.";
pub const UNCOMMITTED_NOTE: &str = "Settings for this project are stored in your user config. Commit a keitora.toml to share them with the repo.";

pub struct ProjectSection {
    form: Entity<SettingsForm>,
    stops: Stops,
    _sub: Subscription,
}

impl ProjectSection {
    pub fn new(form: &Entity<SettingsForm>, cx: &mut Context<Self>) -> Self {
        ProjectSection {
            form: form.clone(),
            stops: Stops::default(),
            _sub: cx.observe(form, |_, _, cx| cx.notify()),
        }
    }
}

impl Render for ProjectSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let form = self.form.downgrade();
        let f = self.form.read(cx);
        let Some(s) = f.snapshot() else {
            return div().into_any_element();
        };
        let p = &s.project;
        let kind = f.diff_kind(cx);
        let takes_text = matches!(kind, DiffBaseKind::Ref | DiffBaseKind::ForkPoint);
        let (saving, committing) = (f.project.saving, f.project.committing);
        // A days field that isn't a whole number ≥ 1 says so (the save refuses it).
        let days_field = |state: &Entity<InputState>, name: &'static str| {
            let invalid = pos_int(&state.read(cx).value()).is_none();
            field(state, &t)
                .aria_label(name)
                .when(invalid, |i| i.aria_description(DAYS_INVALID))
        };
        let dir = labeled(
            "Worktrees directory",
            div()
                .id(ids::SETTINGS_WORKTREES_DIR)
                .child(field(&f.project.worktrees_dir, &t).aria_label("Worktrees directory"))
                .test_support(),
            &t,
        )
        .when(f.dir_changed(cx), |d| d.child(warn(DIR_WARNING, t.busy)));
        let days = div()
            .flex()
            .gap(px(12.))
            .child(
                labeled(
                    "Archive days",
                    div()
                        .id(ids::SETTINGS_ARCHIVE_DAYS)
                        .child(days_field(&f.project.archive_days, "Archive days"))
                        .test_support(),
                    &t,
                )
                .flex_1(),
            )
            .child(
                labeled(
                    "Log retention days",
                    div()
                        .id(ids::SETTINGS_LOG_DAYS)
                        .child(days_field(&f.project.log_days, "Log retention days"))
                        .test_support(),
                    &t,
                )
                .flex_1(),
            );
        let base = labeled(
            "Diff base (default)",
            div()
                .flex()
                .gap(px(8.))
                .child(
                    div()
                        .id(ids::SETTINGS_DIFF_KIND)
                        .flex_1()
                        .min_w_0()
                        .child(field_look(
                            Select::new(&f.project.diff_kind)
                                .accessibility_label("Diff base (default)"),
                            &t,
                        ))
                        .test_support(),
                )
                .when(takes_text, |d| {
                    d.child(
                        div()
                            .id(ids::SETTINGS_DIFF_TEXT)
                            .flex_1()
                            .min_w_0()
                            .child(field(&f.project.diff_text, &t).aria_label(
                                if kind == DiffBaseKind::Ref {
                                    "Diff base ref"
                                } else {
                                    "Diff base fork point of"
                                },
                            ))
                            .test_support(),
                    )
                }),
            &t,
        )
        .child(note(DIFF_BASE_NOTE, &t));
        let save = div().flex().justify_end().child(
            Button::new(
                ids::SETTINGS_SAVE_PROJECT,
                if saving { "Saving…" } else { "Save project" },
                Tone::Primary,
            )
            .disabled(saving)
            .focus(self.stops.of(ids::SETTINGS_SAVE_PROJECT, cx))
            .on_click(on_in(&form, SettingsForm::save_project)),
        );
        let commit_label = if committing {
            "Committing…"
        } else if p.has_committed_file {
            "Update project file"
        } else {
            "Commit to project file"
        };
        let commit = panel(&t)
            .flex()
            .flex_col()
            .gap(px(6.))
            .py(px(10.))
            .child(note(
                if p.has_committed_file {
                    COMMITTED_NOTE
                } else {
                    UNCOMMITTED_NOTE
                },
                &t,
            ))
            .child(
                div().flex().child(
                    Button::new(ids::SETTINGS_COMMIT, commit_label, Tone::Ghost)
                        .disabled(committing)
                        .focus(self.stops.of(ids::SETTINGS_COMMIT, cx))
                        .on_click(on_in(&form, SettingsForm::commit)),
                ),
            );
        let rediscover = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(note(
                "Scan this project's git worktrees and choose which to track.",
                &t,
            ))
            .child(
                Button::new(
                    ids::SETTINGS_REDISCOVER,
                    "Re-discover worktrees",
                    Tone::Ghost,
                )
                .size(Size::Wide)
                .focus(self.stops.of(ids::SETTINGS_REDISCOVER, cx))
                .on_click(on_in(&form, SettingsForm::rediscover)),
            );
        let title: SharedString = format!("Project · {}", p.name).into();
        section(ids::SETTINGS_PROJECT)
            .child(section_title(ids::SETTINGS_PROJECT, title, &t))
            .child(labeled(
                "Name (read-only)",
                readonly("name", "Name", p.name.clone(), &t),
                &t,
            ))
            .child(labeled(
                "Task DB path (read-only)",
                readonly("db", "Task DB path", p.db_path.clone(), &t),
                &t,
            ))
            .child(labeled(
                "Worktrees (read-only — managed from the rail)",
                readonly(
                    "worktrees",
                    "Worktrees (managed from the rail)",
                    f.worktrees_line().clone(),
                    &t,
                ),
                &t,
            ))
            .child(rediscover)
            .child(dir)
            .child(days)
            .child(base)
            .child(save)
            .child(commit)
            .test_support()
            .into_any_element()
    }
}
