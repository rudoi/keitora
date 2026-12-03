//! The mock's settings world: what `get_settings` reads and the settings saves write, per
//! project (by registry key) and for the user. Seeded from the scenario: the active
//! project has a committed `keitora.toml` and a dispatch ritual for Claude; every other
//! project starts from the defaults.

use std::collections::BTreeMap;

use keitora_surfaces::diff::DiffBase;
use keitora_surfaces::providers::ByCli;
use keitora_surfaces::settings::{
    ProjectSettingsSave, SettingsProjectProvider, SettingsUserProvider, UserSettingsSave,
};
use keitora_surfaces::CliKind;

/// Archive days a project starts with.
pub const DEFAULT_ARCHIVE_DAYS: u32 = 30;
/// Log retention days a project starts with.
pub const DEFAULT_LOG_RETENTION_DAYS: u32 = 90;
/// Hours between agent CLI update checks the user starts with.
pub const DEFAULT_AGENT_CHECK_HOURS: u32 = 6;

/// One project's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectSettings {
    pub worktrees_dir: Option<String>,
    pub archive_days: u32,
    pub log_retention_days: u32,
    pub providers: ByCli<SettingsProjectProvider>,
    pub diff_base: Option<DiffBase>,
    pub has_committed_file: bool,
}

impl Default for ProjectSettings {
    fn default() -> Self {
        ProjectSettings {
            worktrees_dir: None,
            archive_days: DEFAULT_ARCHIVE_DAYS,
            log_retention_days: DEFAULT_LOG_RETENTION_DAYS,
            providers: ByCli::default(),
            diff_base: None,
            has_committed_file: false,
        }
    }
}

/// Every project's settings and the user's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsWorld {
    projects: BTreeMap<String, ProjectSettings>,
    pub user_providers: ByCli<SettingsUserProvider>,
    pub default_cli: CliKind,
    pub auto_check_updates: bool,
    pub agent_update_check_hours: u32,
}

impl SettingsWorld {
    /// The world a scenario starts with: `active` (a registry key) has a committed file and
    /// Claude's dispatch ritual.
    pub fn seed(active: Option<&str>) -> Self {
        let mut projects = BTreeMap::new();
        if let Some(key) = active {
            let mut p = ProjectSettings {
                has_committed_file: true,
                ..ProjectSettings::default()
            };
            p.providers.claude.dispatch_steps =
                vec!["/clear".into(), "/workflow #{task_number}".into()];
            projects.insert(key.to_string(), p);
        }
        SettingsWorld {
            projects,
            user_providers: ByCli::default(),
            default_cli: CliKind::Claude,
            auto_check_updates: true,
            agent_update_check_hours: DEFAULT_AGENT_CHECK_HOURS,
        }
    }

    /// Project `key`'s settings (the defaults when it has none yet).
    pub fn project(&self, key: &str) -> ProjectSettings {
        self.projects.get(key).cloned().unwrap_or_default()
    }

    fn project_mut(&mut self, key: &str) -> &mut ProjectSettings {
        self.projects.entry(key.to_string()).or_default()
    }

    /// Apply a project save to `key`. Returns whether its effective diff base changed. Refuses archive
    /// days or log retention under 1, as the real backend does.
    pub fn save_project(&mut self, key: &str, save: ProjectSettingsSave) -> Result<bool, String> {
        if save.archive_days < 1 || save.log_retention_days < 1 {
            return Err("archive days and log retention must be at least 1".into());
        }
        let p = self.project_mut(key);
        p.worktrees_dir = save.worktrees_dir;
        p.archive_days = save.archive_days;
        p.log_retention_days = save.log_retention_days;
        let providers = ByCli::from_fn(|c| {
            let s = save.providers.get(c);
            SettingsProjectProvider {
                path: s.path.clone(),
                dispatch_steps: s.dispatch_steps.clone(),
                ..p.providers.get(c).clone()
            }
        });
        p.providers = providers;
        // No base means `Auto`: switching between the two is no change.
        let base = |b: &Option<DiffBase>| b.clone().unwrap_or(DiffBase::Auto);
        let changed = base(&p.diff_base) != base(&save.diff_base);
        p.diff_base = save.diff_base;
        Ok(changed)
    }

    /// Apply a user save.
    pub fn save_user(&mut self, save: UserSettingsSave) {
        let providers = ByCli::from_fn(|c| SettingsUserProvider {
            path: save.providers.get(c).clone(),
            ..self.user_providers.get(c).clone()
        });
        self.user_providers = providers;
        self.default_cli = save.default_cli;
    }

    /// Set the user-level autonomy flag of `cli`.
    pub fn set_skip_permissions(&mut self, cli: CliKind, enabled: bool) {
        let mut u = self.user_providers.get(cli).clone();
        u.autonomy = enabled;
        self.user_providers.set(cli, u);
    }

    /// Write `key`'s settings to its project file.
    pub fn commit(&mut self, key: &str) {
        self.project_mut(key).has_committed_file = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::settings::ProjectProviderSave;

    fn save(archive: u32, base: Option<DiffBase>) -> ProjectSettingsSave {
        ProjectSettingsSave {
            archive_days: archive,
            log_retention_days: 14,
            worktrees_dir: Some("D:/scratch/wt".into()),
            providers: ByCli::from_fn(|_| ProjectProviderSave {
                path: Some("/p/bin".into()),
                dispatch_steps: vec!["/go".into()],
            }),
            diff_base: base,
        }
    }

    #[test]
    fn the_seed_commits_only_the_active_project() {
        let w = SettingsWorld::seed(Some("proj"));
        assert!(w.project("proj").has_committed_file);
        assert_eq!(w.project("proj").providers.claude.dispatch_steps.len(), 2);
        assert_eq!(w.project("other-proj"), ProjectSettings::default());
        assert!(!SettingsWorld::seed(None).project("proj").has_committed_file);
    }

    #[test]
    fn a_project_save_keeps_autonomy_and_reports_a_base_change() {
        let mut w = SettingsWorld::seed(Some("proj"));
        w.project_mut("proj").providers.codex.autonomy = true;
        assert_eq!(w.save_project("proj", save(7, None)), Ok(false));
        let p = w.project("proj");
        assert_eq!(p.archive_days, 7);
        assert_eq!(p.log_retention_days, 14);
        assert_eq!(p.worktrees_dir.as_deref(), Some("D:/scratch/wt"));
        assert!(p.providers.codex.autonomy);
        assert_eq!(p.providers.claude.dispatch_steps, ["/go"]);
        assert_eq!(
            w.save_project("proj", save(7, Some(DiffBase::Upstream))),
            Ok(true)
        );
        assert_eq!(
            w.save_project("proj", save(7, Some(DiffBase::Upstream))),
            Ok(false)
        );
    }

    /// No base and `Auto` are the same base: switching between them is no change.
    #[test]
    fn no_base_and_auto_are_the_same_base() {
        let mut w = SettingsWorld::seed(Some("proj"));
        assert_eq!(
            w.save_project("proj", save(7, Some(DiffBase::Auto))),
            Ok(false)
        );
        assert_eq!(w.save_project("proj", save(7, None)), Ok(false));
        assert_eq!(
            w.save_project("proj", save(7, Some(DiffBase::Upstream))),
            Ok(true)
        );
        assert_eq!(w.save_project("proj", save(7, None)), Ok(true));
    }

    #[test]
    fn a_project_save_refuses_zero_days() {
        let mut w = SettingsWorld::seed(Some("proj"));
        assert!(w.save_project("proj", save(0, None)).is_err());
        assert_eq!(w.project("proj").archive_days, DEFAULT_ARCHIVE_DAYS);
    }

    #[test]
    fn a_user_save_keeps_autonomy() {
        let mut w = SettingsWorld::seed(None);
        w.set_skip_permissions(CliKind::Codex, true);
        w.save_user(UserSettingsSave {
            providers: ByCli {
                claude: None,
                codex: Some("/u/codex".into()),
                antigravity: None,
            },
            default_cli: CliKind::Codex,
        });
        assert_eq!(w.user_providers.codex.path.as_deref(), Some("/u/codex"));
        assert!(w.user_providers.codex.autonomy);
        assert_eq!(w.default_cli, CliKind::Codex);
    }

    #[test]
    fn commit_creates_the_project_file() {
        let mut w = SettingsWorld::seed(None);
        w.commit("proj");
        assert!(w.project("proj").has_committed_file);
    }
}
