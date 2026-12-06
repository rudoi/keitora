//! The CLI's drive `send`, `reset` and `wake` on the home's lanes, served from the poll.
//!
//! - A row is judged before it is claimed, so a row that must wait stays `pending` with its
//!   reason (the CLI shows it when a request times out), and one claimed then found not
//!   ready goes back to `pending` (`requeue`).
//! - A `send` goes only to an idle lane whose session runs: the same gate a board dispatch
//!   reads, under the same lock (held across reading the gate, typing and marking the
//!   lane's settle hold), so a drive send and a dispatch never type into one turn. The
//!   delivery is recorded before the prompt goes in, and put back only while nothing was
//!   typed; the turn engine (or the agent's Stop hook) then lets `keitora wait` finish.
//! - A `reset` or `wake` relaunches the lane's agent on the session worker, never the
//!   serving thread, holding the lane's slot.

use std::collections::HashSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use keitora_core::drive::prompt::{sanitize_prompt, state_refusal, Prompt};
use keitora_core::drive::request::{
    common_refusal, parse_request, GateFacts, Outcome, Parsed, RestartMode,
};
use keitora_core::locks::lock;
use keitora_core::session::SessionKey;
use keitora_core::status::model::{baseline_of, AgentObs};
use keitora_tasks::{CliKind, DriveRequest, LocalStore, ProjectConfig};

use crate::flows::drive_live::Claims;
use crate::real::{Foreground, State};
use keitora_surfaces::rules::Gate;

/// The longest line the app's panes type (their send limit).
const PANE_SEND_MAX: usize = 8 * 1024;
/// The refusal of a `swap` on real projects without the live flows (the transfer it
/// confirms runs on a live lane only with them).
pub const NO_SWAP: &str = "Keitora can't swap on this platform";
/// The refusal of a row whose deciding hit a bug.
pub const SERVE_BUG: &str = "could not serve the request";
/// The refusal of a row an earlier run claimed and never finished.
pub(crate) const LEFTOVER: &str = "Keitora restarted before this finished";

/// A relaunch a `reset` or `wake` asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Relaunch {
    /// Start the agent only when it isn't running (`wake`); otherwise restart it.
    pub wake: bool,
    /// Start a new conversation rather than resuming the saved one.
    pub fresh: bool,
    /// Switch the lane's agent first.
    pub to: Option<CliKind>,
}

/// A relaunch for the session worker to run.
pub(crate) struct DriveJob {
    /// The project's resolved name and registry key, and the lane.
    pub resolved: String,
    pub key: String,
    pub worktree: String,
    /// The project's task store, for the row's outcome.
    pub db: PathBuf,
    /// The `reset` / `wake` row it resolves.
    pub req: Box<DriveRequest>,
    pub relaunch: Relaunch,
    /// The run's claims, which the job forgets the row from once it is settled.
    pub claims: Claims,
}

/// Runs a relaunch on the session worker; `false` when nothing can run it.
pub(crate) type Runner = Box<dyn Fn(DriveJob) -> bool + Send + Sync>;

/// The app's drive state between passes.
#[derive(Default)]
pub(crate) struct DriveRuntime {
    /// Lanes with a relaunch in flight, by (resolved project, worktree).
    slots: Mutex<HashSet<(String, String)>>,
    runner: Mutex<Option<Runner>>,
    /// Task stores whose rows left running by an earlier run were already refused.
    swept: Mutex<HashSet<PathBuf>>,
    /// Swaps waiting for the app.
    pub(crate) swaps: super::drive_swap::SwapRuntime,
}

impl DriveRuntime {
    /// Run relaunches through `runner` (the backend's session worker).
    pub(crate) fn set_runner(&self, runner: Runner) {
        *lock(&self.runner) = Some(runner);
    }

    fn slot_held(&self, resolved: &str, wt: &str) -> bool {
        lock(&self.slots)
            .iter()
            .any(|(p, w)| p == resolved && w == wt)
    }

    /// Claim the lane's slot and hand `job` to the runner; `false` (nothing claimed) when
    /// the slot is held or nothing runs relaunches.
    fn start(&self, job: DriveJob) -> bool {
        let lane = (job.resolved.clone(), job.worktree.clone());
        if !lock(&self.slots).insert(lane.clone()) {
            return false;
        }
        let runner = lock(&self.runner);
        let started = runner.as_ref().is_some_and(|run| run(job));
        if !started {
            lock(&self.slots).remove(&lane);
        }
        started
    }

    /// Claim the lane's slot for a swap; `false` when a reset, swap or wake holds it.
    pub(crate) fn claim_slot(&self, resolved: &str, wt: &str) -> bool {
        lock(&self.slots).insert((resolved.to_string(), wt.to_string()))
    }

    pub(crate) fn release(&self, resolved: &str, wt: &str) {
        lock(&self.slots).remove(&(resolved.to_string(), wt.to_string()));
    }

    /// Whether `db`'s leftover rows haven't been swept yet this run.
    pub(crate) fn needs_sweep(&self, db: &std::path::Path) -> bool {
        !lock(&self.swept).contains(db)
    }

    /// Whether this is `db`'s first sweep this run (marks it swept).
    pub(crate) fn first_sweep(&self, db: &std::path::Path) -> bool {
        lock(&self.swept).insert(db.to_path_buf())
    }
}

/// The wait texts the CLI shows, for what the app can see.
pub(crate) fn wait_reason(gate: &Gate, worktree: &str) -> String {
    match gate {
        Gate::Starting => format!("waiting for @{worktree} to be idle (starting)"),
        Gate::NotIdle(state) => format!("waiting for @{worktree} to be idle ({state})"),
        Gate::SendSettling => {
            format!("waiting for @{worktree} to start its turn (send settling)")
        }
        Gate::Offline | Gate::NoAgent => format!("waiting for @{worktree}'s session (no agent)"),
        Gate::Go => format!("waiting for @{worktree}"),
    }
}

const SLOT_REASON: &str = "waiting on the wake slot";
const DISPATCH_GATE_REASON: &str = "waiting for the dispatch gate";

/// The project resolved as `name`, with its registry key, as a flow resolves it.
pub(crate) fn project(state: &State, name: &str) -> Option<(String, ProjectConfig)> {
    state.project_config_by_name(name).ok()
}

/// The common refusal of `req` (project, worktree, driver, pause, transfer, terminated), or
/// its project's registry key and config. A wake may start a terminated lane.
pub(crate) fn common(
    state: &State,
    name: &str,
    local: &LocalStore,
    req: &DriveRequest,
    wakes: bool,
) -> Result<(String, ProjectConfig), String> {
    let Some((key, config)) = project(state, name) else {
        return Err("project not open in Keitora".into());
    };
    let drive = local
        .drive_get(&req.worktree)
        .map_err(|e| format!("could not read the drive: {e}"))?;
    let open: HashSet<String> = HashSet::from([name.to_string()]);
    let configured = config.worktrees();
    let facts = GateFacts {
        open: &open,
        configured: &configured,
        drive: drive.as_ref(),
        transfer: state
            .transfers
            .is_transferring(name, &req.worktree)
            .then(|| keitora_tasks::dispatch::transfer_refusal(&req.worktree)),
        terminated: !wakes && state.is_terminated(&key, &req.worktree),
    };
    match common_refusal(&req.kind, name, &req.worktree, &req.requested_by, &facts) {
        Some(reason) => Err(reason),
        None => Ok((key, config)),
    }
}

/// How a send's text reaches the pane.
#[derive(Debug, PartialEq, Eq)]
enum Typed {
    /// Typed as one line.
    Line(String),
    /// Pasted as one bracketed block.
    Paste(String),
}

/// How a lane's pane takes `text`: a short line as typed; a multi-line text, a line too long
/// to type or one starting with `-` as a paste. Why not, when it can't be either.
fn deliverable(text: &str) -> Result<Typed, String> {
    match sanitize_prompt(text)? {
        Prompt::Line(line) if line.len() <= PANE_SEND_MAX && !line.starts_with('-') => {
            Ok(Typed::Line(line))
        }
        Prompt::Line(text) | Prompt::Block(text) => {
            keitora_term::stream::herdr_paste::paste_chunks(&text).map_err(|e| e.to_string())?;
            Ok(Typed::Paste(text))
        }
    }
}

/// The agent a `--to` names, or why not.
fn target_cli(to: Option<&str>) -> Result<Option<CliKind>, String> {
    let Some(to) = to else {
        return Ok(None);
    };
    match CliKind::from_name(to) {
        Some(cli) => Ok(Some(cli)),
        None => Err(format!("unknown agent {to:?} (claude, codex or agy)")),
    }
}

/// What a pass does with a pending row before claiming it.
pub(crate) enum Pre {
    /// Claim it and decide it now.
    Serve,
    /// Leave it pending, with this reason.
    Wait(String),
    /// Claim it and relaunch the lane.
    Relaunch(Relaunch),
    /// Claim it and ask the app to confirm the swap.
    Swap,
}

/// Judge `req` (of the project resolved as `name`, whose store is `local`) before it is
/// claimed.
pub(crate) fn pre(state: &State, name: &str, local: &LocalStore, req: &DriveRequest) -> Pre {
    let Ok(parsed) = parse_request(&req.kind, &req.payload) else {
        return Pre::Serve;
    };
    let wt = req.worktree.as_str();
    match parsed {
        Parsed::Read { .. } => Pre::Serve,
        Parsed::Swap { .. } => Pre::Swap,
        Parsed::Restart { to, mode, fresh } => {
            let wake = mode == RestartMode::Wake;
            if common(state, name, local, req, wake).is_err() {
                return Pre::Serve;
            }
            let Ok(to) = target_cli(to.as_deref()) else {
                return Pre::Serve;
            };
            if state.drive_rt.slot_held(name, wt) {
                return Pre::Wait(SLOT_REASON.into());
            }
            Pre::Relaunch(Relaunch { wake, fresh, to })
        }
        Parsed::Send { text, wake } => {
            let Ok((_, config)) = common(state, name, local, req, wake) else {
                return Pre::Serve;
            };
            if deliverable(&text).is_err() {
                return Pre::Serve;
            }
            // A relaunch in flight holds the lane.
            if state.drive_rt.slot_held(name, wt) {
                return Pre::Wait(SLOT_REASON.into());
            }
            let (gate, _) = state.drive_lane(&config, wt);
            match gate {
                Gate::Go => Pre::Serve,
                Gate::Starting | Gate::SendSettling => Pre::Wait(wait_reason(&gate, wt)),
                Gate::NotIdle(_) | Gate::Offline | Gate::NoAgent if req.queue => {
                    Pre::Wait(wait_reason(&gate, wt))
                }
                Gate::NotIdle(_) | Gate::Offline | Gate::NoAgent => Pre::Serve,
            }
        }
    }
}

/// Why a `reset` / `wake` a pass didn't relaunch is refused: the common gate, or its
/// target agent.
pub(crate) fn restart_refusal(
    state: &State,
    name: &str,
    local: &LocalStore,
    req: &DriveRequest,
    to: Option<&str>,
    mode: RestartMode,
) -> Outcome {
    if let Err(reason) = common(state, name, local, req, mode == RestartMode::Wake) {
        return Outcome::refused(reason);
    }
    match target_cli(to) {
        Err(e) => Outcome::refused(e),
        Ok(_) => Outcome::refused(format!("could not relaunch @{} now", req.worktree)),
    }
}

/// Hand a claimed `reset` / `wake` row to the session worker; its outcome comes later.
/// `None` when it started; else the refusal to record now. `claims` are the run's, which
/// the job forgets the row from once it is settled.
pub(crate) fn start_relaunch(
    state: &State,
    name: &str,
    req: &DriveRequest,
    relaunch: Relaunch,
    claims: Claims,
) -> Option<Outcome> {
    let Some((key, config)) = project(state, name) else {
        return Some(Outcome::refused("project not open in Keitora"));
    };
    let job = DriveJob {
        resolved: name.to_string(),
        key,
        worktree: req.worktree.clone(),
        db: config.tasks.db_path.clone(),
        req: Box::new(req.clone()),
        relaunch,
        claims,
    };
    if state.drive_rt.start(job) {
        None
    } else if state.drive_rt.slot_held(name, &req.worktree) {
        Some(Outcome::deferred(SLOT_REASON))
    } else {
        Some(Outcome::refused(format!(
            "no sessions are running, so nothing can relaunch @{}",
            req.worktree
        )))
    }
}

/// Decide a claimed `send`: deliver it, put it back (`deferred`), or refuse it.
pub(crate) fn send(
    state: &State,
    name: &str,
    local: &LocalStore,
    req: &DriveRequest,
    text: &str,
    wake: bool,
) -> Outcome {
    let wt = req.worktree.as_str();
    let (_, config) = match common(state, name, local, req, wake) {
        Ok(found) => found,
        Err(reason) => return Outcome::refused(reason),
    };
    let typed = match deliverable(text) {
        Ok(typed) => typed,
        Err(e) => return Outcome::refused(e),
    };
    // The same lock a dispatch holds from its gate read to its hold mark (a panic that
    // poisoned it doesn't stop sends, as it doesn't stop dispatches).
    let _gate = match state.send_gate.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return Outcome::deferred(DISPATCH_GATE_REASON),
    };
    if state.drive_rt.slot_held(name, wt) {
        return Outcome::deferred(SLOT_REASON);
    }
    let (gate, row) = state.drive_lane(&config, wt);
    let row = match (gate, row) {
        (Gate::Go, Some(row)) => row,
        (gate @ (Gate::Starting | Gate::SendSettling), _) => {
            return Outcome::deferred(wait_reason(&gate, wt));
        }
        (gate @ Gate::NotIdle(_), _) if req.queue => {
            return Outcome::deferred(wait_reason(&gate, wt));
        }
        (Gate::NotIdle(st), _) => {
            return Outcome::refused(state_refusal(&st, wt, "").unwrap_or_default());
        }
        (gate, _) if req.queue => {
            return Outcome::deferred(wait_reason(&gate, wt));
        }
        _ => return Outcome::refused(state_refusal("offline", wt, "").unwrap_or_default()),
    };
    let prev = match local.drive_delivery_get(wt) {
        Ok(prev) => prev,
        Err(e) => return Outcome::refused(format!("could not read the drive: {e}")),
    };
    let session = SessionKey {
        project: name.to_string(),
        worktree: wt.to_string(),
    };
    // Every send is the server's agent prompt (one call, checked there: idle, the pane's
    // foreground program, bracketed as the agent asked for, then Enter). The baseline is
    // read fresh, just before typing, so the turn engine judges this delivery against the
    // agent as it was when the prompt went in. A queued send waits for an agent it can
    // read; a direct one is refused.
    let bail = |why: String| match req.queue {
        true => Outcome::deferred(why),
        false => Outcome::refused(why),
    };
    let baseline = match state.panes.lane_agent(&session) {
        Ok(Some(info)) => {
            let mut b = baseline_of(&AgentObs::from_info(&info), keitora_tasks::now_ms());
            b.server = state.sessions().map(|s| s.server_id());
            b
        }
        Ok(None) if req.queue => return bail(format!("waiting for an agent in @{wt}")),
        Ok(None) => return bail(state_refusal("offline", wt, "").unwrap_or_default()),
        Err(e) => return bail(e.to_string()),
    };
    let (awaiting_turn, delivery_id) = match local.drive_begin_delivery(wt, &baseline) {
        Ok(Some(ids)) => ids,
        Ok(None) => return Outcome::refused(format!("@{wt} is not driven")),
        Err(e) => return Outcome::refused(format!("could not record the delivery: {e}")),
    };
    let (Typed::Line(text) | Typed::Paste(text)) = &typed;
    let delivered = catch_unwind(AssertUnwindSafe(|| {
        state.panes.paste_line(&session, text, 0)
    }));
    let result = serde_json::json!({ "awaiting_turn": awaiting_turn, "delivery_id": delivery_id })
        .to_string();
    use crate::sessions::pane_io::{prompt_failure, PromptFailure};
    let failed = match &delivered {
        Ok(Err(e)) => Some(prompt_failure(e)),
        _ => None,
    };
    match delivered {
        // A panic while typing, or a prompt call that timed out, may have landed the prompt:
        // never refused, so a driver doesn't send it twice.
        Ok(Ok(())) | Err(_) => {
            state.dispatch_holds.mark(name, wt, &row, Instant::now());
            Outcome::applied(result)
        }
        Ok(Err(_)) if failed == Some(PromptFailure::MayHaveLanded) => {
            state.dispatch_holds.mark(name, wt, &row, Instant::now());
            Outcome::applied(result)
        }
        Ok(Err(e)) => {
            if let Some(prev) = prev {
                let _ = local.drive_restore_delivery(&prev);
            } else {
                let _ = local.drive_restore_awaiting_turn(wt, None);
            }
            // Busy after all (the server saw it): nothing was sent, so a queued send waits
            // its turn and any other is refused, as a busy lane's is.
            if failed == Some(PromptFailure::NotIdle) {
                let busy = Gate::NotIdle("busy".into());
                return match req.queue {
                    true => Outcome::deferred(wait_reason(&busy, wt)),
                    false => Outcome::refused(state_refusal("busy", wt, "").unwrap_or_default()),
                };
            }
            Outcome::refused(format!("could not prompt @{wt}: {e}"))
        }
    }
}

/// Run a relaunch on the session worker, then record its row's outcome.
pub(crate) fn run_job(sessions: &crate::sessions::Sessions, state: &State, job: DriveJob) {
    let done = catch_unwind(AssertUnwindSafe(|| relaunch(sessions, state, &job)))
        .unwrap_or_else(|_| Err(SERVE_BUG.to_string()));
    let req = &job.req;
    let outcome = match &done {
        Ok(r) => Outcome::applied(r.result.clone()),
        Err(why) => Outcome::refused(why.clone()),
    };
    match crate::flows::drive_live::open_store(&job.db) {
        Ok(local) => {
            // A relaunch ends the turn a send awaited; an awake no-op doesn't.
            if done.as_ref().is_ok_and(|r| r.restarted) {
                let _ = local.drive_restore_awaiting_turn(&job.worktree, None);
                // What a dispatch was typed into is gone with the old agent.
                state.dispatch_holds.clear(&job.resolved, &job.worktree);
            }
            keitora_core::drive::request::resolve_row(&local, req, &job.resolved, &outcome);
            job.claims.forget_if_settled(&job.db, &local, req.id);
        }
        Err(e) => eprintln!(
            "keitora-app: couldn't record drive request {}: {e:?}",
            req.id
        ),
    }
    state.drive_rt.release(&job.resolved, &job.worktree);
}

/// What a relaunch did: its row's result, and whether it restarted the lane.
struct Relaunched {
    result: String,
    restarted: bool,
}

/// The refusal of a live relaunch once the user's Keitora app has started since the claim.
pub(crate) const RELAUNCH_APP_RUNNING: &str = "your Keitora app is running: reset or wake there";
/// What a live relaunch checks again when it runs, on the session worker: no other Keitora
/// app (one may have started since the claim), and no transfer on the lane.
fn live_preflight(state: &State, job: &DriveJob) -> Result<(), String> {
    let wt = job.worktree.as_str();
    let home = state.home();
    if !home.live_requests_open() {
        return Err(RELAUNCH_APP_RUNNING.into());
    }
    let key = SessionKey {
        project: job.resolved.clone(),
        worktree: wt.to_string(),
    };
    if state.holds.held(&key) {
        return Err(crate::sessions::held_text(wt));
    }
    Ok(())
}

/// The relaunch itself: check again first ([`live_preflight`]), switch the agent (rolled
/// back on failure, the registry written only narrowly), forget the saved conversation for
/// a fresh start, then start or restart the lane's agent (never a plain shell). A wake
/// never closes what the pane runs: it starts the agent only over a bare shell.
fn relaunch(
    sessions: &crate::sessions::Sessions,
    state: &State,
    job: &DriveJob,
) -> Result<Relaunched, String> {
    let wt = job.worktree.as_str();
    let verb = if job.relaunch.wake { "wake" } else { "reset" };
    let failed = |why: &str| format!("{verb} failed: {why}");
    let running = state.session_gen(&job.key, wt).is_some();
    sessions.refuse_held().map_err(|e| failed(e.message()))?;
    let (current, _) = state.agent_target(&job.key, wt);
    let target = job.relaunch.to.unwrap_or(current);
    live_preflight(state, job).map_err(|e| failed(&e))?;
    let fore = if running {
        state.pane_foreground(&job.key, wt)
    } else {
        Foreground::Bare
    };
    if job.relaunch.wake && fore == Foreground::Agent {
        if target != current {
            return Err(format!(
                "@{wt} is already awake on {}; use reset --to {} to switch",
                current.spec().config_key,
                target.spec().config_key
            ));
        }
        return Ok(Relaunched {
            result:
                serde_json::json!({ "already_awake": true, "provider": current.spec().config_key })
                    .to_string(),
            restarted: false,
        });
    }
    // A wake starts the agent only over a bare shell: anything else the user runs there (a
    // build, an editor, another agent) is left alone.
    if job.relaunch.wake {
        match &fore {
            Foreground::Bare | Foreground::Agent => {}
            Foreground::Other(image) => {
                return Err(format!("@{wt} is running {image}; retry the wake"))
            }
            Foreground::Unknown => {
                return Err(format!(
                    "@{wt}'s pane couldn't be read, so nothing was started; retry the wake"
                ))
            }
        }
    }
    let (_, config) = project(state, &job.resolved).ok_or("project not open in Keitora")?;
    // The registry, which other Keitora builds share: only this worktree's agent and
    // conversation ids change, as a compare-and-swap.
    let persist = |cli: CliKind, ids: keitora_tasks::ProviderIds| -> Result<(), String> {
        let home = state
            .guard
            .live_quiet_home(verb)
            .map_err(|e| e.message().to_string())?;
        home.persist(&config, wt, cli, ids)
    };
    let switched = target != current;
    if switched || job.relaunch.fresh {
        let ids = keitora_tasks::ProviderIds::keep();
        let ids = if job.relaunch.fresh {
            ids.with(target, keitora_tasks::FieldIntent::Clear)
        } else {
            ids
        };
        persist(target, ids).map_err(|e| {
            if switched {
                format!(
                    "could not switch @{wt} to {}: {e}",
                    target.spec().config_key
                )
            } else {
                failed(&e)
            }
        })?;
    }
    let restart = !job.relaunch.wake && running && !state.is_terminated(&job.key, wt);
    // Never a plain shell where no agent may start: refused instead.
    let launched = sessions.launch_agent(state, &job.resolved, wt, restart, job.relaunch.fresh);
    if let Err(e) = launched {
        let mut why = failed(e.message());
        // A refused new pane leaves the old one; an agent that fails once the new pane is up
        // (the old one closed by then) leaves none: say so then.
        if running && state.session_gen(&job.key, wt).is_none() {
            why.push_str(&format!(
                "; the old pane was closed, so @{wt} has no shell now: relaunch it from Keitora"
            ));
        }
        if switched {
            // Back only while the entry still names the target: a change made meanwhile
            // (the drawer) is kept.
            if state.agent_target(&job.key, wt).0 == target {
                let back = current.spec().config_key;
                match persist(current, keitora_tasks::ProviderIds::keep()) {
                    Ok(()) => why.push_str(&format!(" (provider restored to {back})")),
                    Err(e) => why.push_str(&format!(" (could not restore provider {back}: {e})")),
                }
            }
        }
        return Err(why);
    }
    // Keys in sorted order however serde_json keeps them (a workspace build may preserve
    // insertion order).
    let provider = target.spec().config_key;
    let result = if job.relaunch.wake {
        serde_json::json!({ "already_awake": false, "provider": provider })
    } else {
        serde_json::json!({ "provider": provider })
    };
    Ok(Relaunched {
        result: result.to_string(),
        restarted: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paste_takes_anything_the_drive_cli_sends() {
        assert_eq!(
            keitora_term::stream::herdr_paste::PASTE_TEXT_MAX,
            keitora_tasks::DRIVE_SEND_TEXT_MAX
        );
    }

    #[test]
    fn a_short_line_is_typed_and_anything_else_pasted() {
        let line = |t: &str| Ok(Typed::Line(t.to_string()));
        let paste = |t: &str| Ok(Typed::Paste(t.to_string()));
        assert_eq!(deliverable("run the tests\n"), line("run the tests"));
        assert_eq!(deliverable("a\nb"), paste("a\nb"));
        assert_eq!(deliverable("--help"), paste("--help"));
        let long = "x".repeat(PANE_SEND_MAX + 1);
        assert_eq!(deliverable(&long), paste(&long));
        assert_eq!(
            deliverable(&"x".repeat(PANE_SEND_MAX)),
            line(&"x".repeat(PANE_SEND_MAX))
        );
        assert!(deliverable("   ").is_err());
    }

    #[test]
    fn a_reset_targets_any_named_agent() {
        assert_eq!(target_cli(None), Ok(None));
        assert_eq!(target_cli(Some("codex")), Ok(Some(CliKind::Codex)));
        assert_eq!(target_cli(Some("agy")), Ok(Some(CliKind::Antigravity)));
        assert_eq!(
            target_cli(Some("vim")),
            Err("unknown agent \"vim\" (claude, codex or agy)".into())
        );
    }

    #[test]
    fn the_wait_texts_name_the_lane_and_why() {
        assert_eq!(
            wait_reason(&Gate::NotIdle("busy".into()), "alpha"),
            "waiting for @alpha to be idle (busy)"
        );
        assert!(wait_reason(&Gate::SendSettling, "alpha").contains("send settling"));
    }
}
