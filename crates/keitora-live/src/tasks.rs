//! The board's task calls on the real backend: the active project's task store, read
//! read-only, and written through [`State::task_store_for_write`].
//!
//! A write creates a missing task DB, opens one on this build's schema, and migrates one on
//! another schema only when this build owns the managed `keitora` CLI (the CLI on PATH is
//! then this build's, so the migration locks no one out); otherwise it is refused in the
//! schema check's words ([`write_open`]).
//!
//! Dispatch always reserves the task on the lane, and types the task's dispatch steps into the lane's
//! session only when that session runs on the home's own server, its pane runs the
//! worktree's agent, and it can take input now (see [`dispatch_gate`]); otherwise the task
//! waits there, queued. Typing into a bare shell would run the text, so a shell alone never
//! takes one (`sessions::pane_io`). The rendering, the step loop and the outcome mapping are
//! shared (`keitora_tasks::dispatch`). Writes run one at a time on the
//! backend's worker, so the reserve, the typing and the audit row are one critical section.
//!
//! The CLI's dispatch requests (`keitora task dispatch` rows in a project's task DB) go
//! through the same apply in request mode, served by the poll on the worker
//! ([`serve_dispatch_requests`]). They are served
//! only while no other Keitora app holds the `status.db`; a request is taken
//! only for a lane whose pane runs an agent, and one older than [`REQUEST_MAX_AGE_SECS`] is
//! refused as expired. A request for a bare-shell lane is left as filed.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures::executor::block_on;
use keitora_core::locks::lock;
use keitora_core::session::SessionKey;
use keitora_core::transfer::PaneError;
use keitora_surfaces::rules::{dispatch_gate, Gate};
use keitora_surfaces::tasks::{
    BoardSnapshot, ClaimOutcome, ClaimResult, DispatchOutcome, DoneResult, Priority, Task,
    TaskDetail, TaskUpdatePatch, ALREADY_DISPATCHED,
};
use keitora_surfaces::ActiveTask;
use keitora_surfaces::{BackendError, APP_ACTOR};
use keitora_tasks::{
    dispatch::{
        inject_steps, injection_outcome, not_ready_refusal, queued_reason, render_steps,
        request_miss_reason, request_outcome, request_refusal, transfer_refusal,
        unknown_worktree_refusal, DispatchContext, Injection, INTER_STEP_DELAY,
        REQUEST_MAX_AGE_SECS, SUBMIT_DELAY, TERMINATED_DETAIL,
    },
    BackendError as StoreError, ClaimOutcome as StoreClaim, ListFilter, LocalStore, ProjectConfig,
    ReserveOutcome, SqliteBackend, TaskBackend, TaskUpdate, WorktreeSession, TASK_DETAIL_LOG_LIMIT,
};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::poll::Parsed;
use crate::real::{active_config, map_one, open_task_db, resolve_unique, State};

/// A store error as the board's: a refusal is `Invalid`, in the store's own words.
fn err(e: StoreError) -> BackendError {
    match e {
        StoreError::NotFound(id) => BackendError::NotFound(format!("task #{id}")),
        StoreError::Conflict(m) => BackendError::Invalid(m),
        StoreError::Unavailable(m) => BackendError::Unavailable(m),
        other => BackendError::Failed(other.to_string()),
    }
}

/// A store value as the model's. A value that doesn't map fails the call: a task never
/// silently drops off the board.
fn map<T: DeserializeOwned>(v: &impl Serialize) -> Result<T, BackendError> {
    map_one(v).ok_or_else(|| BackendError::Failed("a task value the board can't read".into()))
}

/// How a write opens a task DB, by what is at its path now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WriteOpen {
    /// Nothing there yet: the write creates it.
    Create,
    /// A DB on this build's schema.
    Current,
    /// A DB on another schema, migrated in place: this build owns the managed `keitora`
    /// CLI, so the CLI on PATH is this build's and reads the migrated DB.
    Migrate,
}

/// How a write opens the task DB at `db`: created when missing, opened on this build's
/// schema, migrated from another one only when this build owns the managed CLI
/// (`owns_cli`); otherwise refused in the schema check's own words, the DB left as it is.
pub(crate) fn write_open(db: &Path, owns_cli: bool) -> Result<WriteOpen, BackendError> {
    use keitora_tasks::existing::{probe_existing, ExistingDbError};
    match probe_existing(db) {
        Ok(()) => Ok(WriteOpen::Current),
        Err(ExistingDbError::Missing(_)) => Ok(WriteOpen::Create),
        Err(ExistingDbError::Schema { .. }) if owns_cli => Ok(WriteOpen::Migrate),
        Err(e @ ExistingDbError::Schema { .. }) => Err(BackendError::Unavailable(e.to_string())),
        Err(ExistingDbError::Sqlite(e)) => Err(BackendError::Failed(e.to_string())),
    }
}

/// The task store at `db` opened for writing, as [`write_open`] decides.
pub(crate) fn task_store_at(db: &Path, owns_cli: bool) -> Result<SqliteBackend, BackendError> {
    match write_open(db, owns_cli)? {
        WriteOpen::Current => SqliteBackend::open_existing(db).map_err(err),
        #[allow(clippy::disallowed_methods)] // creates or migrates only as write_open decided
        WriteOpen::Create | WriteOpen::Migrate => {
            SqliteBackend::open(&db.to_string_lossy()).map_err(err)
        }
    }
}

/// The request rows of the task DB at `db` opened for writing, as [`write_open`] decides.
pub(crate) fn request_store_at(db: &Path, owns_cli: bool) -> Result<LocalStore, BackendError> {
    match write_open(db, owns_cli)? {
        WriteOpen::Current => LocalStore::open_existing(db),
        #[allow(clippy::disallowed_methods)] // creates or migrates only as write_open decided
        WriteOpen::Create | WriteOpen::Migrate => LocalStore::open(&db.to_string_lossy()),
    }
    .map_err(|e| BackendError::Failed(e.to_string()))
}

fn empty_board(project: String) -> BoardSnapshot {
    BoardSnapshot {
        project,
        tasks: Vec::new(),
        reservations: Vec::new(),
    }
}

impl State {
    /// The active project's config when its task store is one this backend serves
    /// (SQLite: a GitHub-backed store reaches the network); `None` with no active project.
    fn task_project(&self) -> Result<Option<ProjectConfig>, BackendError> {
        let Some(config) = active_config(&self.view, &self.load()?) else {
            return Ok(None);
        };
        if config.tasks.backend != "sqlite" {
            return Err(BackendError::Unavailable(format!(
                "the {} task store is not served here",
                config.tasks.backend
            )));
        }
        Ok(Some(config))
    }

    /// The active project's task store opened read-only, with its config: the store is
    /// `None` before anything created the DB (no tasks).
    fn read_store(&self) -> Result<Option<(Option<SqliteBackend>, ProjectConfig)>, BackendError> {
        let Some(config) = self.task_project()? else {
            return Ok(None);
        };
        let db = &config.tasks.db_path;
        let store = if db.exists() {
            Some(SqliteBackend::open_read_only(db).map_err(err)?)
        } else {
            None
        };
        Ok(Some((store, config)))
    }

    /// The active project's task store opened for writing ([`State::task_store_for_write`]).
    /// `NotFound` with no active project.
    fn writable_store(&self) -> Result<(SqliteBackend, ProjectConfig), BackendError> {
        let config = self
            .task_project()?
            .ok_or_else(|| BackendError::NotFound("no active project".into()))?;
        let store = self.task_store_for_write(&config.tasks.db_path)?;
        Ok((store, config))
    }

    /// The task store at `db` opened for writing: created when missing, migrated only when
    /// this build owns the managed CLI ([`write_open`]).
    pub(crate) fn task_store_for_write(&self, db: &Path) -> Result<SqliteBackend, BackendError> {
        task_store_at(db, self.home().owns_cli())
    }

    /// The hook and request rows of the task DB at `db` opened for writing, as
    /// [`State::task_store_for_write`] opens its tasks.
    pub(crate) fn request_store_for_write(&self, db: &Path) -> Result<LocalStore, BackendError> {
        request_store_at(db, self.home().owns_cli())
    }

    /// `config`'s task store and its request rows, both opened for writing on the same DB.
    fn writable_request_stores(
        &self,
        config: &ProjectConfig,
    ) -> Result<(SqliteBackend, LocalStore), BackendError> {
        let db = &config.tasks.db_path;
        let store = self.task_store_for_write(db)?;
        let local = self.request_store_for_write(db)?;
        Ok((store, local))
    }

    /// The active project's task DB for a quick read through the backend's cached
    /// read-only handles; `None` with no active project.
    fn task_db(&self) -> Result<Option<PathBuf>, BackendError> {
        Ok(self.task_project()?.map(|c| c.tasks.db_path))
    }

    pub(crate) fn board(&self) -> Result<BoardSnapshot, BackendError> {
        let Some((store, config)) = self.read_store()? else {
            return Ok(empty_board(String::new()));
        };
        let project = config.project.name.clone();
        let Some(store) = store else {
            return Ok(empty_board(project));
        };
        let filter = ListFilter::default().or_archive_days(config.tasks.archive_days);
        let snap = block_on(store.board_snapshot(&filter)).map_err(err)?;
        Ok(BoardSnapshot {
            project,
            tasks: map(&snap.tasks)?,
            reservations: map(&snap.reservations)?,
        })
    }

    pub(crate) fn active_tasks_now(&self) -> Result<Vec<ActiveTask>, BackendError> {
        let Some(db) = self.task_db()? else {
            return Ok(Vec::new());
        };
        if !db.exists() {
            return Ok(Vec::new());
        }
        let rows = self
            .stores
            .with(&db, |r| r.store.active_tasks())
            .map_err(|e| BackendError::Failed(e.to_string()))?;
        map(&rows)
    }

    pub(crate) fn task_detail(&self, id: i64) -> Result<Option<TaskDetail>, BackendError> {
        let Some((Some(store), _)) = self.read_store()? else {
            return Ok(None);
        };
        let Some(task) = block_on(store.get(id)).map_err(err)? else {
            return Ok(None);
        };
        let deps = block_on(store.deps_tree(id)).map_err(err)?;
        let logs = block_on(store.logs(id, TASK_DETAIL_LOG_LIMIT)).map_err(err)?;
        Ok(Some(TaskDetail {
            task: map(&task)?,
            deps: map(&deps)?,
            logs: map(&logs)?,
        }))
    }
}

// ── Writes, each on the writable store of the active project ─────────────────

pub(crate) fn task_new(
    s: &State,
    title: &str,
    description: &str,
    priority: Priority,
    tags: &[String],
) -> Result<Task, BackendError> {
    let (store, _) = s.writable_store()?;
    let task = block_on(store.create(APP_ACTOR, title, description, priority.as_str(), tags, None))
        .map_err(err)?;
    map(&task)
}

pub(crate) fn task_update(s: &State, id: i64, patch: TaskUpdatePatch) -> Result<(), BackendError> {
    let upd = TaskUpdate {
        title: patch.title,
        description: patch.description,
        priority: patch.priority.map(|p| p.as_str().to_string()),
        status: patch.status.map(|st| st.as_str().to_string()),
        branch: patch.branch,
        pr_url: patch.pr_url,
    };
    if upd.is_empty() {
        return Err(BackendError::Invalid("nothing to update".into()));
    }
    let (store, _) = s.writable_store()?;
    block_on(store.update(id, APP_ACTOR, &upd)).map_err(err)
}

pub(crate) fn task_claim(s: &State, id: i64, actor: &str) -> Result<ClaimResult, BackendError> {
    let (store, _) = s.writable_store()?;
    let (outcome, task) = match block_on(store.claim(id, actor)).map_err(err)? {
        StoreClaim::Claimed(t) => (ClaimOutcome::Claimed, t),
        StoreClaim::AlreadyYours(t) => (ClaimOutcome::AlreadyYours, t),
        StoreClaim::ClaimedUnverified(t) => (ClaimOutcome::Unverified, t),
    };
    Ok(ClaimResult {
        outcome,
        task: map(&task)?,
    })
}

pub(crate) fn task_done(s: &State, id: i64, actor: &str) -> Result<DoneResult, BackendError> {
    let (store, _) = s.writable_store()?;
    let done = block_on(store.set_done(id, actor)).map_err(err)?;
    Ok(DoneResult {
        task: map(&done.task)?,
        unblocked: done.unblocked,
    })
}

pub(crate) fn task_unclaim(s: &State, id: i64, actor: &str) -> Result<(), BackendError> {
    let (store, _) = s.writable_store()?;
    block_on(store.unclaim(id, actor)).map_err(err)
}

/// Force-release a task as the app, recording the decision in the dispatch audit trail
/// under the lane it was held on, so a "sent" mark for that lane never outlives it.
pub(crate) fn task_release(s: &State, id: i64) -> Result<(), BackendError> {
    let (store, _) = s.writable_store()?;
    let lane = block_on(store.require(id))
        .map_err(err)?
        .assigned_to
        .unwrap_or_else(|| APP_ACTOR.to_string());
    block_on(store.release(id, APP_ACTOR)).map_err(err)?;
    block_on(store.dispatch_log_add(id, &lane, "released", "")).map_err(err)
}

pub(crate) fn task_delete(s: &State, id: i64) -> Result<(), BackendError> {
    let (store, _) = s.writable_store()?;
    block_on(store.delete(id)).map_err(err)
}

// ── Dispatch ─────────────────────────────────────────────────────────────────

/// How long a delivered dispatch holds its lane at most, waiting for the agent's turn to
/// show (the send settle timeout).
pub(crate) const SEND_SETTLE: Duration = Duration::from_secs(30);

/// A dispatch delivered to a lane: when, and the lane's hook row as it read then.
#[derive(Clone, Debug)]
pub(crate) struct Sent {
    at: Instant,
    state: String,
    heartbeat: String,
}

/// Pure: whether a dispatch `sent` into a lane still holds it at `now`, with the lane's row
/// reading `row`: until the agent's hook writes again (its row moves off the one read when
/// the dispatch was typed) or [`SEND_SETTLE`] passes. A later dispatch to the lane queues
/// meanwhile, so it never types into a turn that is just starting.
pub(crate) fn held(sent: &Sent, row: &WorktreeSession, now: Instant) -> bool {
    now.saturating_duration_since(sent.at) < SEND_SETTLE
        && row.state == sent.state
        && row.last_heartbeat == sent.heartbeat
}

/// The lanes a dispatch just typed into, by (resolved project, worktree).
#[derive(Default)]
pub(crate) struct SendHolds(Mutex<HashMap<(String, String), Sent>>);

impl SendHolds {
    /// Hold `worktree` of `project`, whose row read `row` when the dispatch was typed.
    pub(crate) fn mark(&self, project: &str, worktree: &str, row: &WorktreeSession, at: Instant) {
        let sent = Sent {
            at,
            state: row.state.clone(),
            heartbeat: row.last_heartbeat.clone(),
        };
        lock(&self.0).insert((project.to_string(), worktree.to_string()), sent);
    }

    /// Forget `worktree`'s hold: its agent was restarted, so what it was typed into is gone.
    pub(crate) fn clear(&self, project: &str, worktree: &str) {
        lock(&self.0).remove(&(project.to_string(), worktree.to_string()));
    }

    /// Whether a dispatch still holds the lane at `now`; a hold that ended is forgotten.
    pub(crate) fn settling(
        &self,
        project: &str,
        worktree: &str,
        row: &WorktreeSession,
        now: Instant,
    ) -> bool {
        let key = (project.to_string(), worktree.to_string());
        let mut holds = lock(&self.0);
        match holds.get(&key) {
            Some(sent) if held(sent, row, now) => true,
            Some(_) => {
                holds.remove(&key);
                false
            }
            None => false,
        }
    }
}

/// Pure: the detail recorded for an injection's final write result: empty on success; for
/// a terminated lane, how to recover; else the refusal's own words.
pub(crate) fn injection_detail(result: &Result<(), PaneError>, terminated: bool) -> String {
    match result {
        Ok(()) => String::new(),
        Err(_) if terminated => TERMINATED_DETAIL.to_string(),
        Err(e) => e.to_string(),
    }
}

/// A lane as a dispatch reads it, before anything is reserved.
struct Lane {
    gate: Gate,
    terminated: bool,
    /// Its session row, as the rail shows it.
    row: Option<WorktreeSession>,
}

impl State {
    /// `worktree` of the active project `config` as a dispatch reads it now. Only a home with
    /// its own shell lanes ever has a lane that may be typed into, and only one whose pane
    /// runs the worktree's agent.
    fn dispatch_lane(&self, config: &ProjectConfig, worktree: &str) -> Lane {
        let project = &config.project.name;
        let reg = self.project_by_name(project).map(|(key, _)| key);
        let terminated = reg
            .as_deref()
            .is_some_and(|k| self.is_terminated(k, worktree));
        let live = self.dispatch_may_type()
            && reg
                .as_deref()
                .is_some_and(|k| self.session_gen(k, worktree).is_some());
        let row = self
            .load()
            .ok()
            .and_then(|user| self.session_rows(&user, config).ok())
            .and_then(|rows| rows.into_iter().find(|r| r.worktree == worktree));
        let settling = row.as_ref().is_some_and(|r| {
            self.dispatch_holds
                .settling(project, worktree, r, Instant::now())
        });
        let agent = live
            && reg
                .as_deref()
                .is_some_and(|k| self.pane_runs_agent(k, worktree));
        // The gate reads the row as the rail shows it.
        let shown: Option<keitora_surfaces::WorktreeSession> = row.as_ref().and_then(map_one);
        let gate = dispatch_gate(shown.as_ref(), live, agent, settling);
        Lane {
            gate,
            terminated,
            row,
        }
    }

    /// A drive send's view of `worktree`'s lane: the dispatch gate and its session row.
    pub(crate) fn drive_lane(
        &self,
        config: &ProjectConfig,
        worktree: &str,
    ) -> (Gate, Option<WorktreeSession>) {
        let lane = self.dispatch_lane(config, worktree);
        (lane.gate, lane.row)
    }

    /// Whether this home's sessions may ever be typed into: its own shell lanes.
    fn dispatch_may_type(&self) -> bool {
        self.home().real_projects()
    }

    /// Whether the app's own pane for `worktree` of the project resolved as `project`
    /// runs an agent now: a live binding whose foreground process is the worktree's registry
    /// CLI ([`State::pane_runs_agent`]). Real projects open a shell in every worktree, so a
    /// binding alone says nothing: a bare shell is not the app's to answer for.
    pub(crate) fn runs_agent_lane(&self, project: &str, worktree: &str) -> bool {
        self.project_by_name(project).is_some_and(|(key, _)| {
            self.session_gen(&key, worktree).is_some() && self.pane_runs_agent(&key, worktree)
        })
    }

    /// Type `task`'s dispatch steps into `worktree`'s session, rendered for the CLI the
    /// registry says it runs: the audit decision and the caller's answer, and the write's
    /// detail. The panes type only into a running session whose pane runs the worktree's
    /// agent CLI.
    fn inject(
        &self,
        config: &ProjectConfig,
        worktree: &str,
        task: &keitora_tasks::Task,
    ) -> (Injection, String) {
        let project = &config.project.name;
        let cli = self
            .project_by_name(project)
            .and_then(|(key, _)| self.cli_of(&key, worktree))
            .unwrap_or(keitora_tasks::CliKind::Claude);
        let ctx = DispatchContext { task, worktree };
        let steps = render_steps(config.dispatch.steps_for(cli), &ctx);
        let key = SessionKey {
            project: project.clone(),
            worktree: worktree.to_string(),
        };
        let delay_ms = u32::try_from(SUBMIT_DELAY.as_millis()).unwrap_or(u32::MAX);
        let (result, sent_any) = inject_steps(&steps, INTER_STEP_DELAY, |line| {
            self.panes.write_line(&key, line, delay_ms)
        });
        let detail = injection_detail(&result, self.panes.is_terminated(&key));
        (
            injection_outcome(result.is_ok(), sent_any, worktree, &detail),
            detail,
        )
    }
}

/// Pure: why a board dispatch that types nothing stays queued on `worktree`: a bare shell
/// says no agent runs there (never "busy", which reads as a running
/// agent); anything else names the gate's reason.
pub(crate) fn queue_reason(gate: &Gate, worktree: &str, terminated: bool) -> String {
    match gate {
        Gate::NoAgent if !terminated => format!("no agent runs in {worktree} — reserved"),
        _ => queued_reason(worktree, terminated),
    }
}

/// Who is asking for a dispatch, which decides how strict the apply is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// A board drag or the card menu: the board already ran its lane rule, so the apply
    /// reserves and decides type-vs-queue.
    Board,
    /// A CLI dispatch request (`keitora task dispatch`): "send this task to that session
    /// now". Checked before anything is reserved; anything but a session that takes it now
    /// is refused, and a request that sends nothing leaves nothing reserved.
    Request,
}

/// Pure: a CLI request's refusal against the lane's [`Gate`], before anything is reserved:
/// the task's own refusals first, then the session's (`request_refusal` by the state the
/// gate read), then an unready session in its own words.
pub(crate) fn gated_request_refusal(
    task: Option<&keitora_tasks::TaskWithDeps>,
    task_id: i64,
    worktree: &str,
    configured: &[String],
    gate: &Gate,
) -> Option<String> {
    let state = match gate {
        Gate::Offline => "offline",
        Gate::NotIdle(state) => state.as_str(),
        Gate::Go | Gate::Starting | Gate::SendSettling | Gate::NoAgent => "idle",
    };
    request_refusal(task, task_id, worktree, configured, state).or_else(|| match gate {
        Gate::Starting => Some(not_ready_refusal(worktree, "starting")),
        Gate::SendSettling => Some(not_ready_refusal(
            worktree,
            "a send to it is still settling",
        )),
        Gate::NoAgent => Some(not_ready_refusal(worktree, "no agent runs in its shell")),
        Gate::Go | Gate::Offline | Gate::NotIdle(_) => None,
    })
}

/// Reserve the task to `worktree`, then type it into the lane's session when the lane can
/// take it now (the home's server runs it, its agent is idle, and no dispatch is still
/// settling into it); otherwise leave it queued there.
/// A refusal (an unknown lane, a lane mid-transfer, or the store's own: blocked, finished,
/// held elsewhere) comes before anything is reserved; once reserved the answer is never an
/// error (a retry would type it twice), and the audit row is best-effort.
pub(crate) fn dispatch(
    s: &State,
    worktree: &str,
    id: i64,
) -> Result<DispatchOutcome, BackendError> {
    let (store, config) = s.writable_store()?;
    apply(s, &store, &config, worktree, id, Mode::Board)
}

/// The body of [`dispatch`], shared with the CLI request serve ([`serve_dispatch_requests`])
/// so both go through one gate, one reserve, one inject and one audit trail, on `store` of
/// the project `config`.
fn apply(
    s: &State,
    store: &SqliteBackend,
    config: &ProjectConfig,
    worktree: &str,
    id: i64,
    mode: Mode,
) -> Result<DispatchOutcome, BackendError> {
    if mode == Mode::Board {
        if let Some(why) = unknown_worktree_refusal(worktree, &config.worktrees()) {
            return Err(BackendError::Invalid(why));
        }
    }
    let project = config.project.name.clone();
    if s.transfers.is_transferring(&project, worktree) {
        return Err(BackendError::Invalid(transfer_refusal(worktree)));
    }
    // Held from the gate read to the hold mark, as a drive send holds it.
    let _gate = lock(&s.send_gate);
    // Read before the reserve, so nothing is reserved on a refusal.
    let lane = s.dispatch_lane(config, worktree);
    // A request is refused up front; note whether the task was already reserved here (a
    // card queued on this lane), so a send that misses leaves it as it was.
    let mut reserved_before = false;
    if mode == Mode::Request {
        let twd = block_on(store.get(id)).map_err(err)?;
        if let Some(why) =
            gated_request_refusal(twd.as_ref(), id, worktree, &config.worktrees(), &lane.gate)
        {
            return Err(BackendError::Invalid(why));
        }
        reserved_before = twd.is_some_and(|t| t.task.assigned_to.as_deref() == Some(worktree));
    }
    let task = match block_on(store.dispatch_reserve(id, APP_ACTOR, worktree)).map_err(err)? {
        ReserveOutcome::AlreadyDispatched => {
            return Ok(DispatchOutcome {
                dispatched: true,
                reason: Some(ALREADY_DISPATCHED.to_string()),
            })
        }
        ReserveOutcome::Reserved(task) => task,
    };
    let (decision, detail, mut outcome) = match (&lane.gate, &lane.row) {
        (Gate::Go, Some(row)) => {
            let (injected, detail) = s.inject(config, worktree, &task);
            if injected.dispatched {
                s.dispatch_holds
                    .mark(&project, worktree, row, Instant::now());
            }
            let outcome = DispatchOutcome {
                dispatched: injected.dispatched,
                reason: injected.reason,
            };
            (injected.decision, detail, outcome)
        }
        (gate, _) => (
            "queued",
            String::new(),
            DispatchOutcome {
                dispatched: false,
                reason: Some(queue_reason(gate, worktree, lane.terminated)),
            },
        ),
    };
    if let Err(e) = block_on(store.dispatch_log_add(id, worktree, decision, &detail)) {
        eprintln!("keitora-app: {decision} #{id} on {worktree} but couldn't log it: {e}");
    }
    // A request that sent nothing leaves nothing behind: undo the reserve it made (a
    // partial inject reports dispatched and is kept, since the agent has input).
    // Best-effort, like the audit rows; the outcome stays not-dispatched either way.
    if mode == Mode::Request && !outcome.dispatched {
        if !reserved_before {
            let _ = block_on(store.release(id, APP_ACTOR));
            let _ = block_on(store.dispatch_log_add(id, worktree, "released", "nothing was sent"));
        }
        outcome.reason = Some(request_miss_reason(worktree, &detail, reserved_before));
    }
    Ok(outcome)
}

// ── CLI dispatch requests ────────────────────────────────────────────────────

/// `config` when its task store is SQLite.
fn sqlite_project(config: ProjectConfig) -> Result<ProjectConfig, BackendError> {
    if config.tasks.backend != "sqlite" {
        return Err(BackendError::Unavailable(format!(
            "the {} task store is not served here",
            config.tasks.backend
        )));
    }
    Ok(config)
}

/// Serve the pending CLI dispatch requests (`keitora task dispatch`) of the projects
/// resolved as `names`, oldest first, each through [`apply`] in request mode, and record
/// each outcome on its row. Only while no other
/// Keitora app holds the `status.db` ([`crate::real::Home::live_requests_open`]: that app
/// serves them then), on the backend's worker (so a request can't race a board dispatch). A
/// store with nothing to take or expire is never opened writable. Each request is taken with
/// a compare-and-set, so it runs once; rows older than [`REQUEST_MAX_AGE_SECS`] are refused
/// unprocessed. Only requests for a lane whose pane runs an agent are taken
/// ([`takes_request`]); a request for a bare-shell lane is left as filed. The caller has read
/// that the status.db is free; `parsed` is the registry and configs its tick read, which the
/// look for pending rows uses, and a project with one is resolved afresh before it is served.
pub(crate) fn serve_dispatch_requests(s: &State, parsed: &Parsed, names: &[String]) {
    for name in names {
        if !s.is_live() {
            return;
        }
        if let Err(e) = serve_project_requests(s, parsed, name) {
            eprintln!(
                "keitora-app: couldn't serve the dispatch requests of {name}: {}",
                e.message()
            );
        }
    }
}

/// Pure: whether a run takes a pending request for a worktree, filed at
/// `created_at` (SQLite's UTC `YYYY-MM-DD HH:MM:SS`), at `now`: only one for a lane whose
/// pane runs an agent (`agent`), filed less than [`REQUEST_MAX_AGE_SECS`] ago. A request for
/// a bare shell (or a worktree with no shell) is left exactly as filed: not claimed, not
/// answered, nothing reserved or logged; an older one is refused as expired.
pub(crate) fn takes_request(
    agent: bool,
    created_at: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    agent && filed_within(created_at, now, REQUEST_MAX_AGE_SECS)
}

/// Pure: whether a row filed at `created_at` (SQLite's UTC `YYYY-MM-DD HH:MM:SS`) is under
/// `max_secs` old at `now`; an unreadable time is not.
pub(crate) fn filed_within(
    created_at: &str,
    now: chrono::DateTime<chrono::Utc>,
    max_secs: i64,
) -> bool {
    let Ok(at) = chrono::NaiveDateTime::parse_from_str(created_at, "%Y-%m-%d %H:%M:%S") else {
        return false;
    };
    let age = now.naive_utc().signed_duration_since(at).num_seconds();
    (0..max_secs).contains(&age)
}

fn serve_project_requests(s: &State, parsed: &Parsed, name: &str) -> Result<(), BackendError> {
    let (_, ticked) = resolve_unique(name, &parsed.configs, |(_, c)| c.project.name.as_str())?;
    let db = sqlite_project(ticked.clone())?.tasks.db_path;
    // Whether another Keitora app now holds the status.db (it owns the requests then).
    let shut = || !s.home().live_requests_open();
    // Only the requests for lanes whose pane runs an agent.
    let takes = |req: &keitora_tasks::DispatchRequest| {
        takes_request(
            s.runs_agent_lane(name, &req.worktree),
            &req.created_at,
            chrono::Utc::now(),
        )
    };
    // A request past its age, which the pass refuses as expired.
    let expired = |req: &keitora_tasks::DispatchRequest| {
        !filed_within(&req.created_at, chrono::Utc::now(), REQUEST_MAX_AGE_SECS)
    };
    let any = match open_task_db(&db).map_err(BackendError::Failed)? {
        Some(local) => local
            .dispatch_requests_pending()
            .is_ok_and(|rows| rows.iter().any(|r| takes(r) || expired(r))),
        None => false,
    };
    if !any {
        return Ok(());
    }
    // Read again before the task DB is opened writable: an app that started since the pass
    // began (here or in an earlier project) owns it now.
    if shut() {
        return Ok(());
    }
    // Resolved afresh for the serve: the tick's read only found the rows.
    let config = sqlite_project(s.project_config_by_name_in(&parsed.user, name)?.1)?;
    // That read covers the first begin; each later one reads again.
    let mut gate_read = true;
    let (store, local) = s.writable_request_stores(&config)?;
    match local.dispatch_requests_expire(REQUEST_MAX_AGE_SECS) {
        Ok(0) => {}
        Ok(n) => eprintln!("keitora-app: {n} dispatch requests expired unprocessed in {name}"),
        Err(e) => eprintln!("keitora-app: dispatch request expiry failed: {e}"),
    }
    let pending = local
        .dispatch_requests_pending()
        .map_err(|e| BackendError::Failed(e.to_string()))?;
    for req in pending {
        if !s.is_live() {
            break;
        }
        if !takes(&req) {
            continue;
        }
        // A Keitora app that started mid-pass takes the rest. Read only before a begin: a row
        // once begun always runs to its outcome, since nothing recovers one left running.
        if !std::mem::take(&mut gate_read) && shut() {
            break;
        }
        match local.dispatch_request_begin(req.id) {
            Ok(true) => {}
            Ok(false) => continue, // another pass took it
            Err(e) => {
                eprintln!(
                    "keitora-app: dispatch request {}: cannot begin: {e}",
                    req.id
                );
                continue;
            }
        }
        // A claimed row never stays claimed: a bug applying it refuses it.
        let result = catch_unwind(AssertUnwindSafe(|| {
            apply(
                s,
                &store,
                &config,
                &req.worktree,
                req.task_id,
                Mode::Request,
            )
        }))
        .unwrap_or_else(|_| Err(BackendError::Failed("could not serve the request".into())));
        let (status, reason) = request_outcome(
            result
                .map(|o| (o.dispatched, o.reason))
                .map_err(|e| e.message().to_string()),
        );
        eprintln!(
            "keitora-app: dispatch request {} ({name}: task #{} → {}, by {}): {status} {reason}",
            req.id, req.task_id, req.worktree, req.requested_by
        );
        if let Err(e) = local.dispatch_request_resolve(req.id, status, &reason) {
            eprintln!(
                "keitora-app: dispatch request {}: cannot record outcome: {e}",
                req.id
            );
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "tasks_tests.rs"]
mod tests;
