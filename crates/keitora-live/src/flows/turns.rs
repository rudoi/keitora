//! Drive turns: each poll pass that holds the home's `status.db` lease reads the app server's `agent list` once, derives every
//! hosted lane's view, steps each driven lane's [`TurnMemory`] and records its finished
//! turns in the project's `drive_turns` (`drive_turn_insert`), so `keitora wait` and
//! `read --last` read app-recorded turns.
//!
//! - Every home with a status file runs one; the app that holds the home's lease records
//!   the turns, and the Stop hook still answers `keitora wait` beside them.
//! - A delivery is judged only when its baseline names this server ([`Baseline::server`]);
//!   a synthetic or another app's delivery is left to the hook, and its lane is not
//!   stepped while it is open (reported by [`TurnEngine::unjudged`]).
//! - A lost lease, or a new one, forgets every lane's memory: the next owner starts from
//!   what it sees.
//! - The pass's views ([`TurnEngine::views`]) are what a status publisher writes rows from.
//!
//! [`Baseline::server`]: keitora_tasks::Baseline

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use keitora_core::locks::lock;
use keitora_core::session::SessionKey;
use keitora_core::status::derive::{derive, DeriveInput};
use keitora_core::status::model::{
    key_health_of, read_rows, AgentObs, KeyMemory, ProjectEvidence, View,
};
use keitora_core::status::turns::{
    turn_health_of, NoTranscript, StepOut, TranscriptSource, TurnInput, TurnInsert, TurnMemory,
    TurnReply,
};
use keitora_tasks::LocalStore;

use crate::real::State;

/// The status file's lease, as the turn engine needs it.
pub(crate) trait TurnLease {
    /// This app holds the lease now.
    fn owned(&self) -> bool;
    /// Counts the leases taken: a change means the lease was lost (and maybe taken again).
    fn generation(&self) -> u64;
}

impl TurnLease for crate::status::StatusLink {
    fn owned(&self) -> bool {
        keitora_core::health::FindingSink::lease(self)
            == keitora_core::status::publisher::LeaseState::Owned
    }
    fn generation(&self) -> u64 {
        keitora_core::health::FindingSink::generation(self)
    }
}

/// Finished transcript lookups, by token.
type Lookups = Arc<Mutex<HashMap<u64, Result<TurnReply, &'static str>>>>;

#[derive(Default)]
struct Inner {
    /// The lease generation the memory below belongs to.
    lease: Option<u64>,
    memory: HashMap<SessionKey, KeyMemory>,
    turns: HashMap<SessionKey, TurnMemory>,
    next_token: u64,
    /// Task stores already pruned under this lease.
    pruned: HashSet<String>,
    at_ms: i64,
    /// How the last `agent list` read went: its wall ms, or why it failed.
    last_read: Option<Result<i64, String>>,
    /// Lanes whose project's evidence couldn't be read on the last pass: their turns aren't
    /// judged, so the hooks are the ones to read.
    no_evidence: HashSet<SessionKey>,
}

impl Inner {
    /// Forget every lane (the lease was lost, or is a new one). Lookup tokens keep counting,
    /// so a lookup still running from before never answers a new turn.
    fn forget(&mut self, lease: Option<u64>) {
        *self = Inner {
            lease,
            next_token: self.next_token,
            last_read: self.last_read.take(),
            ..Inner::default()
        };
    }
}

/// What the session views publisher and the health checks read of the last pass.
impl TurnEngine {
    /// The last pass's view of every hosted lane (sorted by key), and its wall time.
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn views(&self) -> (Vec<(SessionKey, View)>, i64) {
        let inner = lock(&self.inner);
        let mut views: Vec<_> = inner
            .memory
            .iter()
            .map(|(k, m)| (k.clone(), m.view.clone()))
            .collect();
        views.sort_by(|a, b| (&a.0.project, &a.0.worktree).cmp(&(&b.0.project, &b.0.worktree)));
        (views, inner.at_ms)
    }

    /// Whether `key`'s turn isn't this engine's to judge: an open delivery whose baseline
    /// names no server, or another one, or a project whose evidence couldn't be read on the
    /// last pass. Its turn is the Stop hook's to report.
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn unjudged(&self, key: &SessionKey) -> bool {
        unjudged_in(&lock(&self.inner), key)
    }

    /// The last pass as the status file publishes it, read under one lock: every hosted
    /// lane's view and whether its turn is unjudged, and how the `agent list` read went.
    pub(crate) fn published(&self) -> Published {
        let inner = lock(&self.inner);
        Published {
            views: inner
                .memory
                .iter()
                .map(|(k, m)| (k.clone(), (m.view.clone(), unjudged_in(&inner, k))))
                .collect(),
            last_read: inner.last_read.clone(),
        }
    }

    /// Each driven lane's turn health (recent completions, a delivery with no activity).
    pub(crate) fn turn_health(&self) -> Vec<(SessionKey, keitora_core::health::TurnHealth)> {
        turn_health_of(&lock(&self.inner).turns)
    }

    /// Each hosted lane's health facts from its memory (when its agent came up, how long
    /// herdr has reported it unknown, its pane).
    pub(crate) fn key_health(&self) -> Vec<(SessionKey, keitora_core::health::KeyHealth)> {
        key_health_of(&lock(&self.inner).memory)
    }

    /// How the last `agent list` read went: `None` before any, its wall ms when it
    /// answered, or why it failed.
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn last_read(&self) -> Option<Result<i64, String>> {
        lock(&self.inner).last_read.clone()
    }
}

/// Whether `key`'s turn isn't the engine's to judge, on its state: an open delivery whose
/// baseline names no server, or another one, or a project whose evidence couldn't be read on
/// the last pass.
fn unjudged_in(inner: &Inner, key: &SessionKey) -> bool {
    inner.no_evidence.contains(key)
        || inner
            .turns
            .get(key)
            .and_then(|t| t.delivery.as_ref())
            .is_some_and(|d| d.foreign)
}

/// What [`TurnEngine::published`] reads of the last pass.
pub(crate) struct Published {
    /// Every hosted lane's view, and whether its turn is unjudged.
    pub views: std::collections::BTreeMap<SessionKey, (View, bool)>,
    /// How the last `agent list` read went: its wall ms, or why it failed.
    pub last_read: Option<Result<i64, String>>,
}

#[cfg(test)]
impl TurnEngine {
    /// Set `key`'s turn memory as passes would have left it (the health monitor's tests).
    pub(crate) fn remember_turns(&self, key: SessionKey, turns: TurnMemory) {
        lock(&self.inner).turns.insert(key, turns);
    }

    /// Set `key`'s lane memory as a pass would have left it (the health monitor's tests).
    pub(crate) fn remember_lane(&self, key: SessionKey, memory: KeyMemory) {
        lock(&self.inner).memory.insert(key, memory);
    }

    /// Set how the last `agent list` read went (the health monitor's tests).
    pub(crate) fn remember_read(&self, read: Result<i64, String>) {
        lock(&self.inner).last_read = Some(read);
    }

    /// Mark `key`'s project evidence unread on the last pass, so its turn is unjudged (the
    /// health monitor's tests).
    pub(crate) fn remember_no_evidence(&self, key: SessionKey) {
        lock(&self.inner).no_evidence.insert(key);
    }
}

/// The app's turn tracker (see the module docs).
pub(crate) struct TurnEngine {
    inner: Mutex<Inner>,
    lookups: Lookups,
    transcripts: Arc<dyn TranscriptSource>,
    /// One writable handle per task store, reopened after a failed write.
    stores: Mutex<HashMap<String, LocalStore>>,
}

impl TurnEngine {
    pub(crate) fn new() -> TurnEngine {
        TurnEngine::with_transcripts(Arc::new(NoTranscript))
    }

    pub(crate) fn with_transcripts(transcripts: Arc<dyn TranscriptSource>) -> TurnEngine {
        TurnEngine {
            inner: Mutex::new(Inner::default()),
            lookups: Arc::default(),
            transcripts,
            stores: Mutex::new(HashMap::new()),
        }
    }

    /// One poll pass over `state` (see the module docs).
    pub(crate) fn pass(&self, state: &State, lease: &dyn TurnLease, now: Instant, now_ms: i64) {
        if !lease.owned() {
            lock(&self.inner).forget(None);
            return;
        }
        let Some(sessions) = state.sessions() else {
            return;
        };
        let lanes = sessions.map().all();
        let Ok(user) = state.load() else {
            return;
        };
        let configs: HashMap<String, keitora_tasks::ProjectConfig> =
            state.configs_by_key(&user).into_iter().collect();
        // Each hosted lane's project (by name) and its evidence, read once per project.
        let mut evidence: HashMap<String, ProjectEvidence> = HashMap::new();
        let mut keyed: Vec<(SessionKey, String)> = Vec::new();
        for ((reg, wt), b) in &lanes {
            let Some(pc) = configs.get(reg) else {
                continue;
            };
            // A name two registered projects share resolves to neither.
            let unique = crate::real::resolve_unique(&pc.project.name, configs.values(), |c| {
                c.project.name.as_str()
            });
            if unique.is_err() {
                continue;
            }
            let name = pc.project.name.clone();
            if !evidence.contains_key(&name) {
                let db = pc.tasks.db_path.clone();
                if let Ok(db_ev) = state.stores.with(&db, |rs| read_rows(&rs.store)) {
                    evidence.insert(
                        name.clone(),
                        ProjectEvidence {
                            db_path: db.to_string_lossy().into_owned(),
                            configured: Vec::new(),
                            rows: db_ev.rows,
                            drive: db_ev.drive,
                        },
                    );
                }
            }
            let key = SessionKey {
                project: name,
                worktree: wt.clone(),
            };
            keyed.push((key, b.pane().pane_id));
        }
        let agents: HashMap<String, AgentObs> = match sessions.host().agents() {
            Ok(list) => {
                lock(&self.inner).last_read = Some(Ok(now_ms));
                list.iter()
                    .map(|a| (a.pane_id.clone(), AgentObs::from_info(a)))
                    .collect()
            }
            // Nothing to judge against this pass: keep what we had.
            Err(e) => {
                lock(&self.inner).last_read = Some(Err(e.to_string()));
                return;
            }
        };
        let server = sessions.server_id();
        let generation = sessions.generation();
        let out = {
            let mut inner = lock(&self.inner);
            if inner.lease != Some(lease.generation()) {
                inner.forget(Some(lease.generation()));
            }
            self.step(
                &mut inner, &keyed, &agents, &evidence, &server, generation, now, now_ms,
            )
        };
        self.prune(&evidence);
        self.run_io(out);
    }

    /// Derive every lane, then step each driven one whose delivery (if any) is this
    /// server's.
    #[allow(clippy::too_many_arguments)]
    fn step(
        &self,
        inner: &mut Inner,
        lanes: &[(SessionKey, String)],
        agents: &HashMap<String, AgentObs>,
        evidence: &HashMap<String, ProjectEvidence>,
        server: &str,
        generation: keitora_core::server::Generation,
        now: Instant,
        now_ms: i64,
    ) -> StepOut {
        let mut out = StepOut::default();
        inner.no_evidence.clear();
        let mut memory = std::mem::take(&mut inner.memory);
        let mut old_turns = std::mem::take(&mut inner.turns);
        let mut results = lock(&self.lookups);
        for (key, pane) in lanes {
            let obs = agents.get(pane);
            let ev = evidence.get(&key.project);
            let hook = ev.and_then(|e| e.rows.get(&key.worktree));
            let derived = derive(&DeriveInput {
                obs,
                hook,
                prev: memory.get(key),
                launch_noted: None,
                generation,
                now,
                now_ms,
            });
            memory.insert(key.clone(), derived.memory);
            let Some(ev) = ev else {
                // No evidence this pass (an unreadable DB): keep what we had.
                if let Some(t) = old_turns.remove(key) {
                    inner.turns.insert(key.clone(), t);
                }
                inner.no_evidence.insert(key.clone());
                continue;
            };
            if !ev.drive.driven.contains(&key.worktree) {
                continue;
            }
            let mut tm = old_turns.remove(key).unwrap_or_default();
            let view = &memory[key].view;
            tm.step(
                &TurnInput {
                    key,
                    server: Some(server),
                    obs: obs.filter(|o| o.agent.is_some()),
                    view,
                    evidence: ev,
                    at: now,
                    at_ms: now_ms,
                },
                &mut results,
                &mut inner.next_token,
                &mut out,
            );
            inner.turns.insert(key.clone(), tm);
        }
        let pending: HashSet<u64> = inner
            .turns
            .values()
            .filter_map(|t| t.pending_reply.as_ref().map(|p| p.token))
            .collect();
        results.retain(|token, _| pending.contains(token));
        let hosted: HashSet<&SessionKey> = lanes.iter().map(|(k, _)| k).collect();
        memory.retain(|k, _| hosted.contains(k));
        inner.memory = memory;
        inner.at_ms = now_ms;
        out
    }

    /// Prune each task store's old turns once under this lease.
    fn prune(&self, evidence: &HashMap<String, ProjectEvidence>) {
        let due: Vec<String> = {
            let mut inner = lock(&self.inner);
            evidence
                .values()
                .map(|e| e.db_path.clone())
                .filter(|db| inner.pruned.insert(db.clone()))
                .collect()
        };
        for db in due {
            let _ = self.with_store(&db, |s| s.drive_turns_prune().map(|_| ()));
        }
    }

    /// Write `out`'s rows and start its transcript lookups off the poll.
    fn run_io(&self, out: StepOut) {
        for ins in &out.inserts {
            self.write(ins);
        }
        for l in out.lookups {
            let source = Arc::clone(&self.transcripts);
            let results = Arc::clone(&self.lookups);
            let _ = std::thread::Builder::new()
                .name("keitora-real-turn-reply".into())
                .spawn(move || {
                    let r = source.reply(&l.query);
                    lock(&results).insert(l.token, r);
                });
        }
    }

    /// One turn row into its project's store (which must exist), kept for the next pass
    /// when the write fails.
    fn write(&self, ins: &TurnInsert) {
        let wt = &ins.key.worktree;
        if !Path::new(&ins.db_path).is_file() {
            self.with_turns(&ins.key, |t| t.written(ins));
            return;
        }
        match self.with_store(&ins.db_path, |s| s.drive_turn_insert(&ins.row())) {
            Ok(_) => {
                self.with_turns(&ins.key, |t| {
                    t.written(ins);
                    t.push_note(ins.note());
                });
            }
            Err(e) => {
                if self.with_turns(&ins.key, |t| t.write_failed(ins)) == Some(true) {
                    eprintln!("keitora-app: couldn't record @{wt}'s turn (will retry): {e}");
                }
            }
        }
    }

    fn with_store<T>(
        &self,
        db: &str,
        f: impl FnOnce(&LocalStore) -> keitora_tasks::Result<T>,
    ) -> keitora_tasks::Result<T> {
        let mut stores = lock(&self.stores);
        if !stores.contains_key(db) {
            let store = LocalStore::open_existing(Path::new(db))?;
            stores.insert(db.to_string(), store);
        }
        let r = f(&stores[db]);
        if r.is_err() {
            stores.remove(db);
        }
        r
    }

    fn with_turns<T>(&self, key: &SessionKey, f: impl FnOnce(&mut TurnMemory) -> T) -> Option<T> {
        lock(&self.inner).turns.get_mut(key).map(f)
    }
}
