//! A pane launch writes its worktree's session rows into its own Test home's task store, as
//! an agent with Keitora's hooks installed does, and nothing anywhere else: run here from a
//! cleared env on a Test home (a registered project with its own `keitora.toml`), with no
//! herdr and no app.
#![allow(clippy::disallowed_methods)] // tests of a crate that is its own process: they read their environment
#![cfg(windows)]

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use keitora_surfaces::World;
use keitora_tasks::LocalStore;
use keitora_test_home::{FakeSource, TestHome};

const FAKE: &str = env!("CARGO_BIN_EXE_keitora-fake-agents");
const KEY: &str = "proj";
const MAIN: &str = "proj";

/// A Test home at `<parent>/th` with one registered project, `proj`, whose task store is
/// `db_path` (relative to its repo), and the fake agents in its `bin`: its root, and the
/// pane env a run on it hands a pane (its launch environment, taken before the case's
/// config is written, less the system keys a pane launch doesn't need).
fn test_home(parent: &Path, db_path: &str) -> (PathBuf, Vec<(String, OsString)>) {
    let mut world = World::standard();
    world.projects.retain(|p| p.key == KEY);
    world.sessions.clear();
    world.workflows.clear();
    world.tasks.clear();
    world.deps.clear();
    world.drives.clear();
    world.active = Some(KEY.into());
    let th = TestHome::create(&parent.join("th"), &world).unwrap();
    th.install_fake_agents(FakeSource::Exe(FAKE.into()))
        .unwrap();
    let env = th
        .launch_env()
        .unwrap()
        .into_iter()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v))
        .filter(|(k, _)| !["PATHEXT", "ComSpec", "SystemDrive"].contains(&k.as_str()))
        .collect();
    // The project's config, with the task store the case asks for.
    std::fs::write(
        th.root().join("repos").join(MAIN).join("keitora.toml"),
        format!(
            "[project]\nname = \"proj-core\"\nworktrees_dir = \"../proj-wt\"\n\n\
             [tasks]\ndb_path = {db_path:?}\nworktrees = [\"proj\"]\n"
        ),
    )
    .unwrap();
    (th.root().to_path_buf(), env)
}

/// The fake run as `claude` in the project's main worktree, with exactly `env`, fed `stdin`.
fn run(root: &Path, env: &[(String, OsString)], stdin: &str) -> Output {
    let mut child = Command::new(root.join("bin/claude.exe"))
        .current_dir(root.join("repos").join(MAIN))
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    child.wait_with_output().unwrap()
}

fn store(root: &Path) -> LocalStore {
    LocalStore::open_read_only(&root.join("home/proj/tasks.db").to_string_lossy()).unwrap()
}

fn state_of(root: &Path) -> Option<String> {
    store(root)
        .sessions_list()
        .unwrap()
        .into_iter()
        .find(|s| s.worktree == MAIN)
        .map(|s| s.state)
}

fn only_entries(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn each_prompt_is_a_turn_and_exit_goes_offline() {
    let parent = tempfile::TempDir::new().unwrap();
    let (root, env) = test_home(parent.path(), "../../home/proj/tasks.db");
    let out = run(
        &root,
        &env,
        "hello\r\r\x1b[200~echo first\nsecond\x1b[201~\rexit\r",
    );
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("first\r\nsecond\r\nclaude>"), "{text:?}");

    let reply = store(&root).session_reply_get(MAIN).unwrap().unwrap();
    assert_eq!(
        reply.turn, 2,
        "one turn per prompt, none for the empty Enter"
    );
    assert_eq!(reply.last_message, "first\nsecond");
    assert_eq!(state_of(&root).as_deref(), Some("offline"));
    assert!(
        !root.join("bin/claude.hooks").exists(),
        "{:?}",
        std::fs::read_to_string(root.join("bin/claude.hooks"))
    );
    assert_eq!(only_entries(parent.path()), ["th"]);
}

#[test]
fn a_started_agent_reads_idle_and_end_of_input_writes_nothing_more() {
    let parent = tempfile::TempDir::new().unwrap();
    let (root, env) = test_home(parent.path(), "../../home/proj/tasks.db");
    let out = run(&root, &env, "");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(state_of(&root).as_deref(), Some("idle"));
    assert!(store(&root).session_reply_get(MAIN).unwrap().is_none());
}

/// A case's pane env, made from the Test home's own.
type EnvOf<'a> = Box<dyn Fn(Vec<(String, OsString)>) -> Vec<(String, OsString)> + 'a>;

/// Each refusal writes no row (nor anything outside the Test home), says why beside the fake,
/// and the agent still answers.
#[test]
fn an_env_or_store_that_isn_t_the_test_home_s_own_writes_nothing() {
    let outside = tempfile::TempDir::new().unwrap();
    let elsewhere = outside.path().join("tasks.db");
    let cases: Vec<(&str, EnvOf, String)> = vec![
        (
            "a home outside the Test home",
            Box::new(|mut env| {
                env.retain(|(k, _)| k != "KEITORA_HOME");
                env.push(("KEITORA_HOME".into(), outside.path().into()));
                env
            }),
            "../../home/proj/tasks.db".into(),
        ),
        (
            "a relative config home",
            Box::new(|mut env| {
                env.retain(|(k, _)| k != "KEITORA_CONFIG_HOME");
                env.push(("KEITORA_CONFIG_HOME".into(), "config".into()));
                env
            }),
            "../../home/proj/tasks.db".into(),
        ),
        (
            "a project named by the env",
            Box::new(|mut env| {
                env.push(("KEITORA_PROJECT".into(), "proj".into()));
                env
            }),
            "../../home/proj/tasks.db".into(),
        ),
        (
            "a task store outside the Test home",
            Box::new(|env| env),
            elsewhere.to_string_lossy().into_owned(),
        ),
    ];
    for (what, env, db) in cases {
        let parent = tempfile::TempDir::new().unwrap();
        let (root, own) = test_home(parent.path(), &db);
        let out = run(&root, &env(own), "echo still here\rexit\r");
        assert!(out.status.success(), "{what}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("still here"),
            "{what}: {out:?}"
        );
        assert!(
            !root.join("home/proj/tasks.db").exists(),
            "{what}: a store was written"
        );
        let why = std::fs::read_to_string(root.join("bin/claude.hooks")).unwrap_or_default();
        assert!(why.contains("no hooks"), "{what}: {why:?}");
        assert_eq!(only_entries(parent.path()), ["th"], "{what}");
        assert!(only_entries(outside.path()).is_empty(), "{what}");
    }
}
