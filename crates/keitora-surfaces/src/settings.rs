//! The settings drawer's wire types: the `get_settings` snapshot and the save payloads
//! (`src/lib/settings.ts`).

use serde::{Deserialize, Serialize};

use crate::diff::DiffBase;
use crate::providers::ByCli;
use crate::types::CliKind;

/// One provider's project-level settings.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct SettingsProjectProvider {
    /// Project-level `[<provider>].path` override; `None` uses the user default.
    pub path: Option<String>,
    /// Project-level `[<provider>].autonomy`; true forces the flag on.
    pub autonomy: bool,
    /// Project-level dispatch ritual; empty uses the built-in prompt.
    pub dispatch_steps: Vec<String>,
}

/// One provider's user-level settings.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct SettingsUserProvider {
    /// User-level `[<provider>].path` default.
    pub path: Option<String>,
    /// User-level `[<provider>].autonomy` default.
    pub autonomy: bool,
}

/// The active project's editable and display fields.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SettingsProject {
    /// The registry key; read-only.
    pub name: String,
    pub root: String,
    /// The resolved task DB path; read-only.
    pub db_path: String,
    /// `None` uses `~/.keitora/<name>`.
    pub worktrees_dir: Option<String>,
    pub archive_days: u32,
    pub log_retention_days: u32,
    pub providers: ByCli<SettingsProjectProvider>,
    /// The project's default diff base; `None` is Auto.
    pub diff_base: Option<DiffBase>,
    /// Read-only (managed from the rail).
    pub worktrees: Vec<String>,
    /// A `keitora.toml` exists in the project root.
    pub has_committed_file: bool,
}

impl SettingsProject {
    /// The project form as this snapshot fills it: what a save with nothing changed sends.
    pub fn to_save(&self) -> ProjectSettingsSave {
        ProjectSettingsSave {
            archive_days: self.archive_days,
            log_retention_days: self.log_retention_days,
            worktrees_dir: self.worktrees_dir.clone(),
            providers: ByCli::from_fn(|cli| {
                let p = self.providers.get(cli);
                ProjectProviderSave {
                    path: p.path.clone(),
                    dispatch_steps: p.dispatch_steps.clone(),
                }
            }),
            diff_base: self.diff_base.clone(),
        }
    }
}

/// One registered project.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SettingsUserProject {
    pub name: String,
    pub root: String,
    pub active: bool,
}

/// The user `keitora.toml`'s editable fields plus the project registry.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SettingsUser {
    /// The active project's name.
    pub active: Option<String>,
    pub projects: Vec<SettingsUserProject>,
    pub providers: ByCli<SettingsUserProvider>,
    /// The default CLI, `claude` when unset.
    pub default_cli: CliKind,
    /// Per provider: a configured path resolves, or its executable was found.
    pub available: ByCli<bool>,
    /// `[updates] auto_check`.
    pub auto_check_updates: bool,
    /// `[updates] agent_check_hours`; 0 = app start only.
    pub agent_update_check_hours: u32,
}

/// Everything the settings drawer needs in one read (`get_settings`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SettingsSnapshot {
    pub project: SettingsProject,
    pub user: SettingsUser,
}

/// One provider's part of a project save.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProjectProviderSave {
    /// `None` clears the override.
    pub path: Option<String>,
    /// Empty clears the dispatch ritual.
    pub dispatch_steps: Vec<String>,
}

/// `save_project_settings`'s arguments: the full form, every provider included.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSettingsSave {
    pub archive_days: u32,
    pub log_retention_days: u32,
    /// `None` clears the key.
    pub worktrees_dir: Option<String>,
    pub providers: ByCli<ProjectProviderSave>,
    /// `None` is Auto.
    pub diff_base: Option<DiffBase>,
}

/// `save_user_settings`'s arguments: every provider's user-level path and the default CLI.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UserSettingsSave {
    /// `None` clears that provider's path.
    pub providers: ByCli<Option<String>>,
    pub default_cli: CliKind,
}

/// A settings section the rail can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSection {
    General,
    Health,
    /// The Dependencies section (a screenshot opens the drawer there).
    Deps,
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

    #[test]
    fn the_snapshot_is_keyed_by_provider() {
        let v = serde_json::to_value(snapshot()).unwrap();
        let keys = |v: &serde_json::Value| -> Vec<String> {
            let mut k: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        let want = ["antigravity", "claude", "codex"];
        assert_eq!(keys(&v["project"]["providers"]), want);
        assert_eq!(keys(&v["user"]["providers"]), want);
        assert_eq!(keys(&v["user"]["available"]), want);
    }

    #[test]
    fn the_snapshot_round_trips_and_carries_a_diff_base() {
        let mut s = snapshot();
        s.project.diff_base = Some(DiffBase::ForkPoint {
            parent: "develop".into(),
        });
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(
            v["project"]["diff_base"],
            json!({ "kind": "forkPoint", "parent": "develop" })
        );
        let back: SettingsSnapshot = serde_json::from_value(v).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn a_project_save_is_camel_case_with_a_providers_object_keyed_by_every_provider() {
        let save = ProjectSettingsSave {
            archive_days: 30,
            log_retention_days: 90,
            worktrees_dir: None,
            providers: ByCli {
                claude: ProjectProviderSave {
                    path: None,
                    dispatch_steps: vec!["/clear".into()],
                },
                codex: ProjectProviderSave {
                    path: Some("/home/u/bin/codex".into()),
                    dispatch_steps: vec![],
                },
                antigravity: ProjectProviderSave {
                    path: None,
                    dispatch_steps: vec!["/a".into()],
                },
            },
            diff_base: None,
        };
        assert_eq!(
            serde_json::to_value(&save).unwrap(),
            json!({
                "archiveDays": 30,
                "logRetentionDays": 90,
                "worktreesDir": null,
                "providers": {
                    "claude": { "path": null, "dispatchSteps": ["/clear"] },
                    "codex": { "path": "/home/u/bin/codex", "dispatchSteps": [] },
                    "antigravity": { "path": null, "dispatchSteps": ["/a"] }
                },
                "diffBase": null
            })
        );
    }

    #[test]
    fn a_user_save_sends_a_path_per_provider() {
        let save = UserSettingsSave {
            providers: ByCli {
                claude: None,
                codex: Some("/home/u/bin/codex".into()),
                antigravity: None,
            },
            default_cli: Antigravity,
        };
        assert_eq!(
            serde_json::to_value(&save).unwrap(),
            json!({
                "providers": { "claude": null, "codex": "/home/u/bin/codex", "antigravity": null },
                "defaultCli": "antigravity"
            })
        );
    }
}
