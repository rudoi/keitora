//! The settings drawer's form rules: the per-provider form seed and save mapping
//! (`src/lib/settingsForm.ts`), the provider group's copy and state
//! (`src/components/ProviderSettingsGroup.tsx`) and the project section's diff base and
//! whole-number parsing (`src/components/SettingsDrawer.tsx`). The wire types it seeds from
//! and saves to are in `keitora_surfaces::settings`.

use keitora_surfaces::diff::DiffBase;
use keitora_surfaces::providers::{cli_title, ByCli};
use keitora_surfaces::types::{CliKind, CLI_KINDS};

use keitora_surfaces::settings::{ProjectProviderSave, SettingsSnapshot};

/// One provider's editable fields in the drawer.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ProviderForm {
    /// User-level path default (empty = none).
    pub user_path: String,
    /// Project-level path override (empty = none).
    pub proj_path: String,
    /// Project-level dispatch steps, as edited (untrimmed).
    pub steps: Vec<String>,
    /// User-level autonomy flag.
    pub autonomy: bool,
}

/// Every provider's form.
pub type ProviderForms = ByCli<ProviderForm>;

/// `forms` with only the project fields (`proj_path`, `steps`) seeded from `s`.
pub fn seed_project_forms(forms: &ProviderForms, s: &SettingsSnapshot) -> ProviderForms {
    ByCli::from_fn(|c| {
        let p = s.project.providers.get(c);
        ProviderForm {
            proj_path: p.path.clone().unwrap_or_default(),
            steps: p.dispatch_steps.clone(),
            ..forms.get(c).clone()
        }
    })
}

/// `forms` with only the user fields (`user_path`, `autonomy`) seeded from `s`.
pub fn seed_user_forms(forms: &ProviderForms, s: &SettingsSnapshot) -> ProviderForms {
    ByCli::from_fn(|c| {
        let u = s.user.providers.get(c);
        ProviderForm {
            user_path: u.path.clone().unwrap_or_default(),
            autonomy: u.autonomy,
            ..forms.get(c).clone()
        }
    })
}

/// Trimmed `v`, or `None` when it is blank (`nz`).
pub fn nz(v: &str) -> Option<String> {
    let t = v.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// The per-provider parts of the project and user saves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderSaves {
    pub project: ByCli<ProjectProviderSave>,
    pub user: ByCli<Option<String>>,
}

/// The per-provider payloads of the two saves: blank paths become `None`, steps are trimmed
/// and blank ones dropped.
pub fn build_provider_saves(forms: &ProviderForms) -> ProviderSaves {
    ProviderSaves {
        project: ByCli::from_fn(|c| {
            let f = forms.get(c);
            ProjectProviderSave {
                path: nz(&f.proj_path),
                dispatch_steps: f
                    .steps
                    .iter()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect(),
            }
        }),
        user: ByCli::from_fn(|c| nz(&forms.get(c).user_path)),
    }
}

/// One default-CLI button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefaultCliButton {
    pub cli: CliKind,
    pub disabled: bool,
    pub pressed: bool,
}

/// One button per provider: unavailable ones are shown but disabled, and the selected one
/// stays pressed even when unavailable.
pub fn default_cli_buttons(available: &ByCli<bool>, selected: CliKind) -> Vec<DefaultCliButton> {
    CLI_KINDS
        .into_iter()
        .map(|cli| DefaultCliButton {
            cli,
            disabled: !*available.get(cli),
            pressed: cli == selected,
        })
        .collect()
}

/// The title of an unavailable default-CLI button: `{Title} not found`.
pub fn default_cli_unavailable_title(cli: CliKind) -> String {
    format!("{} not found", cli_title(cli))
}

/// The project diff base select's options.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffBaseKind {
    Auto,
    Upstream,
    Ref,
    ForkPoint,
}

impl DiffBaseKind {
    /// Every option, in the select's order.
    pub const ALL: [DiffBaseKind; 4] = [
        DiffBaseKind::Auto,
        DiffBaseKind::Upstream,
        DiffBaseKind::Ref,
        DiffBaseKind::ForkPoint,
    ];

    /// The option's label.
    pub fn label(self) -> &'static str {
        match self {
            DiffBaseKind::Auto => "Auto (origin/main → main)",
            DiffBaseKind::Upstream => "Upstream (@{upstream})",
            DiffBaseKind::Ref => "Ref tip…",
            DiffBaseKind::ForkPoint => "Fork point of…",
        }
    }

    /// The text field's placeholder, for the kinds that take text.
    pub fn placeholder(self) -> Option<&'static str> {
        match self {
            DiffBaseKind::Ref => Some("origin/release-5.2"),
            DiffBaseKind::ForkPoint => Some("develop"),
            DiffBaseKind::Auto | DiffBaseKind::Upstream => None,
        }
    }
}

/// The select's kind and the text field for a saved base (`None` is Auto).
pub fn diff_base_seed(base: Option<&DiffBase>) -> (DiffBaseKind, String) {
    match base {
        None | Some(DiffBase::Auto) => (DiffBaseKind::Auto, String::new()),
        Some(DiffBase::Upstream) => (DiffBaseKind::Upstream, String::new()),
        Some(DiffBase::Ref { name }) => (DiffBaseKind::Ref, name.clone()),
        Some(DiffBase::ForkPoint { parent }) => (DiffBaseKind::ForkPoint, parent.clone()),
    }
}

/// The project's default base from the select and the text field (`buildDiffBase`). Always an
/// explicit base: a ref or fork point with blank text is Auto, so a save can override a
/// committed non-Auto base.
pub fn build_diff_base(kind: DiffBaseKind, text: &str) -> DiffBase {
    let t = text.trim();
    match kind {
        DiffBaseKind::Upstream => DiffBase::Upstream,
        DiffBaseKind::Ref if !t.is_empty() => DiffBase::Ref {
            name: t.to_string(),
        },
        DiffBaseKind::ForkPoint if !t.is_empty() => DiffBase::ForkPoint {
            parent: t.to_string(),
        },
        _ => DiffBase::Auto,
    }
}

/// The toast when archive days or log retention is not a whole number ≥ 1.
pub const POS_INT_TOAST: &str = "Archive days and log retention must be whole numbers ≥ 1.";

/// `s` as a whole number ≥ 1, else `None` (React's strict `Number(s.trim())` check: `1.5`,
/// `0`, blank and non-numbers are rejected; `1.0` and `1e2` are whole numbers).
pub fn pos_int(s: &str) -> Option<u32> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let n: f64 = t.parse().ok()?;
    (n.is_finite() && n.fract() == 0.0 && n >= 1.0 && n <= f64::from(u32::MAX)).then_some(n as u32)
}

/// One provider's strings in its settings group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderCopy {
    pub autonomy_label: &'static str,
    pub flag: &'static str,
    pub warning: &'static str,
    /// Overrides the derived project-forces copy.
    pub project_forces: Option<&'static str>,
    /// Overrides the derived not-found hint.
    pub not_found: Option<&'static str>,
}

/// Every provider's strings (`PROVIDER_COPY`).
pub const PROVIDER_COPY: ByCli<ProviderCopy> = ByCli {
    claude: ProviderCopy {
        autonomy_label: "Skip permission prompts",
        flag: "--dangerously-skip-permissions",
        warning: "bypassing its per-action approval prompts. Only enable if you understand the risk.",
        project_forces: Some("enables skip-permissions"),
        not_found: None,
    },
    codex: ProviderCopy {
        autonomy_label: "Bypass approvals & sandbox (danger)",
        flag: "--dangerously-bypass-approvals-and-sandbox",
        warning: "bypassing both its sandbox and its per-action approval prompts — broader than Claude's flag. Only enable if you understand the risk.",
        project_forces: None,
        not_found: None,
    },
    antigravity: ProviderCopy {
        autonomy_label: "Auto-approve tool permissions (danger)",
        flag: "--dangerously-skip-permissions",
        warning: "auto-approving every tool permission request. Only enable if you understand the risk.",
        project_forces: None,
        // `agy` is also found outside PATH, so the copy does not mention it.
        not_found: Some("Antigravity not found — install it, then reopen Settings."),
    },
};

/// The not-found hint for `cli`.
pub fn not_found_copy(cli: CliKind) -> String {
    match PROVIDER_COPY.get(cli).not_found {
        Some(s) => s.to_string(),
        None => format!(
            "{} not found on PATH — install it, then reopen Settings.",
            cli_title(cli)
        ),
    }
}

/// What a project-level autonomy override does, for `cli`.
pub fn project_forces_copy(cli: CliKind) -> String {
    match PROVIDER_COPY.get(cli).project_forces {
        Some(s) => s.to_string(),
        None => format!("enables {} autonomy", cli_title(cli)),
    }
}

/// What a provider group disables or shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderGroupState {
    pub autonomy_disabled: bool,
    pub project_path_disabled: bool,
    pub show_not_found: bool,
    pub show_commit_note: bool,
    pub show_editor: bool,
}

/// What the group disables or shows. No path input is disabled by availability, so a user can
/// type a path to fix "not found".
pub fn provider_group_state(
    _cli: CliKind,
    available: bool,
    has_committed_file: bool,
) -> ProviderGroupState {
    ProviderGroupState {
        autonomy_disabled: !available,
        project_path_disabled: !has_committed_file,
        show_not_found: !available,
        show_commit_note: !has_committed_file,
        show_editor: available,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use CliKind::*;

    fn snapshot() -> SettingsSnapshot {
        serde_json::from_value(json!({
            "project": {
                "name": "proj",
                "root": "D:/repos/proj",
                "db_path": "D:/repos/proj/tasks.db",
                "worktrees_dir": null,
                "archive_days": 30,
                "log_retention_days": 90,
                "providers": {
                    "claude": { "path": "/p/claude", "autonomy": false, "dispatch_steps": ["/clear"] },
                    "codex": { "path": null, "autonomy": false, "dispatch_steps": [] },
                    "antigravity": { "path": "/p/agy", "autonomy": false, "dispatch_steps": ["/a"] }
                },
                "diff_base": null,
                "worktrees": [],
                "has_committed_file": true
            },
            "user": {
                "active": "proj",
                "projects": [],
                "providers": {
                    "claude": { "path": "/u/claude", "autonomy": true },
                    "codex": { "path": null, "autonomy": false },
                    "antigravity": { "path": "/u/agy", "autonomy": true }
                },
                "default_cli": "claude",
                "available": { "claude": true, "codex": true, "antigravity": true },
                "auto_check_updates": true,
                "agent_update_check_hours": 6
            }
        }))
        .expect("the snapshot JSON React types")
    }

    // ── settingsForm.test.ts ──

    #[test]
    fn seed_project_forms_changes_only_proj_path_and_steps() {
        let mut forms = ProviderForms::default();
        forms.antigravity.user_path = "edited".into();
        forms.antigravity.autonomy = true;
        let out = seed_project_forms(&forms, &snapshot());
        assert_eq!(
            out.antigravity,
            ProviderForm {
                user_path: "edited".into(),
                proj_path: "/p/agy".into(),
                steps: vec!["/a".into()],
                autonomy: true,
            }
        );
        assert_eq!(out.codex.proj_path, "");
        assert_eq!(out.claude.steps, ["/clear"]);
    }

    #[test]
    fn seed_user_forms_changes_only_user_path_and_autonomy() {
        let mut forms = ProviderForms::default();
        forms.claude.proj_path = "edited".into();
        forms.claude.steps = vec!["/x".into()];
        let out = seed_user_forms(&forms, &snapshot());
        assert_eq!(
            out.claude,
            ProviderForm {
                user_path: "/u/claude".into(),
                proj_path: "edited".into(),
                steps: vec!["/x".into()],
                autonomy: true,
            }
        );
        assert_eq!(out.antigravity.user_path, "/u/agy");
        assert!(!out.codex.autonomy);
    }

    #[test]
    fn build_provider_saves_trims_steps_drops_blank_ones_and_nulls_blank_paths() {
        let forms = ProviderForms {
            claude: ProviderForm {
                user_path: "  ".into(),
                proj_path: " /p/claude ".into(),
                steps: vec![" /clear ".into(), "  ".into()],
                autonomy: false,
            },
            codex: ProviderForm::default(),
            antigravity: ProviderForm {
                user_path: " /u/agy ".into(),
                proj_path: "".into(),
                steps: vec!["".into(), "/a".into()],
                autonomy: false,
            },
        };
        let saves = build_provider_saves(&forms);
        assert_eq!(
            saves.project,
            ByCli {
                claude: ProjectProviderSave {
                    path: Some("/p/claude".into()),
                    dispatch_steps: vec!["/clear".into()],
                },
                codex: ProjectProviderSave::default(),
                antigravity: ProjectProviderSave {
                    path: None,
                    dispatch_steps: vec!["/a".into()],
                },
            }
        );
        assert_eq!(
            saves.user,
            ByCli {
                claude: None,
                codex: None,
                antigravity: Some("/u/agy".into()),
            }
        );
    }

    #[test]
    fn default_cli_buttons_disable_unavailable_ones_but_keep_the_selection_pressed() {
        let buttons = default_cli_buttons(
            &ByCli {
                claude: true,
                codex: false,
                antigravity: true,
            },
            Codex,
        );
        assert_eq!(buttons.iter().map(|b| b.cli).collect::<Vec<_>>(), CLI_KINDS);
        assert_eq!(
            buttons.iter().map(|b| b.disabled).collect::<Vec<_>>(),
            [false, true, false]
        );
        assert_eq!(
            buttons.iter().map(|b| b.pressed).collect::<Vec<_>>(),
            [false, true, false]
        );
        assert_eq!(default_cli_unavailable_title(Codex), "Codex not found");
    }

    // ── ProviderSettingsGroup.test.ts ──

    #[test]
    fn an_unavailable_provider_disables_autonomy_and_the_editor_not_the_paths() {
        for cli in CLI_KINDS {
            let st = provider_group_state(cli, false, true);
            assert!(st.autonomy_disabled);
            assert!(st.show_not_found);
            assert!(!st.show_editor);
            assert!(!st.project_path_disabled);
        }
    }

    #[test]
    fn a_missing_committed_file_disables_only_the_project_path_and_shows_the_note() {
        for available in [true, false] {
            let st = provider_group_state(Claude, available, false);
            assert!(st.project_path_disabled);
            assert!(st.show_commit_note);
        }
    }

    #[test]
    fn available_with_a_committed_file_disables_nothing() {
        assert_eq!(
            provider_group_state(Antigravity, true, true),
            ProviderGroupState {
                autonomy_disabled: false,
                project_path_disabled: false,
                show_not_found: false,
                show_commit_note: false,
                show_editor: true,
            }
        );
    }

    #[test]
    fn provider_copy_has_an_entry_for_every_provider() {
        for cli in CLI_KINDS {
            let c = PROVIDER_COPY.get(cli);
            assert!(!c.autonomy_label.is_empty());
            assert!(c.flag.starts_with("--dangerously-"));
            assert!(c
                .warning
                .ends_with("Only enable if you understand the risk."));
        }
    }

    #[test]
    fn derived_copy_keeps_every_providers_wording() {
        assert_eq!(
            not_found_copy(Claude),
            "Claude not found on PATH — install it, then reopen Settings."
        );
        assert_eq!(
            not_found_copy(Codex),
            "Codex not found on PATH — install it, then reopen Settings."
        );
        assert_eq!(
            not_found_copy(Antigravity),
            "Antigravity not found — install it, then reopen Settings."
        );
        assert_eq!(project_forces_copy(Claude), "enables skip-permissions");
        assert_eq!(project_forces_copy(Codex), "enables Codex autonomy");
        assert_eq!(
            project_forces_copy(Antigravity),
            "enables Antigravity autonomy"
        );
    }

    // ── SettingsDrawer.diffBase.test.ts ──

    #[test]
    fn auto_and_blank_ref_or_fork_point_text_build_an_explicit_auto() {
        assert_eq!(
            build_diff_base(DiffBaseKind::Auto, "anything"),
            DiffBase::Auto
        );
        assert_eq!(build_diff_base(DiffBaseKind::Ref, "   "), DiffBase::Auto);
        assert_eq!(build_diff_base(DiffBaseKind::ForkPoint, ""), DiffBase::Auto);
    }

    #[test]
    fn upstream_builds_upstream_regardless_of_text() {
        assert_eq!(
            build_diff_base(DiffBaseKind::Upstream, ""),
            DiffBase::Upstream
        );
    }

    #[test]
    fn ref_and_fork_point_carry_the_trimmed_text() {
        assert_eq!(
            build_diff_base(DiffBaseKind::Ref, "  origin/release-5.2 "),
            DiffBase::Ref {
                name: "origin/release-5.2".into()
            }
        );
        assert_eq!(
            build_diff_base(DiffBaseKind::ForkPoint, "develop"),
            DiffBase::ForkPoint {
                parent: "develop".into()
            }
        );
    }

    #[test]
    fn diff_base_seed_inverts_build_diff_base() {
        assert_eq!(diff_base_seed(None), (DiffBaseKind::Auto, String::new()));
        for (kind, text) in [
            (DiffBaseKind::Auto, ""),
            (DiffBaseKind::Upstream, ""),
            (DiffBaseKind::Ref, "origin/release-5.2"),
            (DiffBaseKind::ForkPoint, "develop"),
        ] {
            let base = build_diff_base(kind, text);
            assert_eq!(diff_base_seed(Some(&base)), (kind, text.to_string()));
        }
    }

    #[test]
    fn diff_base_options_keep_reacts_labels_and_placeholders() {
        let labels: Vec<_> = DiffBaseKind::ALL
            .into_iter()
            .map(DiffBaseKind::label)
            .collect();
        assert_eq!(
            labels,
            [
                "Auto (origin/main → main)",
                "Upstream (@{upstream})",
                "Ref tip…",
                "Fork point of…"
            ]
        );
        assert_eq!(DiffBaseKind::Ref.placeholder(), Some("origin/release-5.2"));
        assert_eq!(DiffBaseKind::ForkPoint.placeholder(), Some("develop"));
        assert_eq!(DiffBaseKind::Auto.placeholder(), None);
    }

    // ── posInt ──

    #[test]
    fn pos_int_accepts_whole_numbers_of_at_least_one() {
        assert_eq!(pos_int("30"), Some(30));
        assert_eq!(pos_int("  7 "), Some(7));
        assert_eq!(pos_int("1.0"), Some(1));
        assert_eq!(pos_int("1e2"), Some(100));
    }

    #[test]
    fn pos_int_rejects_blank_fractions_zero_negatives_and_words() {
        for s in ["", "   ", "1.5", "0", "-3", "abc", "NaN", "inf"] {
            assert_eq!(pos_int(s), None, "{s:?}");
        }
    }
}
