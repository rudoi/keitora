//! The rails: checks that keep a Test home clear of the user's real homes. They run when a
//! Test home is created, opened or reset, and before its settings or environment are handed
//! out. Production never calls them: the app trusts its Run settings.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use keitora_tasks::path_key::{canonical, inside, under};
use keitora_tasks::UserConfig;

use crate::layout::MARKER;

/// The user's real homes a Test home must stay clear of.
#[derive(Clone, Debug, Default)]
pub struct LiveHomes(Vec<PathBuf>);

impl LiveHomes {
    /// Exactly these folders.
    pub fn new(paths: Vec<PathBuf>) -> LiveHomes {
        LiveHomes(paths)
    }

    /// The real homes of this user and process: Keitora's (`keitora_tasks::live_homes`:
    /// `~/.keitora`, the OS config and local data dirs' `keitora`), the ones the Run
    /// settings refuse in a test build (`keitora_core::run::real_homes`: herdr's, the agent
    /// CLIs', the app's data folders), `~/.herdr`, `~/.claude`, `~/.codex`, the legacy
    /// `keitora-gpui-poc` data folder, and any `KEITORA_HOME` / `KEITORA_CONFIG_HOME` /
    /// `HERDR_HOME` / `CODEX_HOME` / `CLAUDE_CONFIG_DIR` the process was started with. A
    /// folder inside a Test home is never live (a shell started on one points these at it).
    // Resolves the real folders only to keep a Test home clear of them.
    #[allow(clippy::disallowed_methods)]
    pub fn from_env() -> LiveHomes {
        let var = |name: &str| std::env::var_os(name);
        let mut paths = keitora_tasks::live_homes();
        paths.extend(keitora_core::run::real_homes(
            &keitora_core::run::OsDirs::current(),
            &var,
        ));
        paths.extend(user_homes(dirs::home_dir().as_deref(), var));
        if let Some(local) = dirs::data_local_dir() {
            paths.push(local.join("keitora-gpui-poc"));
        }
        paths.retain(|p| !in_a_test_home(p));
        paths.dedup();
        LiveHomes(paths)
    }

    /// These homes and `home` too.
    pub fn with(mut self, home: PathBuf) -> LiveHomes {
        self.0.push(home);
        self
    }

    /// The homes, in the order they were added.
    pub fn paths(&self) -> &[PathBuf] {
        &self.0
    }

    /// Refuse `root` when it is, holds, or lies under one of these homes.
    pub fn check(&self, root: &Path) -> Result<(), String> {
        let root_key = canonical(root);
        match self
            .0
            .iter()
            .find(|live| under(&root_key, live) || under(live, &root_key))
        {
            Some(home) => Err(format!(
                "the Test home {} overlaps the live home {}",
                root.display(),
                home.display()
            )),
            None => Ok(()),
        }
    }
}

/// The variables naming a live home of Keitora, herdr or an agent CLI.
const HOME_VARS: [&str; 5] = [
    keitora_tasks::KEITORA_HOME_ENV,
    keitora_tasks::CONFIG_HOME_ENV,
    "HERDR_HOME",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
];

/// The live homes under the user's home folder `home` (herdr's and the agent CLIs'), then
/// each [`HOME_VARS`] value `var` reads that doesn't point into a Test home.
fn user_homes(home: Option<&Path>, var: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = home
        .map(|h| [".herdr", ".claude", ".codex"].map(|d| h.join(d)).to_vec())
        .unwrap_or_default();
    for name in HOME_VARS {
        let Some(v) = var(name).filter(|v| !v.is_empty()) else {
            continue;
        };
        let path = PathBuf::from(v);
        if !in_a_test_home(&path) {
            paths.push(path);
        }
    }
    paths
}

/// Whether `path` lies in a folder holding the Test home marker.
fn in_a_test_home(path: &Path) -> bool {
    canonical(path)
        .ancestors()
        .any(|a| a.join(MARKER).is_file())
}

/// The characters a Test home's root must not hold: `cmd` would misread them on an agent's
/// launch line (`keitora_terminal`'s agent metacharacters), and `;` splits `PATH`.
const ROOT_METACHARS: [char; 11] = ['(', ')', '&', '!', '%', '^', ';', '"', '|', '<', '>'];

/// Refuse a root an agent could not be launched from: one holding a [`ROOT_METACHARS`]
/// character, or one inside this program's own folder (an agent is never run from the app's
/// folder, so a `bin` there would be refused).
pub(crate) fn check_root(root: &Path) -> Result<(), String> {
    let text = root.to_string_lossy();
    if let Some(c) = text.chars().find(|c| ROOT_METACHARS.contains(c)) {
        return Err(format!(
            "the Test home {} holds {c:?}, which an agent's launch line would misread",
            root.display()
        ));
    }
    if let Some(app_dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        if under(root, &app_dir) {
            return Err(format!(
                "the Test home {} lies inside the program folder {}, where no agent may run",
                root.display(),
                app_dir.display()
            ));
        }
    }
    Ok(())
}

/// Every way `registry` reaches outside `root`, one line each; empty when it stays inside.
/// Never changes the registry. A project is resolved only once its `keitora.toml` names
/// both its worktrees folder and its task DB without `~`, so resolving it never consults the
/// user's home.
pub fn registry_problems(root: &Path, registry: &UserConfig) -> Vec<String> {
    let mut out = Vec::new();
    for (key, pref) in &registry.projects {
        out.extend(project_problems(root, registry, key, pref));
    }
    let tools = [
        (
            "[claude] path",
            registry.claude.path.as_deref().map(PathBuf::from),
        ),
        (
            "[codex] path",
            registry.codex.path.as_deref().map(PathBuf::from),
        ),
        (
            "[antigravity] path",
            registry.antigravity.path.as_deref().map(PathBuf::from),
        ),
        (
            "[cli] path",
            registry.cli.path.as_deref().map(PathBuf::from),
        ),
        ("[pty] herdr_bin", registry.pty.herdr_bin.clone()),
    ];
    for (what, path) in tools {
        if let Some(path) = path.filter(|p| !inside(root, p)) {
            out.push(format!("{what} {} is outside", path.display()));
        }
    }
    out
}

/// Every way the project registered as `key` reaches outside `root`.
fn project_problems(
    root: &Path,
    registry: &UserConfig,
    key: &str,
    pref: &keitora_tasks::ProjectRef,
) -> Vec<String> {
    if !inside(root, &pref.path) {
        return vec![format!("{key}: root {} is outside", pref.path.display())];
    }
    let toml_path = pref.path.join("keitora.toml");
    let committed: toml::Table = match std::fs::read_to_string(&toml_path) {
        Ok(text) => match text.parse() {
            Ok(table) => table,
            Err(e) => return vec![format!("{key}: {} is unreadable: {e}", toml_path.display())],
        },
        Err(_) => {
            return vec![format!(
            "{key}: {} has no keitora.toml (it would resolve to defaults under the user's home)",
            pref.path.display()
        )]
        }
    };
    let field = |table: &str, name: &str| {
        committed
            .get(table)
            .and_then(|t| t.get(name))
            .and_then(toml::Value::as_str)
            .map(str::to_string)
    };
    let worktrees_dir = pref
        .worktrees_dir
        .clone()
        .or_else(|| field("project", "worktrees_dir"));
    let db_path = pref
        .db_path
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| field("tasks", "db_path"));
    let mut out = Vec::new();
    for (what, value) in [
        ("[project] worktrees_dir", worktrees_dir),
        ("[tasks] db_path", db_path),
    ] {
        match value {
            None => out.push(format!(
                "{key}: {what} is unset (it would default under the user's home)"
            )),
            Some(v) if v.starts_with('~') => {
                out.push(format!("{key}: {what} {v} is under the user's home"))
            }
            Some(_) => {}
        }
    }
    if !out.is_empty() {
        return out;
    }
    match keitora_tasks::effective_config(pref, &keitora_tasks::PathRoots::under(root)) {
        Ok(pc) => {
            for (what, path) in pc.referenced_paths(registry) {
                if !inside(root, &path) {
                    out.push(format!("{key}: {what} {} is outside", path.display()));
                }
            }
        }
        Err(e) => out.push(format!("{key}: {e}")),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TestHome;
    use keitora_surfaces::World;

    fn standard(tmp: &Path) -> TestHome {
        TestHome::create(&tmp.join("th"), &World::standard()).unwrap()
    }

    #[test]
    fn an_added_home_is_refused_like_the_others() {
        let tmp = tempfile::TempDir::new().unwrap();
        let app_data = tmp.path().join("app-data");
        let live = LiveHomes::default().with(app_data.clone());
        assert!(live.check(&app_data.join("th")).is_err());
        assert!(live.check(&tmp.path().join("elsewhere")).is_ok());
    }

    #[test]
    fn a_home_inside_a_test_home_is_not_live() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        assert!(in_a_test_home(&th.home()));
        assert!(in_a_test_home(&th.config_home().join("keitora")));
        assert!(!in_a_test_home(tmp.path()));
    }

    #[test]
    fn the_agent_cli_homes_are_live_unless_they_point_into_a_test_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let home = tmp.path().join("u");
        let elsewhere = tmp.path().join("codex-home");
        let inside = th.claude_config();
        let var = |name: &str| match name {
            "CODEX_HOME" => Some(elsewhere.clone().into_os_string()),
            "CLAUDE_CONFIG_DIR" => Some(inside.clone().into_os_string()),
            "HERDR_HOME" => Some(OsString::new()),
            _ => None,
        };
        let homes = user_homes(Some(&home), var);
        assert_eq!(
            homes,
            [
                home.join(".herdr"),
                home.join(".claude"),
                home.join(".codex"),
                elsewhere.clone(),
            ]
        );
        let live = LiveHomes::new(homes);
        assert!(live.check(&home.join(".codex").join("th")).is_err());
        assert!(live.check(&home.join(".claude")).is_err());
        assert!(live.check(&elsewhere.join("th")).is_err());
        assert!(live.check(&tmp.path().join("other")).is_ok());
        assert!(user_homes(None, |_| None).is_empty());
    }

    #[test]
    fn open_refuses_a_registry_reaching_outside() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let outside = tmp.path().join("real-repo");
        std::fs::create_dir_all(&outside).unwrap();
        let mut registry = UserConfig::load_from(&th.registry()).unwrap();
        registry.register("intruder", outside);
        registry.save_to(&th.registry()).unwrap();
        let err = TestHome::open(th.root()).unwrap_err();
        assert!(err.contains("intruder: root"), "{err}");
    }

    #[test]
    fn a_project_without_a_worktrees_folder_is_refused_unresolved() {
        // No `worktrees_dir`: its default `~/.keitora/<name>` is outside any Test home, and
        // resolving it would reach the user's home (which a guarded test build aborts on).
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let repo = th.root().join("repos").join("bare");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(
            repo.join("keitora.toml"),
            "[project]\nname = \"bare\"\n\n[tasks]\ndb_path = \"tasks.db\"\nworktrees = [\"bare\"]\n",
        )
        .unwrap();
        let mut registry = UserConfig::load_from(&th.registry()).unwrap();
        registry.register("bare", repo);
        let problems = registry_problems(th.root(), &registry);
        assert_eq!(
            problems,
            ["bare: [project] worktrees_dir is unset (it would default under the user's home)"]
        );
    }

    #[test]
    fn a_task_db_under_the_user_s_home_is_refused_unresolved() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let mut registry = UserConfig::load_from(&th.registry()).unwrap();
        registry.projects.get_mut("proj").unwrap().db_path = Some("~/.keitora/proj.db".into());
        let problems = registry_problems(th.root(), &registry);
        assert_eq!(
            problems,
            ["proj: [tasks] db_path ~/.keitora/proj.db is under the user's home"]
        );
    }

    #[test]
    fn a_project_whose_keitora_toml_is_gone_is_refused() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let registry = UserConfig::load_from(&th.registry()).unwrap();
        let repo = registry.projects["proj"].path.clone();
        std::fs::remove_file(repo.join("keitora.toml")).unwrap();
        let problems = registry_problems(th.root(), &registry);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].starts_with("proj: ") && problems[0].contains("has no keitora.toml"),
            "{problems:?}"
        );
        let err = TestHome::open(th.root()).unwrap_err();
        assert!(err.contains("has no keitora.toml"), "{err}");
    }

    #[test]
    fn registry_problems_names_each_tool_path_outside_and_none_inside() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let mut registry = UserConfig::load_from(&th.registry()).unwrap();
        let inside_bin = th.bin().join(crate::layout::exe_name("claude"));
        registry.claude.path = Some(inside_bin.to_string_lossy().into_owned());
        registry.codex.path = Some(
            tmp.path()
                .join(crate::layout::exe_name("codex"))
                .to_string_lossy()
                .into_owned(),
        );
        registry.pty.herdr_bin = Some(tmp.path().join(crate::layout::exe_name("herdr")));
        let before = format!("{registry:?}");
        let problems = registry_problems(th.root(), &registry);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].starts_with("[codex] path "), "{problems:?}");
        assert!(problems[1].starts_with("[pty] herdr_bin "), "{problems:?}");
        assert_eq!(
            format!("{registry:?}"),
            before,
            "the check never changes the registry"
        );
    }

    #[test]
    fn create_refuses_a_root_cmd_would_misread() {
        let tmp = tempfile::TempDir::new().unwrap();
        for name in ["a(b", "a&b", "a!b", "a%b", "a^b", "a;b"] {
            let root = tmp.path().join(name);
            let err = TestHome::create(&root, &World::standard()).unwrap_err();
            assert!(err.contains("misread"), "{name}: {err}");
            assert!(!root.exists(), "{name}");
        }
    }

    #[test]
    fn create_refuses_a_root_inside_a_folder_agents_are_refused_in() {
        let exe = std::env::current_exe().unwrap();
        let root = exe.parent().unwrap().join("th-in-the-program-folder");
        let err = TestHome::create(&root, &World::standard()).unwrap_err();
        assert!(err.contains("program folder"), "{err}");
        assert!(!root.exists());
    }

    /// Stand-ins for the user's real homes, under one temp folder.
    fn real_homes(tmp: &Path) -> Vec<PathBuf> {
        let live = tmp.join("live");
        vec![
            live.join(".keitora"),
            live.join(".herdr"),
            live.join(".claude"),
            live.join(".codex"),
            live.join("appdata").join("keitora"),
        ]
    }

    #[test]
    fn the_rails_refuse_the_real_homes() {
        let tmp = tempfile::TempDir::new().unwrap();
        let homes = real_homes(tmp.path());
        let live = LiveHomes::new(homes.clone());
        let world = World::standard();
        let ok = TestHome::create(&tmp.path().join("th"), &world).unwrap();
        for home in &homes {
            // The real home itself, a folder inside it, and a folder that holds it.
            for root in [
                home.clone(),
                home.join("th"),
                home.parent().unwrap().to_path_buf(),
            ] {
                let err = TestHome::create_in(&root, &world, &live).unwrap_err();
                assert!(err.contains("overlaps the live home"), "{err}");
            }
            assert!(!home.exists(), "nothing was written: {}", home.display());
        }
        // A Test home that holds one of them is refused on open and reset too.
        let inside = LiveHomes::new(vec![ok.home()]);
        assert!(TestHome::open_in(ok.root(), &inside).is_err());
        assert!(TestHome::reset_in(ok.root(), &inside).is_err());
        assert!(ok.run_settings_in(&inside).is_err());
        assert!(ok.launch_env_in(&inside).is_err());
        assert!(ok.root().exists());
        ok.run_settings_in(&live).unwrap();
        TestHome::open_in(ok.root(), &live).unwrap();
    }

    /// The process's rails cover the user's real Keitora, herdr and agent homes and the
    /// app's data folders, as the OS names them (nothing is created there).
    #[test]
    #[allow(clippy::disallowed_methods)] // compares against the OS folders, read-only
    fn the_rails_from_the_process_name_the_real_homes() {
        let live = LiveHomes::from_env();
        let has = |p: PathBuf| live.paths().contains(&p);
        if let Some(home) = dirs::home_dir() {
            for sub in [".keitora", ".herdr", ".claude", ".codex"] {
                assert!(has(home.join(sub)), "{sub}: {:?}", live.paths());
            }
        }
        if let Some(local) = dirs::data_local_dir() {
            assert!(has(local.join("keitora")), "{:?}", live.paths());
            assert!(has(local.join("keitora-gpui-poc")), "{:?}", live.paths());
        }
        if let Some(config) = dirs::config_dir() {
            assert!(has(config.join("keitora")), "{:?}", live.paths());
        }
    }
}
