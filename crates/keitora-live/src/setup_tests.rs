use keitora_surfaces::{Projects as _, Sessions as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::executor::block_on;
use keitora_surfaces::contract::World;
use keitora_surfaces::WorktreeEntry;
use keitora_tasks::UserConfig;
use keitora_test_home::TestHome;

use crate::opener::RecordingOpener;
use crate::real::tests::{quiet, test_backend};
use crate::real::{Home, Live};
use crate::sessions::fake::FakeHost;
use crate::test_util::unavailable;

pub(crate) fn test_home() -> (tempfile::TempDir, TestHome) {
    let tmp = tempfile::TempDir::new().unwrap();
    let sb = TestHome::create(&tmp.path().join("sb"), &World::standard()).unwrap();
    (tmp, sb)
}

pub(crate) fn on_home_backend(sb: &TestHome) -> Live {
    quiet(
        Home::new(&sb.run_settings().unwrap()).unwrap(),
        Arc::new(RecordingOpener::default()),
    )
}

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// A git repository at `dir` with one commit, and (with `toml`) its own `keitora.toml`
/// whose worktrees and task DB stay beside it.
fn repo(dir: &Path, name: &str, toml: bool) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.name", "Test User"]);
    git(dir, &["config", "user.email", "user@example.com"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    if toml {
        let text = format!(
            "[project]\nname = {name:?}\nworktrees_dir = \"../{name}-wt\"\n\n\
             [tasks]\ndb_path = \"../{name}-db/tasks.db\"\nworktrees = [{name:?}]\n"
        );
        std::fs::write(dir.join("keitora.toml"), text).unwrap();
    }
    std::fs::write(dir.join("README.md"), "hi\n").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "init"]);
    dir.to_path_buf()
}

fn registry(th: &TestHome) -> UserConfig {
    UserConfig::load_from(&th.registry()).unwrap()
}

/// Project `key`'s config, as the home resolves it.
fn config(th: &TestHome, key: &str) -> keitora_tasks::ProjectConfig {
    keitora_tasks::effective_config(&registry(th).projects[key], &th.path_roots()).unwrap()
}

/// `pc`'s tracked worktrees as the picker sends them, without `drop`.
fn entries_without(pc: &keitora_tasks::ProjectConfig, drop: &str) -> Vec<WorktreeEntry> {
    pc.worktree_entries()
        .into_iter()
        .filter(|e| e.name != drop)
        .map(|e| WorktreeEntry {
            name: e.name.clone(),
            path: e
                .path
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
        })
        .collect()
}

#[test]
fn onboarding_a_project_makes_it_active() {
    let (th, b) = test_backend(&World::standard(), None);
    let dir = repo(&th.root().join("repos").join("newproj"), "newproj", true);
    let p = block_on(b.onboard_project(&dir.to_string_lossy())).unwrap();
    assert_eq!(p.name, "newproj", "the registry key, for the picker");
    let reg = registry(&th);
    assert!(reg.projects.contains_key("newproj"));
    assert_eq!(reg.active.as_deref(), Some("newproj"));
    let current = block_on(b.current_project()).unwrap().unwrap();
    assert_eq!(current.name, "newproj");
}

/// A legacy `task-config.json` in the repo of a project registered without a
/// `keitora.toml` (as the `keitora` CLI registers one) is offered, imported into a committed
/// file and made active; once imported it is offered no more.
#[test]
fn a_legacy_config_in_a_registered_repo_is_found_and_imported() {
    // A file-less project's task DB resolves under the Keitora home: an isolated one.
    let _env = keitora_tasks::test_env::EnvOverride::isolated();
    let (th, b) = test_backend(&World::standard(), None);
    let dir = repo(&th.root().join("repos").join("old-game"), "old-game", false);
    let shared = dir.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    let db = shared.join("tasks.db");
    std::fs::write(&db, b"").unwrap();
    let legacy = shared.join("task-config.json");
    std::fs::write(
        &legacy,
        format!(
            "{{\"db_path\": \"{}\", \"archive_days\": 30, \"log_retention_days\": 90, \
             \"worktrees\": [\"old-game\"]}}",
            db.display().to_string().replace('\\', "\\\\")
        ),
    )
    .unwrap();
    let mut user = registry(&th);
    user.register("old-game", dir.clone());
    #[allow(clippy::disallowed_methods)] // the test plays the keitora CLI on its Test home
    user.save_to(&th.registry()).unwrap();

    let found = block_on(b.detect_legacy()).unwrap().expect("offered");
    assert_eq!(Path::new(&found), legacy);
    let p = block_on(b.migrate_legacy()).unwrap().expect("imported");
    assert!(dir.join("keitora.toml").is_file(), "a committed file");
    let reg = registry(&th);
    assert_eq!(reg.active.as_deref(), Some(p.name.as_str()));
    assert_eq!(block_on(b.detect_legacy()).unwrap(), None, "offered once");
    assert_eq!(block_on(b.migrate_legacy()).unwrap(), None);
}

#[test]
fn worktrees_are_created_set_and_discovered() {
    let (th, b) = test_backend(&World::standard(), None);
    let made = block_on(b.create_worktree("proj", "delta")).unwrap();
    assert_eq!(made, "delta");
    let pc = config(&th, "proj");
    assert!(pc.worktrees().contains(&"delta".to_string()));
    let found = block_on(b.discover_worktrees(&pc.root.to_string_lossy())).unwrap();
    assert!(
        found.iter().any(|c| c.name == "delta" && c.already_tracked),
        "{found:?}"
    );
    // Untrack it again.
    block_on(b.set_worktrees("proj", entries_without(&pc, "delta"))).unwrap();
    let pc = config(&th, "proj");
    assert!(!pc.worktrees().contains(&"delta".to_string()));
}

/// A worktree dropped from the picker's list leaves the registry; its folder stays on
/// disk with what it held.
#[test]
fn set_worktrees_drops_an_entry_without_touching_its_folder() {
    let (th, b) = test_backend(&World::standard(), None);
    let pc = config(&th, "proj");
    let dir = pc.worktree_path("alpha");
    assert!(dir.is_dir(), "{dir:?}");
    let held: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    block_on(b.set_worktrees("proj", entries_without(&pc, "alpha"))).unwrap();
    assert!(!config(&th, "proj")
        .worktrees()
        .contains(&"alpha".to_string()));
    assert!(dir.is_dir(), "the folder stays");
    let still: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(still, held);
}

/// A path-less entry from the picker stays path-less in the registry.
#[test]
fn a_path_less_worktree_entry_stays_path_less() {
    let (th, b) = test_backend(&World::standard(), None);
    let dir = repo(&th.root().join("repos").join("pro"), "pro", true);
    block_on(b.onboard_project(&dir.to_string_lossy())).unwrap();
    let names: Vec<WorktreeEntry> = vec![WorktreeEntry {
        name: "pro".into(),
        path: String::new(),
    }];
    block_on(b.set_worktrees("pro", names)).unwrap();
    let stored = registry(&th).projects["pro"].worktrees.clone().unwrap();
    assert_eq!(stored, [keitora_tasks::WorktreeEntry::name_only("pro")]);
}

/// A removed worktree's session closes once the registry no longer tracks it; a removal
/// whose registry write is refused keeps the session.
#[test]
fn removing_a_worktree_closes_its_session_after_the_registry_write() {
    let host = Arc::new(FakeHost::default());
    let (th, b) = test_backend(&World::standard(), Some(&host));
    block_on(b.session_launch("proj-core", "alpha", false)).unwrap();
    let map = b.session_map().unwrap();
    assert!(map.get("proj", "alpha").is_some());
    let pc = config(&th, "proj");
    let keep = entries_without(&pc, "alpha");

    // Refused: the registry holds a key this build would drop.
    let text = std::fs::read_to_string(th.registry()).unwrap();
    std::fs::write(th.registry(), format!("from_a_newer_build = true\n{text}")).unwrap();
    let m = unavailable(block_on(b.set_worktrees("proj", keep.clone())));
    assert!(m.contains("from_a_newer_build"), "{m}");
    assert!(map.get("proj", "alpha").is_some(), "the session stays");

    std::fs::write(th.registry(), text).unwrap();
    host.clear();
    block_on(b.set_worktrees("proj", keep)).unwrap();
    assert!(!config(&th, "proj")
        .worktrees()
        .contains(&"alpha".to_string()));
    assert!(map.get("proj", "alpha").is_none(), "its session closed");
    assert!(
        host.calls().iter().any(|c| c.starts_with("close ")),
        "{:?}",
        host.calls()
    );
}

/// A fresh install: no registry yet, so the home opens empty with no lane. Add project
/// writes the registry (its folder made), the project shows, and its terminal waits for the
/// next start.
#[test]
fn a_fresh_install_opens_empty_adds_a_project_and_waits_a_restart_for_its_terminal() {
    // A file-less project's task DB resolves under the Keitora home: an isolated one.
    let _env = keitora_tasks::test_env::EnvOverride::isolated();
    let th = TestHome::temp(&World::standard());
    std::fs::remove_file(th.registry()).unwrap();
    let home = Home::new(&th.run_settings().unwrap()).unwrap();
    assert!(home.lanes_pending());
    let b = quiet(home, Arc::new(RecordingOpener::default()));
    assert!(block_on(b.current_project()).unwrap().is_none());
    let dir = repo(&th.root().join("repos").join("my-game"), "my-game", false);
    let p = block_on(b.onboard_project(&dir.to_string_lossy())).unwrap();
    assert_eq!(p.name, "my-game");
    let reg = registry(&th);
    assert!(reg.projects.contains_key("my-game"));
    assert_eq!(reg.active.as_deref(), Some("my-game"));
    assert_eq!(
        unavailable(block_on(b.session_launch("my-game", "main", false))),
        crate::real::LANES_PENDING
    );
}
