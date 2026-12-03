//! Drive requests on the user's real projects: the app serves a worktree's driver
//! (`keitora send`, `read`) into an agent running in that worktree's shell, only while no
//! other Keitora app holds their `status.db`
//! ([`crate::real::Home::live_requests_open`], read again before each row).
//!
//! - A row is the app's only when it is fresh (filed within the drive age) and for a
//!   worktree the app runs a shell in. Every other row is left exactly as it is, for the
//!   user's Keitora: not noted, not claimed, never expired or swept.
//! - Of the app's rows: a `reset` or `wake` is refused (the app never starts or
//!   restarts the user's agent), as is a waking `send` to a shell with no agent, and a
//!   `swap` without the live flows (the transfer it confirms runs only with them); any
//!   other row for a shell with no agent, or a `send` into a worktree without Keitora's
//!   hooks (a `wait` would never see its turn end), waits with why; the rest are served,
//!   whichever agent (Claude, Codex or Antigravity) runs there. A swap is served by
//!   [`super::drive_swap`]: the app confirms it and runs its live transfer.
//! - Each id is recorded in the app's data folder before it is claimed and cleared once
//!   it is resolved, so a later run refuses only its own leftovers, never another app's.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use keitora_core::drive::request::{parse_request, Parsed};
use keitora_tasks::{CliKind, DriveRequest, LocalStore};

use crate::real::State;
use keitora_surfaces::BackendError;

/// What the user-facing text calls the shell the app opens in each worktree.
pub(crate) const OWN_SHELL: &str = "shell";
/// The refusal of a waking `send` on real projects with no agent: only `wake` starts one.
pub(crate) const NO_AGENT_TO_WAKE: &str = "no agent runs in the worktree: run `keitora wake` first";
/// The refusal of a `reset` or `wake` where the live flows are absent (off Windows).
pub(crate) const NO_AGENT_LAUNCH: &str = "Keitora can't launch agents on this platform";
/// The refusal of a leftover a crashed run claimed (a home's sweep says the same).
pub(crate) const LEFTOVER: &str = crate::flows::drive_serve::LEFTOVER;
/// Why the drive banner's actions are refused on real projects while an app runs.
pub(crate) const APP_RUNNING: &str =
    "your Keitora app is running: take over, pause or release this drive there";
/// Why a swap confirmed on real projects is refused when an app started meanwhile.
pub(crate) const APP_RUNNING_SWAP: &str = "your Keitora app is running: swap there";

/// What a pass does with a pending row on real projects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Live {
    /// Not the app's: untouched.
    Leave,
    /// The app's, not now: noted with why, never claimed.
    Wait(String),
    /// The app's, never: claimed and refused.
    Refuse(String),
    /// Served (judged, claimed, decided) like a home's.
    Take,
}

/// The facts a row is judged on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Facts {
    /// Filed within the drive age.
    pub fresh: bool,
    /// For a worktree the app runs a shell in.
    pub own: bool,
    /// That shell runs the worktree's agent.
    pub agent: bool,
    /// The worktree has Keitora's Stop hook for that agent.
    pub hooks: bool,
    /// The home runs the transfer on its live lanes (the live flows), which a swap needs.
    pub flows: bool,
}

/// Pure: what a pass does with the row `req` (its kind and payload) given `facts`.
pub(crate) fn judge(req: &DriveRequest, facts: Facts) -> Live {
    if !facts.fresh || !facts.own {
        return Live::Leave;
    }
    let wt = &req.worktree;
    // What can never be served is refused at once, agent or not.
    let parsed = match parse_request(&req.kind, &req.payload) {
        Ok(p) => p,
        Err(e) => return Live::Refuse(e),
    };
    match &parsed {
        // A reset or wake starts the agent itself: it needs the live flows, never an agent
        // already there.
        Parsed::Restart { .. } if !facts.flows => return Live::Refuse(NO_AGENT_LAUNCH.into()),
        Parsed::Restart { .. } => return Live::Take,
        Parsed::Swap { .. } if !facts.flows => {
            return Live::Refuse(crate::flows::drive::NO_SWAP.into())
        }
        Parsed::Send { wake: true, .. } if !facts.agent => {
            return Live::Refuse(NO_AGENT_TO_WAKE.into())
        }
        _ => {}
    }
    if !facts.agent {
        return Live::Wait(format!("waiting for an agent in @{wt}'s {OWN_SHELL}"));
    }
    if matches!(parsed, Parsed::Send { .. }) && !facts.hooks {
        return Live::Wait(format!(
            "Keitora's hooks aren't installed in @{wt}, so a wait couldn't see the turn end"
        ));
    }
    Live::Take
}

/// What a pass does with `req` of the project resolved as `name` (registered as the key in
/// `project`), at `now`.
pub(crate) fn decision(
    state: &State,
    name: &str,
    project: Option<&(String, keitora_tasks::ProjectConfig)>,
    req: &DriveRequest,
    now: chrono::DateTime<chrono::Utc>,
) -> Live {
    let wt = req.worktree.as_str();
    let fresh = crate::tasks::filed_within(
        &req.created_at,
        now,
        keitora_tasks::DRIVE_REQUEST_MAX_AGE_SECS,
    );
    // An old row is the user's Keitora's: nothing more is looked up for it.
    if !fresh {
        return Live::Leave;
    }
    let own = project.is_some_and(|(key, _)| state.session_gen(key, wt).is_some());
    let cli = project.and_then(|(key, _)| state.cli_of(key, wt));
    // Antigravity's hooks are the user's global file, never a home's.
    let agy_hooks = (cli == Some(CliKind::Antigravity))
        .then(|| state.home().tools().user_home())
        .flatten()
        .map(|home| {
            crate::health::agy_hooks_file(&home, state.home().host().antigravity_config.clone())
        });
    // Facts that cost a process lookup or a file read are only gathered for a row that
    // could be the app's.
    let facts = Facts {
        fresh,
        own,
        flows: state.guard.require_flows("swapping a worktree").is_ok(),
        agent: fresh && own && state.runs_agent_lane(name, wt),
        hooks: fresh
            && own
            && project.is_some_and(|(_, config)| {
                stop_hook_installed(&config.worktree_path(wt), cli, agy_hooks.as_deref())
            }),
    };
    judge(req, facts)
}

/// Whether the worktree at `dir` has Keitora's Stop hook for `cli` (the one a `wait`
/// finishes on): in its `.claude/settings.local.json` for Claude, its `.codex/hooks.json`
/// for Codex, and for Antigravity under Keitora's key of the global hooks file `agy_hooks`
/// (every worktree's, as Keitora installs it; `None`: not known, so not installed).
pub(crate) fn stop_hook_installed(
    dir: &Path,
    cli: Option<CliKind>,
    agy_hooks: Option<&Path>,
) -> bool {
    let read = |file: PathBuf| -> Option<serde_json::Value> {
        serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()
    };
    match cli {
        Some(CliKind::Claude) => read(dir.join(".claude").join("settings.local.json"))
            .and_then(|v| v.pointer("/hooks/Stop").cloned())
            .and_then(|stop| stop.as_array().cloned())
            .is_some_and(|entries| entries.iter().any(keitora_core::hooks::claude::is_ours)),
        Some(CliKind::Codex) => read(dir.join(".codex").join("hooks.json"))
            .and_then(|v| v.pointer("/hooks/Stop").cloned())
            .and_then(|stop| stop.as_array().cloned())
            .is_some_and(|entries| entries.iter().any(keitora_core::hooks::codex::is_ours)),
        Some(CliKind::Antigravity) => agy_hooks
            .and_then(|file| read(file.to_path_buf()))
            .and_then(|v| {
                v.get(keitora_core::hooks::antigravity::HOOK_NAME)?
                    .get("Stop")?
                    .as_array()
                    .cloned()
            })
            .is_some_and(|handlers| handlers.iter().any(|h| h["command"].is_string())),
        None => false,
    }
}

/// The user's task store at `db`, opened writable only if it already exists on this build's
/// schema (never created, never migrated).
pub(crate) fn open_store(db: &Path) -> Result<LocalStore, BackendError> {
    LocalStore::open_existing(db).map_err(|e| BackendError::Failed(e.to_string()))
}

/// The ids this app claimed and hasn't resolved yet, one `<id>\t<db>` per line in its
/// data folder.
#[derive(Clone)]
pub(crate) struct Claims {
    file: PathBuf,
}

impl Claims {
    pub(crate) fn at(file: PathBuf) -> Claims {
        Claims { file }
    }

    fn read(&self) -> Vec<(i64, String)> {
        std::fs::read_to_string(&self.file)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (id, db) = l.split_once('\t')?;
                Some((id.parse().ok()?, db.to_string()))
            })
            .collect()
    }

    /// Replace the file whole, so a crash never leaves half.
    fn write(&self, rows: &[(i64, String)]) -> std::io::Result<()> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text: String = rows
            .iter()
            .map(|(id, db)| format!("{id}\t{db}\n"))
            .collect();
        keitora_tasks::write_atomic(&self.file, text.as_bytes())
    }

    fn key(db: &Path) -> String {
        db.to_string_lossy().into_owned()
    }

    /// Held across each read-and-rewrite of the file: the serving thread records ids while
    /// each swap's waiter forgets its own, and an unserialized rewrite drops the other's.
    fn edit() -> MutexGuard<'static, ()> {
        static EDIT: Mutex<()> = Mutex::new(());
        EDIT.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Record `id` of `db`, once it is claimed (best effort).
    pub(crate) fn add(&self, db: &Path, id: i64) {
        let _edit = Self::edit();
        let mut rows = self.read();
        rows.push((id, Self::key(db)));
        let _ = self.write(&rows);
    }

    /// Forget `id` of `db` once it is resolved (or handed back).
    pub(crate) fn remove(&self, db: &Path, id: i64) {
        let _edit = Self::edit();
        let key = Self::key(db);
        let rows: Vec<_> = self
            .read()
            .into_iter()
            .filter(|(i, d)| !(*i == id && *d == key))
            .collect();
        let _ = self.write(&rows);
    }

    /// Forget `id` of `db` once the row reads settled in `local`: a failed write leaves it
    /// claimed, for the next start to refuse.
    pub(crate) fn forget_if_settled(&self, db: &Path, local: &LocalStore, id: i64) {
        let settled = local
            .drive_request_get(id)
            .ok()
            .flatten()
            .is_some_and(|r| !in_flight(&r.status));
        if settled {
            self.remove(db, id);
        }
    }

    /// Whether any of `db`'s ids is recorded.
    pub(crate) fn has(&self, db: &Path) -> bool {
        let key = Self::key(db);
        self.read().iter().any(|(_, d)| *d == key)
    }

    /// Refuse every recorded id of `db` an earlier run left in flight (running, or a swap
    /// waiting for its confirm), and forget them all.
    pub(crate) fn sweep(&self, db: &Path, local: &LocalStore) {
        let _edit = Self::edit();
        let key = Self::key(db);
        let (mine, rest): (Vec<_>, Vec<_>) = self.read().into_iter().partition(|(_, d)| *d == key);
        for (id, _) in mine {
            let left = local
                .drive_request_get(id)
                .ok()
                .flatten()
                .is_some_and(|r| in_flight(&r.status));
            if left {
                let _ = local.drive_request_resolve(id, "refused", LEFTOVER, "");
            }
        }
        let _ = self.write(&rest);
    }
}

/// Whether a row reading `status` is still claimed: running, or a swap waiting for its
/// confirm.
pub(crate) fn in_flight(status: &str) -> bool {
    matches!(status, "running" | "pending_confirm")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(kind: &str, payload: serde_json::Value) -> DriveRequest {
        DriveRequest {
            id: 1,
            kind: kind.into(),
            worktree: "alpha".into(),
            requested_by: "proj".into(),
            payload: payload.to_string(),
            queue: false,
            status: "pending".into(),
            reason: String::new(),
            result: String::new(),
            created_at: String::new(),
            resolved_at: None,
            seen_at: None,
            wait_reason: String::new(),
            wait_reason_at: None,
        }
    }

    const ALL: Facts = Facts {
        fresh: true,
        own: true,
        agent: true,
        hooks: true,
        flows: true,
    };

    #[test]
    fn only_a_fresh_row_for_the_app_s_own_shell_is_touched() {
        let send = req("send", serde_json::json!({ "text": "go" }));
        assert_eq!(judge(&send, ALL), Live::Take);
        for facts in [
            Facts {
                fresh: false,
                ..ALL
            },
            Facts { own: false, ..ALL },
            Facts {
                fresh: false,
                own: false,
                agent: false,
                hooks: false,
                flows: false,
            },
        ] {
            assert_eq!(judge(&send, facts), Live::Leave, "{facts:?}");
        }
    }

    /// A reset or wake is taken with the permission to launch agents (agent or not: a wake
    /// is for a lane with none) and refused without it; a waking send with no agent is
    /// refused (only `wake` starts one).
    #[test]
    fn a_relaunch_needs_the_agents_permission_and_a_shell_with_no_agent_waits() {
        let bare = Facts {
            agent: false,
            hooks: false,
            ..ALL
        };
        let no_flows = Facts {
            flows: false,
            ..ALL
        };
        for (kind, payload) in [
            ("reset", serde_json::json!({})),
            ("wake", serde_json::json!({})),
        ] {
            assert_eq!(judge(&req(kind, payload.clone()), ALL), Live::Take);
            assert_eq!(
                judge(&req(kind, payload.clone()), bare),
                Live::Take,
                "no agent yet"
            );
            assert_eq!(
                judge(&req(kind, payload), no_flows),
                Live::Refuse(NO_AGENT_LAUNCH.into())
            );
        }
        let bare = Facts {
            agent: false,
            ..ALL
        };
        let waking = req("send", serde_json::json!({ "text": "go", "wake": true }));
        assert_eq!(judge(&waking, bare), Live::Refuse(NO_AGENT_TO_WAKE.into()));
        assert_eq!(
            judge(&waking, ALL),
            Live::Take,
            "awake already: a plain send"
        );
        let send = req("send", serde_json::json!({ "text": "go" }));
        assert!(matches!(judge(&send, bare), Live::Wait(w) if w.contains("an agent in @alpha")));
        let read = req("read", serde_json::json!({ "lines": 10 }));
        assert!(
            matches!(judge(&read, bare), Live::Wait(_)),
            "no bare shell read"
        );
    }

    #[test]
    fn what_can_never_be_served_is_refused_even_with_no_agent() {
        let bare = Facts {
            agent: false,
            flows: false,
            ..ALL
        };
        let swap = req("swap", serde_json::json!({ "to": "codex" }));
        assert_eq!(
            judge(&swap, bare),
            Live::Refuse(crate::flows::drive::NO_SWAP.into()),
            "no live flows: a swap can never run"
        );
        let bad = req("send", serde_json::json!({}));
        assert!(
            matches!(judge(&bad, bare), Live::Refuse(_)),
            "a malformed payload"
        );
    }

    /// A swap needs the live flows (refused at once without them), then an agent in the
    /// shell (waits without one); it waits for no turn, so the hooks are never asked for.
    #[test]
    fn a_swap_needs_the_live_flows_and_an_agent_but_no_hooks() {
        let swap = req("swap", serde_json::json!({ "to": "codex" }));
        let no_flows = Facts {
            flows: false,
            ..ALL
        };
        assert_eq!(
            judge(&swap, no_flows),
            Live::Refuse(crate::flows::drive::NO_SWAP.into())
        );
        let bare = Facts {
            agent: false,
            ..ALL
        };
        assert!(
            matches!(judge(&swap, bare), Live::Wait(w) if w.contains("an agent in @alpha")),
            "{:?}",
            judge(&swap, bare)
        );
        assert_eq!(judge(&swap, ALL), Live::Take);
        let no_hooks = Facts {
            hooks: false,
            ..ALL
        };
        assert_eq!(judge(&swap, no_hooks), Live::Take, "no turn to wait for");
        // Still nothing for a row that isn't the app's.
        let theirs = Facts { own: false, ..ALL };
        assert_eq!(judge(&swap, theirs), Live::Leave);
        // The live flows admit a relaunch too.
        assert_eq!(judge(&req("reset", serde_json::json!({})), ALL), Live::Take);
    }

    #[test]
    fn a_send_without_the_hooks_waits_but_a_read_is_served() {
        let no_hooks = Facts {
            hooks: false,
            ..ALL
        };
        let send = req("send", serde_json::json!({ "text": "go" }));
        assert!(matches!(judge(&send, no_hooks), Live::Wait(w) if w.contains("hooks")));
        let read = req("read", serde_json::json!({ "lines": 10 }));
        assert_eq!(judge(&read, no_hooks), Live::Take);
    }

    #[test]
    fn the_stop_hook_is_read_from_the_agent_s_own_worktree_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();
        assert!(!stop_hook_installed(dir, Some(CliKind::Claude), None));
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        let ours = keitora_core::hooks::claude::merged_hooks_settings(
            serde_json::json!({}),
            r"C:\Users\x\bin\keitora.exe",
        );
        std::fs::write(
            dir.join(".claude").join("settings.local.json"),
            ours.to_string(),
        )
        .unwrap();
        assert!(stop_hook_installed(dir, Some(CliKind::Claude), None));
        assert!(!stop_hook_installed(dir, Some(CliKind::Codex), None));
        assert!(!stop_hook_installed(dir, Some(CliKind::Antigravity), None));
        assert!(!stop_hook_installed(dir, None, None));
    }

    /// Antigravity's Stop hook is Keitora's key in the global hooks file (another key's, or
    /// the file missing or unreadable, is not), whatever the worktree holds.
    #[test]
    fn antigravity_s_stop_hook_is_read_from_the_global_hooks_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("wt");
        std::fs::create_dir_all(&dir).unwrap();
        let file = tmp.path().join("gemini").join("config").join("hooks.json");
        let agy = Some(CliKind::Antigravity);
        assert!(!stop_hook_installed(&dir, agy, Some(&file)), "no file");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let theirs = serde_json::json!({
            "herdr": { "Stop": [{ "type": "command", "command": "herdr-hook" }] }
        });
        std::fs::write(&file, theirs.to_string()).unwrap();
        assert!(!stop_hook_installed(&dir, agy, Some(&file)), "another key");
        std::fs::write(&file, "{not json").unwrap();
        assert!(!stop_hook_installed(&dir, agy, Some(&file)), "unreadable");
        std::fs::remove_file(&file).unwrap();
        keitora_core::hooks::antigravity::apply_hooks_at(
            &file,
            cfg!(windows),
            Some(r"C:\Users\x\bin\keitora.exe"),
            true,
        )
        .unwrap();
        assert!(stop_hook_installed(&dir, agy, Some(&file)));
        assert!(!stop_hook_installed(&dir, agy, None), "the file not known");
        assert!(!stop_hook_installed(
            &dir,
            Some(CliKind::Claude),
            Some(&file)
        ));
    }

    /// No row is refused for its agent any more: a send into an Antigravity worktree is
    /// judged on the same facts as any other, under either identity (no agent-named text).
    #[test]
    fn a_send_into_any_agent_is_judged_on_the_same_facts() {
        let send = req("send", serde_json::json!({ "text": "go" }));
        assert_eq!(judge(&send, ALL), Live::Take);
        let no_hooks = Facts {
            hooks: false,
            ..ALL
        };
        assert!(matches!(judge(&send, no_hooks), Live::Wait(w) if w.contains("hooks")));
    }

    #[test]
    fn claims_are_recorded_and_cleared_per_store() {
        let tmp = tempfile::TempDir::new().unwrap();
        let claims = Claims::at(tmp.path().join("data").join("drive-claims.txt"));
        let db = tmp.path().join("tasks.db");
        let other = tmp.path().join("other.db");
        claims.add(&db, 7);
        claims.add(&other, 9);
        assert!(claims.has(&db));
        claims.remove(&db, 7);
        assert!(!claims.has(&db));
        assert!(claims.has(&other), "another store's ids stay");
    }

    /// The serving thread records ids while swap waiters forget theirs: no id recorded and
    /// not forgotten is ever lost to another thread's write.
    #[test]
    fn concurrent_records_and_forgets_lose_no_id() {
        let tmp = tempfile::TempDir::new().unwrap();
        let claims = Claims::at(tmp.path().join("data").join("drive-claims.txt"));
        let db = tmp.path().join("tasks.db");
        std::thread::scope(|s| {
            for t in 0..4i64 {
                let (claims, db) = (&claims, &db);
                s.spawn(move || {
                    for i in 0..40 {
                        let kept = t * 1000 + i;
                        claims.add(db, kept);
                        claims.add(db, kept + 500);
                        claims.remove(db, kept + 500);
                    }
                });
            }
        });
        let mut ids: Vec<i64> = claims.read().into_iter().map(|(id, _)| id).collect();
        ids.sort_unstable();
        let want: Vec<i64> = (0..4i64)
            .flat_map(|t| (0..40).map(move |i| t * 1000 + i))
            .collect();
        assert_eq!(ids, want);
    }

    /// The sweep refuses this run's recorded ids still running or waiting for a swap's
    /// confirm, leaves a pending one and every id it didn't record, and forgets the store's
    /// ids.
    #[test]
    fn the_sweep_refuses_recorded_rows_left_running_or_awaiting_a_confirm() {
        let tmp = tempfile::TempDir::new().unwrap();
        let claims = Claims::at(tmp.path().join("data").join("drive-claims.txt"));
        let db = tmp.path().join("tasks.db");
        #[allow(clippy::disallowed_methods)] // a test's own temp store
        let local = LocalStore::open(&db.to_string_lossy()).unwrap();
        local.drive_bind("proj", "alpha", None, false).unwrap();
        let add = || {
            let to = serde_json::json!({ "to": "codex" });
            local
                .drive_request_add("swap", "alpha", "proj", &to, false)
                .unwrap()
                .id
        };
        let running = add();
        assert!(local.drive_request_begin(running).unwrap());
        let confirm = add();
        assert!(local.drive_request_begin(confirm).unwrap());
        assert!(local.drive_request_await_confirm(confirm).unwrap());
        let theirs = add();
        assert!(local.drive_request_begin(theirs).unwrap());
        assert!(local.drive_request_await_confirm(theirs).unwrap());
        let pending = add();
        for id in [running, confirm, pending] {
            claims.add(&db, id);
        }
        claims.sweep(&db, &local);
        let row = |id| local.drive_request_get(id).unwrap().unwrap();
        for id in [running, confirm] {
            let r = row(id);
            assert_eq!(
                (r.status.as_str(), r.reason.as_str()),
                ("refused", LEFTOVER)
            );
        }
        assert_eq!(
            row(theirs).status,
            "pending_confirm",
            "not recorded: not ours"
        );
        assert_eq!(row(pending).status, "pending");
        assert!(!claims.has(&db));
    }
}
