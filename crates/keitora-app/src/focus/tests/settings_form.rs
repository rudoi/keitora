//! The settings drawer's form sections in the shell: Project, User, the provider groups,
//! the shared restart prompt and the dispatch-step editor. Seeded from the mock, edited by
//! typing and clicking, saved (the recorded actions carry the payloads), and re-seeded
//! when the active project changes under the drawer.

use crate::settings::form::rules::POS_INT_TOAST;
use keitora_demo::ActionKind;
use keitora_surfaces::diff::DiffBase;
use keitora_surfaces::providers::ByCli;
use keitora_surfaces::settings::{ProjectProviderSave, ProjectSettingsSave};
use keitora_surfaces::CliKind;
use keitora_surfaces::SettingsSection;

use super::*;
use crate::settings::dispatch::DispatchEditor;
use crate::settings::form::{
    SettingsForm, COMMITTED, PROJECT_EDITS_DISCARDED, PROJECT_SAVED, RESTARTING, USER_SAVED,
};
use crate::settings::project::DIR_WARNING;

/// The drawer open at General in a tall window: every field can be clicked as is.
fn open_tall(cx: &mut TestAppContext) -> Rig {
    let r = super::settings::open_tall(cx, StateFile::memory());
    r.activate(cx);
    r.open_settings(cx, SettingsSection::General);
    r.settle(cx);
    r
}

impl Rig {
    fn form(&self, cx: &mut TestAppContext) -> Entity<SettingsForm> {
        let d = self.drawer(cx).expect("the drawer is open");
        cx.read(|cx| d.read(cx).form().clone())
    }

    fn editor(&self, cx: &mut TestAppContext, cli: CliKind) -> Entity<DispatchEditor> {
        let f = self.form(cx);
        cx.read(|cx| f.read(cx).providers.get(cli).steps.clone())
    }

    fn dispatch_steps(&self, cx: &mut TestAppContext, cli: CliKind) -> Vec<String> {
        let e = self.editor(cx, cli);
        cx.read(|cx| e.read(cx).steps())
    }

    fn row_ids(&self, cx: &mut TestAppContext, cli: CliKind) -> Vec<u64> {
        let e = self.editor(cx, cli);
        cx.read(|cx| e.read(cx).row_ids())
    }

    /// Replace the text of the field under `id` (a click focuses it).
    fn fill(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>, text: &str) {
        self.click(cx, id);
        self.press(cx, &chord("a"));
        self.press(cx, "backspace");
        let text = text.to_string();
        self.act(cx, move |w, cx| w.input(&text, cx));
    }

    fn has_text(&self, cx: &mut TestAppContext, want: &str) -> bool {
        self.texts(cx).iter().any(|t| t == want)
    }

    fn saves(&self) -> Vec<ProjectSettingsSave> {
        self.actions()
            .into_iter()
            .filter_map(|a| match a {
                Action::SaveProjectSettings { save } => Some(save),
                _ => None,
            })
            .collect()
    }
}

fn v(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// The open seeds Project, User and every provider from the mock's world.
#[gpui::test]
fn the_form_seeds_from_the_snapshot(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    for want in [
        "Project · my-game",
        "Name (read-only)",
        "Task DB path (read-only)",
        "Re-discover worktrees",
        "Save project",
        "Update project file",
        "User",
        "Default CLI",
        "Save user",
        "Registered projects",
        "Add project…",
        "Claude",
        "Codex",
        "Antigravity",
        "Antigravity not found — install it, then reopen Settings.",
        "Claude path (user default)",
        "Codex path (project override)",
        "Skip permission prompts",
        "Using Keitora's built-in dispatch prompt.",
    ] {
        assert!(r.has_text(cx, want), "{want} in {:?}", r.texts(cx));
    }
    let form = r.form(cx);
    cx.read(|cx| {
        let f = form.read(cx);
        assert_eq!(f.project.archive_days.read(cx).value().as_ref(), "30");
        assert_eq!(f.project.log_days.read(cx).value().as_ref(), "90");
        assert_eq!(f.user.default_cli, CliKind::Claude);
        assert!(!f.project_edited(cx));
    });
    assert_eq!(
        r.dispatch_steps(cx, CliKind::Claude),
        v(&["/clear", "/workflow #{task_number}"])
    );
    // The section order is React's: Project, Appearance, User, the providers, Health.
    let top =
        |r: &Rig, cx: &mut TestAppContext, id: gpui::SharedString| r.bounds_of(cx, id).origin.y;
    let order = [
        ids::SETTINGS_PROJECT.into(),
        ids::SETTINGS_APPEARANCE.into(),
        ids::SETTINGS_USER.into(),
        ids::settings_provider("claude"),
        ids::settings_provider("codex"),
        ids::settings_provider("antigravity"),
        ids::SETTINGS_HEALTH.into(),
    ];
    let ys: Vec<_> = order.into_iter().map(|id| top(&r, cx, id)).collect();
    assert!(ys.windows(2).all(|w| w[0] < w[1]), "{ys:?}");
    // Antigravity is not available: its group shows the summary, not the editor.
    assert!(!r.exists(cx, ids::settings_step_add("antigravity")));
    assert!(r.exists(cx, ids::settings_step_add("codex")));
}

/// Save project sends the whole form (paths and steps trimmed, blanks dropped, a blank
/// directory cleared, the diff base built) and toasts; the directory's warning shows
/// while it differs from the saved one.
#[gpui::test]
fn save_project_sends_the_trimmed_form(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    r.mock.clear_log();
    r.fill(cx, ids::SETTINGS_WORKTREES_DIR, "  D:/scratch/wt ");
    assert!(r.has_text(cx, DIR_WARNING));
    r.fill(cx, ids::SETTINGS_ARCHIVE_DAYS, " 7 ");
    r.fill(cx, ids::SETTINGS_LOG_DAYS, "14");
    // Diff base: Ref tip… with its text.
    r.click(cx, ids::SETTINGS_DIFF_KIND);
    r.press(cx, "down");
    r.press(cx, "down");
    r.press(cx, "enter");
    assert!(r.exists(cx, ids::SETTINGS_DIFF_TEXT));
    r.fill(cx, ids::SETTINGS_DIFF_TEXT, " origin/release-5.2 ");
    r.fill(cx, ids::settings_proj_path("codex"), " /p/codex ");
    // Claude: a blank line and a padded one.
    r.click(cx, ids::settings_step_add("claude"));
    r.click(cx, ids::settings_step_add("claude"));
    let rows = r.row_ids(cx, CliKind::Claude);
    r.fill(
        cx,
        ids::settings_step("claude", &rows[3].to_string()),
        "  /go  ",
    );
    r.click(cx, ids::SETTINGS_SAVE_PROJECT);
    assert_eq!(
        r.saves(),
        [ProjectSettingsSave {
            archive_days: 7,
            log_retention_days: 14,
            worktrees_dir: Some("D:/scratch/wt".into()),
            providers: ByCli {
                claude: ProjectProviderSave {
                    path: None,
                    dispatch_steps: v(&["/clear", "/workflow #{task_number}", "/go"]),
                },
                codex: ProjectProviderSave {
                    path: Some("/p/codex".into()),
                    dispatch_steps: vec![],
                },
                antigravity: ProjectProviderSave::default(),
            },
            diff_base: Some(DiffBase::Ref {
                name: "origin/release-5.2".into()
            }),
        }]
    );
    assert_eq!(
        r.notice(cx).map(|t| t.body),
        Some(PROJECT_SAVED.to_string())
    );
    // The save re-seeded the section from what was stored: the warning is gone, the
    // editor holds the trimmed steps (new rows), and nothing reads as edited.
    assert!(!r.has_text(cx, DIR_WARNING));
    assert_eq!(
        r.dispatch_steps(cx, CliKind::Claude),
        v(&["/clear", "/workflow #{task_number}", "/go"])
    );
    let form = r.form(cx);
    assert!(!cx.read(|cx| form.read(cx).project_edited(cx)));
}

/// Days that aren't whole numbers ≥ 1 toast and save nothing.
#[gpui::test]
fn invalid_days_toast_and_save_nothing(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    r.mock.clear_log();
    for bad in ["1.5", "0", ""] {
        r.fill(cx, ids::SETTINGS_ARCHIVE_DAYS, bad);
        r.click(cx, ids::SETTINGS_SAVE_PROJECT);
        assert!(r.saves().is_empty(), "{bad:?}");
        assert_eq!(
            r.notice(cx).map(|t| t.body),
            Some(POS_INT_TOAST.to_string()),
            "{bad:?}"
        );
    }
}

/// Save user sends every provider's trimmed path and the default CLI; an unavailable
/// provider's button is disabled.
#[gpui::test]
fn save_user_sends_the_paths_and_the_default_cli(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    r.mock.clear_log();
    let form = r.form(cx);
    // Antigravity isn't installed: its button takes no click.
    r.click(cx, ids::settings_default_cli("antigravity"));
    assert_eq!(
        cx.read(|cx| form.read(cx).user.default_cli),
        CliKind::Claude
    );
    r.click(cx, ids::settings_default_cli("codex"));
    assert_eq!(cx.read(|cx| form.read(cx).user.default_cli), CliKind::Codex);
    r.fill(cx, ids::settings_user_path("codex"), " /u/codex ");
    r.click(cx, ids::SETTINGS_SAVE_USER);
    let saved: Vec<_> = r
        .actions()
        .into_iter()
        .filter_map(|a| match a {
            Action::SaveUserSettings { save } => Some(save),
            _ => None,
        })
        .collect();
    assert_eq!(saved.len(), 1);
    assert_eq!(
        saved[0].providers,
        ByCli {
            claude: None,
            codex: Some("/u/codex".into()),
            antigravity: None,
        }
    );
    assert_eq!(saved[0].default_cli, CliKind::Codex);
    assert_eq!(r.notice(cx).map(|t| t.body), Some(USER_SAVED.to_string()));
    // Re-seeded from the store: the trimmed path, Codex still pressed.
    cx.read(|cx| {
        let f = form.read(cx);
        assert_eq!(
            f.providers.codex.user_path.read(cx).value().as_ref(),
            "/u/codex"
        );
        assert_eq!(f.user.default_cli, CliKind::Codex);
    });
}

/// A save in one section keeps the other's unsaved edits.
#[gpui::test]
fn a_save_reseeds_only_its_own_section(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    r.fill(cx, ids::SETTINGS_ARCHIVE_DAYS, "12");
    r.click(cx, ids::SETTINGS_SAVE_USER);
    let form = r.form(cx);
    assert_eq!(
        cx.read(|cx| form
            .read(cx)
            .project
            .archive_days
            .read(cx)
            .value()
            .to_string()),
        "12"
    );
    assert!(cx.read(|cx| form.read(cx).project_edited(cx)));
}

/// The commit box: `Update project file` for a committed project; it commits and toasts.
#[gpui::test]
fn commit_writes_the_project_file(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    r.mock.clear_log();
    r.click(cx, ids::SETTINGS_COMMIT);
    assert_eq!(r.actions(), [Action::CommitSettingsToProject]);
    assert_eq!(r.notice(cx).map(|t| t.body), Some(COMMITTED.to_string()));
}

/// Remove asks Confirm / Cancel in place; Confirm removes and the list follows, and the
/// rail forgets the removed project's open group. The active project's Remove is
/// disabled.
#[gpui::test]
fn remove_asks_in_place_then_removes(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    r.model.update(cx, |m, cx| m.toggle_group("proj", cx));
    let expanded = |cx: &mut TestAppContext| {
        cx.read(|cx| r.model.read(cx).store().ui.expanded.contains("proj"))
    };
    assert!(expanded(cx));
    r.mock.clear_log();
    r.click(cx, ids::settings_remove("my-game"));
    assert!(
        !r.exists(cx, ids::settings_remove_confirm("my-game")),
        "the active project can't be removed"
    );
    r.click(cx, ids::settings_remove("proj"));
    assert!(r.exists(cx, ids::settings_remove_confirm("proj")));
    r.click(cx, ids::settings_remove_cancel("proj"));
    assert!(!r.exists(cx, ids::settings_remove_confirm("proj")));
    assert!(r.actions().is_empty());
    r.click(cx, ids::settings_remove("proj"));
    r.click(cx, ids::settings_remove_confirm("proj"));
    assert_eq!(r.actions(), [Action::RemoveProject { key: "proj".into() }]);
    assert_eq!(
        r.notice(cx).map(|t| t.body),
        Some("Removed proj from the registry.".to_string())
    );
    assert!(!r.exists(cx, ids::settings_remove("proj")));
    assert!(r.exists(cx, ids::settings_remove("other-proj")));
    assert!(!expanded(cx), "no stale open group is left");
}

/// An autonomy toggle persists at once and raises the shared prompt while the stored value
/// differs from the seeded one; its Restart daemon is the rail's restart.
#[gpui::test]
fn autonomy_raises_the_restart_prompt_and_restarts(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    r.mock.clear_log();
    let toggle = ids::settings_autonomy("claude");
    r.click(cx, toggle.clone());
    assert_eq!(
        r.actions(),
        [Action::SetSkipPermissions {
            cli: CliKind::Claude,
            enabled: true
        }]
    );
    assert!(r.has_text(cx, "Enabled"));
    assert!(r.exists(cx, ids::SETTINGS_RESTART_PROMPT));
    // Back to the seeded value: no restart needed.
    r.click(cx, toggle.clone());
    assert!(!r.exists(cx, ids::SETTINGS_RESTART_PROMPT));
    // Later hides it.
    r.click(cx, toggle.clone());
    r.click(cx, ids::SETTINGS_RESTART_LATER);
    assert!(!r.exists(cx, ids::SETTINGS_RESTART_PROMPT));
    // Antigravity isn't installed: its toggle takes no click.
    r.mock.clear_log();
    r.click(cx, ids::settings_autonomy("antigravity"));
    assert!(r.actions().is_empty());
    // Restart daemon: the rail's restart, no confirm.
    r.click(cx, toggle.clone());
    r.click(cx, toggle);
    r.click(cx, ids::settings_autonomy("codex"));
    assert!(r.exists(cx, ids::SETTINGS_RESTART_PROMPT));
    r.mock.clear_log();
    r.click(cx, ids::SETTINGS_RESTART);
    assert!(!r.exists(cx, ids::CONFIRM_OK), "the prompt is the question");
    assert_eq!(r.actions(), [Action::DaemonRestart]);
    assert_eq!(r.notice(cx).map(|t| t.body), Some(RESTARTING.to_string()));
    assert!(!r.exists(cx, ids::SETTINGS_RESTART_PROMPT));
}

impl Rig {
    fn prompting(&self, cx: &mut TestAppContext) -> bool {
        self.exists(cx, ids::SETTINGS_RESTART_PROMPT)
    }
}

/// The prompt follows every provider, not just the last one toggled: it stays while any
/// autonomy differs from what the drawer opened with.
#[gpui::test]
fn the_restart_prompt_stays_while_any_autonomy_differs(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    r.click(cx, ids::settings_autonomy("claude"));
    r.click(cx, ids::settings_autonomy("codex"));
    assert!(r.prompting(cx));
    // Codex back to its value: Claude still differs.
    r.click(cx, ids::settings_autonomy("codex"));
    assert!(r.prompting(cx), "Claude still needs the restart");
    r.click(cx, ids::settings_autonomy("claude"));
    assert!(!r.prompting(cx), "both back to what the sessions run with");
}

/// A second click while the first set is in flight is ignored: one set, one flip.
#[gpui::test]
fn a_double_click_on_autonomy_sets_once(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    r.mock.clear_log();
    r.mock
        .delay(ActionKind::SetSkipPermissions, Duration::from_secs(1));
    let toggle = ids::settings_autonomy("claude");
    r.click(cx, toggle.clone());
    r.click(cx, toggle.clone());
    assert_eq!(
        r.actions(),
        [Action::SetSkipPermissions {
            cli: CliKind::Claude,
            enabled: true
        }]
    );
    r.timer.advance(Duration::from_secs(1));
    r.settle(cx);
    let form = r.form(cx);
    assert!(cx.read(|cx| form.read(cx).providers.claude.autonomy));
    assert!(r.prompting(cx));
    // Settled: the next click goes through.
    r.mock.clear_delay(ActionKind::SetSkipPermissions);
    r.mock.clear_log();
    r.click(cx, toggle);
    assert_eq!(
        r.actions(),
        [Action::SetSkipPermissions {
            cli: CliKind::Claude,
            enabled: false
        }]
    );
    assert!(!r.prompting(cx));
}

/// A re-seed (Save user, a remove) keeps the prompt: the sessions still run with what the
/// drawer opened with, whatever the snapshot now says. Later clears it; a fresh open
/// starts without it.
#[gpui::test]
fn a_reseed_keeps_the_restart_prompt(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    r.click(cx, ids::settings_autonomy("claude"));
    assert!(r.prompting(cx));
    r.click(cx, ids::SETTINGS_SAVE_USER);
    r.settle(cx);
    assert_eq!(r.notice(cx).map(|t| t.body), Some(USER_SAVED.to_string()));
    assert!(r.prompting(cx), "Save user keeps the prompt");
    r.click(cx, ids::settings_remove("proj"));
    r.click(cx, ids::settings_remove_confirm("proj"));
    r.settle(cx);
    assert!(r.prompting(cx), "a remove keeps the prompt");
    // The snapshot now says Claude is on; back off is back to what the sessions run with.
    r.click(cx, ids::settings_autonomy("claude"));
    assert!(!r.prompting(cx));
    r.click(cx, ids::settings_autonomy("claude"));
    r.click(cx, ids::SETTINGS_RESTART_LATER);
    assert!(!r.prompting(cx));
    // A fresh open: the persisted value is the new baseline.
    r.press(cx, "escape");
    assert!(!r.drawer_open(cx));
    r.open_settings(cx, SettingsSection::General);
    r.settle(cx);
    assert!(!r.prompting(cx));
    r.click(cx, ids::settings_autonomy("claude"));
    assert!(r.prompting(cx), "off differs from the reopened baseline");
}

/// The active project changing under the open drawer re-seeds the Project section; edits
/// there are discarded with a toast. The User section keeps its edits.
#[gpui::test]
fn a_project_switch_reseeds_the_project_section(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    let form = r.form(cx);
    // No edits: a quiet re-seed.
    r.model
        .update(cx, |v, cx| v.switch_project("shared-tools", false, cx));
    r.settle(cx);
    assert_eq!(
        cx.read(|cx| form.read(cx).seeded_key().map(str::to_string)),
        Some("shared-tools".into())
    );
    assert!(r.has_text(cx, "Project · shared-tools"));
    assert!(r.dispatch_steps(cx, CliKind::Claude).is_empty());
    assert_ne!(
        r.notice(cx).map(|t| t.body),
        Some(PROJECT_EDITS_DISCARDED.to_string())
    );
    // With edits (and a user edit, which stays).
    r.fill(cx, ids::SETTINGS_ARCHIVE_DAYS, "5");
    r.fill(cx, ids::settings_user_path("claude"), "/u/claude");
    r.model
        .update(cx, |v, cx| v.switch_project("my-game", false, cx));
    r.settle(cx);
    assert_eq!(
        r.notice(cx).map(|t| t.body),
        Some(PROJECT_EDITS_DISCARDED.to_string())
    );
    cx.read(|cx| {
        let f = form.read(cx);
        assert_eq!(f.seeded_key(), Some("my-game"));
        assert_eq!(f.project.archive_days.read(cx).value().as_ref(), "30");
        assert_eq!(
            f.providers.claude.user_path.read(cx).value().as_ref(),
            "/u/claude"
        );
    });
    assert_eq!(r.dispatch_steps(cx, CliKind::Claude).len(), 2);
}

/// The Active project select switches through the rail.
#[gpui::test]
fn the_active_project_select_switches(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    r.mock.clear_log();
    r.click(cx, ids::SETTINGS_ACTIVE_PROJECT);
    r.press(cx, "down");
    r.press(cx, "enter");
    assert!(r
        .actions()
        .iter()
        .any(|a| matches!(a, Action::SetActiveProject { key } if key != "my-game")));
    assert!(r.drawer_open(cx));
}

/// The editor: add, edit, remove; Alt+Up / Alt+Down move the focused row; a drag drops a
/// row in the place of the one it lands on.
#[gpui::test]
fn the_step_editor_adds_removes_and_moves(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    let cli = CliKind::Claude;
    r.click(cx, ids::settings_step_add("claude"));
    let rows = r.row_ids(cx, cli);
    assert_eq!(rows.len(), 3);
    let id = |n: u64| n.to_string();
    r.fill(cx, ids::settings_step("claude", &id(rows[2])), "/third");
    assert_eq!(
        r.dispatch_steps(cx, cli),
        v(&["/clear", "/workflow #{task_number}", "/third"])
    );
    // Alt+Up twice from the focused third row: it leads, keeping its id (and the keyboard).
    r.press(cx, "alt-up");
    r.press(cx, "alt-up");
    assert_eq!(
        r.dispatch_steps(cx, cli),
        v(&["/third", "/clear", "/workflow #{task_number}"])
    );
    assert_eq!(r.row_ids(cx, cli), [rows[2], rows[0], rows[1]]);
    r.press(cx, "alt-up");
    assert_eq!(r.row_ids(cx, cli)[0], rows[2], "the top row stays");
    r.press(cx, "alt-down");
    assert_eq!(r.row_ids(cx, cli), [rows[0], rows[2], rows[1]]);
    // A drag of the last row's grip onto the first row.
    r.act(cx, |w, cx| {
        w.drag_to(
            ids::settings_step_grip("claude", &id(rows[1])),
            ids::settings_step("claude", &id(rows[0])),
            cx,
        )
    });
    assert_eq!(r.row_ids(cx, cli), [rows[1], rows[0], rows[2]]);
    // Remove the middle one.
    r.click(cx, ids::settings_step_remove("claude", &id(rows[0])));
    assert_eq!(
        r.dispatch_steps(cx, cli),
        v(&["/workflow #{task_number}", "/third"])
    );
    // Everything removed: the built-in prompt.
    for row in r.row_ids(cx, cli) {
        r.click(cx, ids::settings_step_remove("claude", &id(row)));
    }
    assert!(r.dispatch_steps(cx, cli).is_empty());
    assert!(
        r.texts(cx)
            .iter()
            .filter(|t| *t == "Using Keitora's built-in dispatch prompt.")
            .count()
            >= 2
    );
}

/// A reseed from outside that equals what the editor holds keeps its rows; a different one
/// rebuilds them.
#[gpui::test]
fn the_editor_reseeds_only_on_an_outside_change(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    let editor = r.editor(cx, CliKind::Claude);
    let before = r.row_ids(cx, CliKind::Claude);
    r.act(cx, |w, cx| {
        editor.update(cx, |e, cx| {
            e.reseed(&v(&["/clear", "/workflow #{task_number}"]), w, cx)
        })
    });
    assert_eq!(r.row_ids(cx, CliKind::Claude), before);
    r.act(cx, |w, cx| {
        editor.update(cx, |e, cx| e.reseed(&v(&["/a"]), w, cx))
    });
    assert_eq!(r.dispatch_steps(cx, CliKind::Claude), v(&["/a"]));
    assert!(!before.contains(&r.row_ids(cx, CliKind::Claude)[0]));
}

/// Re-discover worktrees opens the worktree picker over the drawer; Add project… opens the
/// add-project dialog. Neither closes the drawer.
#[gpui::test]
fn rediscover_and_add_project_open_their_dialogs(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    r.click(cx, ids::SETTINGS_REDISCOVER);
    r.settle(cx);
    assert!(r.exists(cx, ids::PICKER), "the picker is up");
    assert!(r.drawer_open(cx));
    r.press(cx, "escape");
    r.settle(cx);
    assert!(!r.exists(cx, ids::PICKER));
    assert!(r.drawer_open(cx), "Escape closed the picker only");
    r.click(cx, ids::SETTINGS_ADD_PROJECT);
    r.settle(cx);
    assert!(r.exists(cx, ids::ADD_PROJECT_CHOOSE));
    assert!(r.drawer_open(cx));
}

/// Escape typed in a drawer field closes the drawer (inputs never keep it).
#[gpui::test]
fn escape_in_a_field_closes_the_drawer(cx: &mut TestAppContext) {
    let r = open_tall(cx);
    r.click(cx, ids::SETTINGS_ARCHIVE_DAYS);
    assert!(r.drawer_has_keyboard(cx));
    r.press(cx, "escape");
    assert!(!r.drawer_open(cx));
}
