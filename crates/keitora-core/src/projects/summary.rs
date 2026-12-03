//! A registered project as the UI lists it.

use keitora_tasks::{ProjectConfig, UserConfig};
use serde::Serialize;

/// The data shape returned to the UI for a registered project. Deliberately not
/// defined in `keitora-tasks`. `root`/`db_path` are plain strings so `serde_json`
/// serializes them without platform path quirks.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct ProjectSummary {
    /// The registry key (name) for this project.
    pub name: String,
    /// The resolved `[project].name` — the namespace sessions, activity and the
    /// daemon key on. Usually equal to `name`, but not guaranteed (a file-less
    /// project resolves to its root basename; a committed file can set any name).
    pub resolved_name: String,
    /// Absolute path to the project root (the directory containing `keitora.toml`).
    pub root: String,
    /// Whether this is the currently active project.
    pub active: bool,
    /// Absolute path to the SQLite task database.
    pub db_path: String,
    /// Worktree names (as listed in `ProjectConfig.tasks.worktrees`).
    pub worktrees: Vec<String>,
    /// Backend kind string from `[tasks] backend` (e.g. `"sqlite"`, `"github"`).
    pub backend: String,
}

/// Build a `ProjectSummary` from a resolved `ProjectConfig`. The registry name is
/// `pc.project.name`; `active` is supplied by the caller (who knows the registry
/// state).
pub fn project_summary(pc: &ProjectConfig, active: bool) -> ProjectSummary {
    ProjectSummary {
        name: pc.project.name.clone(),
        resolved_name: pc.project.name.clone(),
        root: pc.root.display().to_string(),
        active,
        db_path: pc.tasks.db_path.display().to_string(),
        worktrees: pc.worktrees(),
        backend: pc.tasks.backend.clone(),
    }
}

/// The active project, or `None` when none is configured. `None` (not an error)
/// tells the UI to enter the onboarding flow.
pub fn current_project() -> Option<ProjectSummary> {
    keitora_tasks::resolve_active()
        .ok()
        .map(|pc| project_summary(&pc, true))
}

/// Every registered project in display order, with the active one flagged.
/// Projects whose `keitora.toml` fails to load are skipped (a stale registry entry
/// should not break the whole list).
pub fn list_projects() -> Result<Vec<ProjectSummary>, String> {
    let user_cfg = UserConfig::load().map_err(|e| e.to_string())?;
    Ok(project_summaries(&user_cfg))
}

/// [`list_projects`] over an already-loaded registry.
pub fn project_summaries(user_cfg: &UserConfig) -> Vec<ProjectSummary> {
    let active_name = user_cfg.active.as_deref().unwrap_or("");
    let mut result = Vec::new();
    for name in user_cfg.ordered_project_names() {
        // effective_config makes a `keitora.toml` optional: a file-less registry entry
        // resolves via scaffold defaults + overrides instead of being skipped. A
        // genuinely broken committed file is still skipped, not fatal.
        let pc = match keitora_tasks::effective_config(&user_cfg.projects[&name]) {
            Ok(pc) => pc,
            Err(_) => continue,
        };
        let mut summary = project_summary(&pc, name == active_name);
        // Prefer the registry key as the display name (it is what set_active uses);
        // `resolved_name` keeps the session namespace.
        summary.name = name;
        result.push(summary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `project_summary` maps a `ProjectConfig` onto the UI struct: name from
    /// `project.name`, paths stringified, worktrees carried over, `active` from the
    /// caller. Guards the field paths against the hierarchical-config rename.
    #[test]
    fn project_summary_maps_fields() {
        use keitora_tasks::{
            DispatchConfig, ProjectConfig, ProjectMeta, ProviderConfig, TaskConfig, WorktreeEntry,
        };
        use std::path::PathBuf;

        let pc = ProjectConfig {
            root: PathBuf::from("/Users/x/code/keitora"),
            effective_worktrees: None,
            project: ProjectMeta {
                name: "keitora".into(),
                worktrees_dir: Some("../keitora-worktrees".into()),
                base_branch: None,
                diff_base: None,
            },
            tasks: TaskConfig {
                db_path: PathBuf::from("/Users/x/code/keitora-worktrees/shared/tasks.db"),
                worktrees: vec![
                    WorktreeEntry::name_only("keitora"),
                    WorktreeEntry::name_only("alpha"),
                ],
                archive_days: 30,
                log_retention_days: 90,
                backend: "sqlite".to_string(),
                github: None,
            },
            claude: ProviderConfig::default(),
            codex: ProviderConfig::default(),
            antigravity: ProviderConfig::default(),
            cli: keitora_tasks::CliConfig::default(),
            dispatch: DispatchConfig::default(),
        };

        let s = project_summary(&pc, true);
        assert_eq!(s.name, "keitora");
        assert_eq!(s.resolved_name, "keitora");
        assert_eq!(s.root, "/Users/x/code/keitora");
        assert_eq!(s.db_path, "/Users/x/code/keitora-worktrees/shared/tasks.db");
        assert_eq!(
            s.worktrees,
            vec!["keitora".to_string(), "alpha".to_string()]
        );
        assert!(s.active);

        let inactive = project_summary(&pc, false);
        assert!(!inactive.active);
    }

    /// A file-less project: `effective_config` over a `ProjectRef` pointing
    /// at a dir with no `keitora.toml` yields scaffold defaults, and `project_summary`
    /// maps them — name = basename, an absolute db_path, the main worktree listed.
    #[test]
    fn project_summary_from_fileless_effective_config() {
        use keitora_tasks::{effective_config, ProjectRef};
        let _env = keitora_tasks::test_env::EnvOverride::isolated();

        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("acme");
        std::fs::create_dir_all(&root).unwrap();
        assert!(!root.join("keitora.toml").exists());

        let pc = effective_config(&ProjectRef::new(root.clone())).unwrap();
        let s = project_summary(&pc, true);
        assert_eq!(s.name, "acme");
        assert!(
            std::path::Path::new(&s.db_path).is_absolute(),
            "db_path must be absolute: {}",
            s.db_path
        );
        assert_eq!(s.worktrees, vec!["acme".to_string()]);
        assert!(s.active);
    }

    /// `project_summaries` follows the registry's display order, reports the
    /// registry key as `name` while keeping the resolved name, and skips entries
    /// whose committed config is broken.
    #[test]
    fn project_summary_list_follows_order_and_keeps_resolved_name() {
        use keitora_tasks::ProjectRef;
        let _env = keitora_tasks::test_env::EnvOverride::isolated();

        let tmp = tempfile::TempDir::new().unwrap();
        let dir = |name: &str| {
            let p = tmp.path().join(name);
            std::fs::create_dir_all(&p).unwrap();
            p
        };
        let broken = dir("broken");
        std::fs::write(broken.join("keitora.toml"), "not = [valid toml").unwrap();

        let mut user = UserConfig::default();
        user.projects
            .insert("alpha".into(), ProjectRef::new(dir("alpha-dir")));
        user.projects
            .insert("beta".into(), ProjectRef::new(dir("beta-dir")));
        user.projects.insert("bad".into(), ProjectRef::new(broken));
        user.set_project_order(vec!["beta".into(), "bad".into(), "alpha".into()]);
        user.set_active("alpha");

        let s = project_summaries(&user);
        let keys: Vec<&str> = s.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(keys, ["beta", "alpha"]);
        assert_eq!(s[0].resolved_name, "beta-dir");
        assert_eq!(s[1].resolved_name, "alpha-dir");
        assert!(!s[0].active);
        assert!(s[1].active);
    }

    /// The JSON keys the model reads off a project.
    #[test]
    fn project_summary_wire_keys_are_unchanged() {
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        let pc = keitora_tasks::effective_config(&keitora_tasks::ProjectRef::new(root)).unwrap();
        let json = serde_json::to_value(project_summary(&pc, false)).unwrap();
        let mut keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(|k| k.as_str())
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "active",
                "backend",
                "db_path",
                "name",
                "resolved_name",
                "root",
                "worktrees"
            ]
        );
    }
}
