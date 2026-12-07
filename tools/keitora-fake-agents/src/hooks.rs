//! A pane launch's session hooks: the rows an agent with Keitora's hooks installed writes
//! through `keitora session <state>`, written by the fake itself into its own Test home's
//! task store.
//!
//! - [`Hooks::open`] refuses (and the agent carries on without hooks) unless the pane's
//!   `KEITORA_HOME` and `KEITORA_CONFIG_HOME` are absolute and are, once canonical, the
//!   Test home's own `home` and `config` folders, neither lies in a live Keitora home, and
//!   `KEITORA_PROJECT` is unset. Only then is the live-path guard (armed in a workspace
//!   test build by feature unification) disarmed, as the CLI disarms it.
//! - The project is read from the Test home's registry file only (never a cwd walk, a git
//!   call or a migration): a registered project inside the Test home with its own
//!   `keitora.toml`, with exactly one worktree whose folder is the cwd. That worktree's name
//!   is the session row's, and every path its project resolves to (its task store among
//!   them) must lie inside the Test home.
//! - Each call opens the store, writes, and drops it (checking the store again), so the
//!   file is never held. Every write goes through `LocalStore::record_hook_event`, the
//!   recorder `keitora session` calls, so a Stop writes its reply before the state exactly
//!   as the CLI does; the fake has no payload, so its events carry no session or turn id.
//!   Any failure is appended to `<name>.hooks` beside the fake; a hook never breaks its
//!   agent.
//! - Like an agent's herdr integration, it also reports its state to the terminal server
//!   that runs its pane (`HERDR_BIN_PATH pane report-agent HERDR_PANE_ID`, from the pane's
//!   own env, so never another server): idle, working, then idle again. That server's agent
//!   prompt only types into an agent it sees idle.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use keitora_tasks::path_key::{disk_key, is_within};
use keitora_tasks::{HookEvent, HookReply, LocalStore, UserConfig};

/// Where hook failures are logged: `<name>.hooks` beside the fake.
pub(crate) struct HookLog(PathBuf);

impl HookLog {
    pub(crate) fn new(dir: &Path, name: &str) -> Self {
        Self(dir.join(format!("{name}.hooks")))
    }

    fn note(&self, what: &str) {
        use std::io::Write as _;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.0)
        {
            let _ = writeln!(f, "{what}");
        }
    }
}

/// Whether `a` and `b` are the same path, once both are canonical.
pub(crate) fn same(a: &Path, b: &Path) -> bool {
    disk_key(a) == disk_key(b)
}

/// Whether `p` is absolute and lies in `base` (or is it), once both are canonical.
pub(crate) fn within(p: &Path, base: &Path) -> bool {
    p.is_absolute() && is_within(&disk_key(p), &disk_key(base))
}

/// Why `vars` aren't the Test home's own Keitora folders, if they aren't. `live` is where the
/// user's live Keitora state lives.
pub(crate) fn env_refusal(
    root: &Path,
    home: Option<&Path>,
    config: Option<&Path>,
    project: bool,
    live: &[PathBuf],
) -> Option<String> {
    if project {
        return Some("KEITORA_PROJECT is set".into());
    }
    for (name, value, want) in [
        ("KEITORA_HOME", home, root.join("home")),
        ("KEITORA_CONFIG_HOME", config, root.join("config")),
    ] {
        let Some(value) = value else {
            return Some(format!("{name} is unset"));
        };
        if !value.is_absolute() {
            return Some(format!("{name} {} is not absolute", value.display()));
        }
        if !same(value, &want) {
            return Some(format!("{name} {} is not the Test home's", value.display()));
        }
        if live.iter().any(|l| within(value, l) || within(l, value)) {
            return Some(format!("{name} {} is a live home", value.display()));
        }
    }
    None
}

/// The longest a state report to the pane's server may take.
const REPORT_DEADLINE: Duration = Duration::from_secs(3);

/// The session rows of one pane launch: written to its lane's store, or (when they can't
/// be written safely) nowhere.
pub(crate) struct Hooks {
    /// The pane's own terminal server's CLI and the pane, when the pane has them, and the
    /// agent's name; where its state is reported.
    herdr: Option<(PathBuf, String, String)>,
    root: PathBuf,
    /// The task store and the worktree's name.
    lane: Option<(PathBuf, String)>,
    log: HookLog,
    /// The wall-clock second of the last `idle` written.
    last_idle: Option<u64>,
}

impl Hooks {
    /// The hooks of the agent run in `cwd` inside the Test home at `root`; ones that write
    /// nothing (the reason logged) when its rows can't be written safely.
    pub(crate) fn open(root: &Path, cwd: &Path, name: &str, log: HookLog) -> Hooks {
        let lane = Self::lane(root, cwd);
        if let Err(why) = &lane {
            log.note(&format!("no hooks: {why}"));
        }
        // Only the pane's own server, inside this Test home: never a server an inherited
        // variable names elsewhere.
        let socket_inside =
            std::env::var_os("HERDR_SOCKET_PATH").is_some_and(|s| within(Path::new(&s), root));
        let herdr = match (
            std::env::var_os("HERDR_BIN_PATH"),
            std::env::var("HERDR_PANE_ID"),
        ) {
            (Some(bin), Ok(pane))
                if socket_inside && Path::new(&bin).is_file() && !pane.is_empty() =>
            {
                Some((PathBuf::from(bin), pane, name.to_string()))
            }
            _ => None,
        };
        Hooks {
            herdr,
            root: root.to_path_buf(),
            lane: lane.ok(),
            log,
            last_idle: None,
        }
    }

    fn lane(root: &Path, cwd: &Path) -> Result<(PathBuf, String), String> {
        let var = |n: &str| std::env::var_os(n).map(PathBuf::from);
        let home = var("KEITORA_HOME");
        let config = var("KEITORA_CONFIG_HOME");
        let project = std::env::var_os("KEITORA_PROJECT").is_some();
        if let Some(why) = env_refusal(
            root,
            home.as_deref(),
            config.as_deref(),
            project,
            &keitora_tasks::live_homes(),
        ) {
            return Err(why);
        }
        keitora_tasks::allow_live_paths();
        // The checked `KEITORA_CONFIG_HOME` is this folder.
        let registry = root.join("config").join("keitora").join("keitora.toml");
        lane(root, &registry, cwd)
    }

    /// The session started: `idle`, as a session-start hook records it.
    pub(crate) fn start(&mut self) {
        self.idle(None);
        self.report("idle");
    }

    /// Report `state` to the pane's terminal server, as an agent's herdr integration does;
    /// a failure is logged, never raised.
    fn report(&self, state: &str) {
        let Some((bin, pane, agent)) = &self.herdr else {
            return;
        };
        let out = std::process::Command::new(bin)
            .args(["pane", "report-agent", pane])
            .args([
                "--source",
                "keitora-fake-agents",
                "--agent",
                agent,
                "--state",
                state,
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        let mut child = match out {
            Ok(c) => c,
            Err(e) => return self.log.note(&format!("report {state}: {e}")),
        };
        // Bounded: a server that doesn't answer never holds up the agent.
        let since = std::time::Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return,
                Ok(Some(status)) => return self.log.note(&format!("report {state}: {status}")),
                Ok(None) if since.elapsed() >= REPORT_DEADLINE => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return self.log.note(&format!("report {state}: timed out"));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => return self.log.note(&format!("report {state}: {e}")),
            }
        }
    }

    /// A prompt was submitted: `busy`.
    pub(crate) fn prompt(&mut self) {
        self.write("busy", |local, me| record(local, me, &event("busy", None)));
        self.report("working");
    }

    /// The turn ended with `reply`: the reply (one turn), then `idle`.
    pub(crate) fn stop(&mut self, reply: &str) {
        self.idle(Some(reply));
        self.report("idle");
    }

    /// The agent exited: `offline`.
    pub(crate) fn end(&mut self) {
        self.write("offline", |local, me| {
            record(local, me, &event("offline", None))
        });
    }

    /// `idle`, after recording `reply` when a turn ended, in another wall-clock second than
    /// the last `idle` (a reader that compares the row's one-second heartbeat sees it move):
    /// within the same second, it sleeps to the next one.
    fn idle(&mut self, reply: Option<&str>) {
        let now = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
        };
        let t = now();
        if self.last_idle == Some(t.as_secs()) {
            std::thread::sleep(
                Duration::from_secs(1) - Duration::from_nanos(t.subsec_nanos().into()),
            );
        }
        self.write("idle", |local, me| record(local, me, &event("idle", reply)));
        self.last_idle = Some(now().as_secs());
    }

    /// Open the store (checked inside the Test home), run `f`, drop the store; nothing when
    /// these hooks write nowhere.
    fn write(&self, what: &str, f: impl FnOnce(&LocalStore, &str) -> Result<(), String>) {
        let Some((db, me)) = &self.lane else {
            return;
        };
        let done = if within(db, &self.root) {
            open_store(db).and_then(|local| f(&local, me))
        } else {
            Err(format!("{} is outside the Test home", db.display()))
        };
        if let Err(e) = done {
            self.log.note(&format!("{what}: {e}"));
        }
    }
}

/// The event the fake's hook for `state` reports, ending a turn with `reply` when given.
/// The fake reads no payload, so it never names a session or a turn.
fn event<'a>(state: &'a str, reply: Option<&'a str>) -> HookEvent<'a> {
    HookEvent {
        state,
        session_id: None,
        reply: reply.map(|message| HookReply {
            message,
            turn_id: None,
        }),
    }
}

/// Record `event` for `me` through the recorder the CLI uses.
fn record(local: &LocalStore, me: &str, event: &HookEvent<'_>) -> Result<(), String> {
    local
        .record_hook_event(me, event)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[allow(clippy::disallowed_methods)] // a store checked inside this Test home
fn open_store(db: &Path) -> Result<LocalStore, String> {
    LocalStore::open(&db.to_string_lossy()).map_err(|e| e.to_string())
}

/// The task store and worktree name of the lane at `cwd`, from the Test home's registry at
/// `registry`: exactly one worktree of a registered project inside `root` with its own
/// `keitora.toml`, every path of whose project (its task store among them) lies inside
/// `root`. Its `~` paths resolve under the Test home's own folders (`home`, `config` and
/// `user` under `root`), never the user's; the live-path guard is off in this process only
/// once its env passed [`env_refusal`].
fn lane(root: &Path, registry: &Path, cwd: &Path) -> Result<(PathBuf, String), String> {
    let user = UserConfig::load_from(registry).map_err(|e| format!("the registry: {e}"))?;
    let roots = keitora_tasks::PathRoots::under(root);
    let mut found = Vec::new();
    for (key, pref) in &user.projects {
        if !within(&pref.path, root) || !pref.path.join("keitora.toml").is_file() {
            continue;
        }
        let Ok(pc) = keitora_tasks::effective_config(pref, &roots) else {
            continue;
        };
        for name in pc.worktrees() {
            if same(&pc.worktree_path(&name), cwd) {
                found.push((key, pc.clone(), name));
            }
        }
    }
    match found.len() {
        1 => {
            let (key, pc, me) = found.remove(0);
            let mut paths = pc.referenced_paths(&user);
            paths.push(("task DB".into(), pc.tasks.db_path.clone()));
            match paths.into_iter().find(|(_, p)| !within(p, root)) {
                Some((what, path)) => Err(format!(
                    "{key}: {what} {} is outside the Test home",
                    path.display()
                )),
                None => Ok((pc.tasks.db_path, me)),
            }
        }
        0 => Err(format!("no registered worktree is {}", cwd.display())),
        _ => Err(format!("more than one worktree is {}", cwd.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_tasks::{SqliteBackend, TaskBackend};

    #[test]
    fn only_the_test_home_s_own_folders_pass() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("th");
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("config")).unwrap();
        let home = root.join("home");
        let config = root.join("config");
        let ok = |h: &Path, c: &Path, p: bool, live: &[PathBuf]| {
            env_refusal(&root, Some(h), Some(c), p, live)
        };
        assert_eq!(ok(&home, &config, false, &[]), None);
        // `..` that lands back on the folder is the folder.
        let round = root.join("home").join("..").join("home");
        assert_eq!(ok(&round, &config, false, &[]), None);
        assert!(ok(&home, &config, true, &[])
            .unwrap()
            .contains("KEITORA_PROJECT"));
        assert!(ok(Path::new("home"), &config, false, &[])
            .unwrap()
            .contains("not absolute"));
        assert!(ok(&root, &config, false, &[])
            .unwrap()
            .contains("not the Test home's"));
        assert!(ok(&home, &config, false, std::slice::from_ref(&root))
            .unwrap()
            .contains("live home"));
        assert!(env_refusal(&root, None, Some(&config), false, &[])
            .unwrap()
            .contains("unset"));
    }

    /// What a hook leaves for `me`, heartbeat and timestamps aside: state, active task,
    /// session id, and the reply's turn and message.
    type Rows = (
        Option<(String, Option<i64>)>,
        Option<String>,
        Option<(i64, String)>,
    );

    fn rows(db: &Path, me: &str) -> Rows {
        let local = open_store(db).unwrap();
        let row = local
            .sessions_list()
            .unwrap()
            .into_iter()
            .find(|s| s.worktree == me)
            .map(|s| (s.state, s.current_task_id));
        let sid = local.session_ids().unwrap().get(me).cloned();
        let reply = local
            .session_reply_get(me)
            .unwrap()
            .map(|r| (r.turn, r.last_message));
        (row, sid, reply)
    }

    /// A task claimed by `me` in the store at `db`.
    fn claim(db: &Path, me: &str) -> i64 {
        futures::executor::block_on(async {
            let b = SqliteBackend::open(&db.to_string_lossy()).unwrap();
            let t = b.create(me, "work", "", "normal", &[], None).await.unwrap();
            b.claim(t.id, me).await.unwrap();
            t.id
        })
    }

    /// A project whose task store and worktrees sit under `~/.keitora` resolves them under
    /// the Test home's own Keitora home.
    #[test]
    fn a_lane_s_keitora_paths_resolve_under_the_test_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("th");
        let repo = root.join("repos").join("proj");
        let alpha = root.join("home").join("proj").join("alpha");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&alpha).unwrap();
        std::fs::write(
            repo.join("keitora.toml"),
            "[project]
name = \"proj\"
worktrees_dir = \"~/.keitora/proj\"

             [tasks]
db_path = \"~/.keitora/proj/tasks.db\"
worktrees = [\"alpha\"]
",
        )
        .unwrap();
        let registry = root.join("config").join("keitora").join("keitora.toml");
        std::fs::create_dir_all(registry.parent().unwrap()).unwrap();
        let mut user = UserConfig::default();
        user.projects
            .insert("proj".into(), keitora_tasks::ProjectRef::new(repo));
        #[allow(clippy::disallowed_methods)] // this test's own registry
        user.save_to(&registry).unwrap();
        let (db, me) = lane(&root, &registry, &alpha).unwrap();
        assert_eq!(me, "alpha");
        assert!(
            db.starts_with(root.join("home").join("proj")),
            "{}",
            db.display()
        );
    }

    #[test]
    fn fake_and_cli_write_the_same_rows() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("th");
        std::fs::create_dir_all(&root).unwrap();
        let fake_db = root.join("tasks.db");
        let cli_db = tmp.path().join("cli.db");
        let me = "alpha";
        open_store(&fake_db).unwrap();
        open_store(&cli_db).unwrap();
        let task = claim(&fake_db, me);
        assert_eq!(claim(&cli_db, me), task);

        let mut hooks = Hooks {
            herdr: None,
            root: root.clone(),
            lane: Some((fake_db.clone(), me.to_string())),
            log: HookLog::new(tmp.path(), "fake"),
            last_idle: None,
        };
        type Step = (fn(&mut Hooks), HookEvent<'static>);
        let steps: [Step; 5] = [
            (|h| h.prompt(), event("busy", None)),
            (|h| h.stop("hello"), event("idle", Some("hello"))),
            (|h| h.prompt(), event("busy", None)),
            (|h| h.stop(""), event("idle", Some(""))),
            (|h| h.end(), event("offline", None)),
        ];
        let cli = open_store(&cli_db).unwrap();
        for (n, (hook, event)) in steps.into_iter().enumerate() {
            hook(&mut hooks);
            cli.record_hook_event(me, &event).unwrap();
            let got = rows(&fake_db, me);
            assert_eq!(got, rows(&cli_db, me), "step {n}");
            assert_eq!(got.1, None, "step {n}: the fake names no session");
            assert_eq!(got.0.unwrap().1, Some(task), "step {n}: the active task");
        }
        assert_eq!(rows(&fake_db, me).2, Some((2, String::new())));
        assert!(!tmp.path().join("fake.hooks").exists(), "no hook failed");
    }
}
