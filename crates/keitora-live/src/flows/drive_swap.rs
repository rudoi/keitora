//! The CLI's drive `swap` on the home, or a live lane: the row is
//! held as `pending_confirm` while the app asks the human ([`Event::DriveSwap`]), then
//! `running` while the app's transfer runs, and resolved with the transfer's outcome, which
//! the app reports back through [`report`] (`Sessions::drive_swap_report`).
//!
//! - On real projects ([`SwapStore`]) the user's task store is only ever opened if it exists
//!   on this build's schema ([`super::drive_live::open_store`]); the swap is refused before
//!   the human is asked when its transfer couldn't run there (Antigravity, or a target or
//!   Codex the lane's launcher refuses), and refused at the OK when a Keitora app started
//!   meanwhile. The waiter owns the row's claim and forgets it once the row is settled.
//!
//! - The serving thread only claims the row, the lane's slot and a waiter, sends the event
//!   and starts a waiter thread: it never blocks on the human.
//! - The waiter thread holds a [`SwapGuard`]: however it ends (a panic, a failed spawn, the
//!   backend stopping), the slot is released, the waiter removed and the row resolved.
//! - Reports and the waiter's deadlines take the same lock, so a report that arrives at a
//!   deadline is either honoured or refused, never accepted and then dropped.
//! - Nothing waits for nobody: until an app says it confirms swaps
//!   ([`SwapRuntime::set_confirmer`]), a swap is refused at once.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, Weak};
use std::time::{Duration, Instant};

use keitora_core::drive::request::{parse_request, resolve_row, Outcome, Parsed};
use keitora_core::locks::lock;
use keitora_surfaces::drive::{swap_in_progress, DriveSwapAsk, SwapReport};
use keitora_surfaces::{BackendError, Event, SWAP_NOT_WAITING};
use keitora_tasks::{CliKind, DriveRequest, LocalStore};

use super::drive::open_drive_writable;
use super::drive_live::{self, Claims};
use super::drive_serve::{common, LEFTOVER, SERVE_BUG};
use crate::real::State;

/// How long a swap waits for the human to confirm it.
pub(crate) const SWAP_CONFIRM_TIMEOUT: Duration = Duration::from_secs(300);
/// How long a confirmed swap's transfer may take.
pub(crate) const SWAP_RUN_TIMEOUT: Duration = Duration::from_secs(420);
/// The refusal of a swap no window can confirm (no app said it shows swaps).
pub const NO_CONFIRMER: &str = "Keitora can't confirm a swap in this window";
/// The longest a waiter sleeps between looks at the backend.
const SLICE: Duration = Duration::from_secs(1);

/// The refusal of a swap on a lane a reset, swap or wake holds.
pub(crate) fn busy(wt: &str) -> String {
    format!("another reset, swap or wake is in progress for @{wt}")
}

/// A swap's task store, and how it is written: a home's (checked inside it when the swap
/// started), or on real projects the user's, opened only if it exists on this build's
/// schema, with the claims file the row is recorded in.
#[derive(Clone)]
struct SwapStore {
    db: PathBuf,
    /// On real projects: the run's claims.
    claims: Option<Claims>,
}

impl SwapStore {
    fn open(&self) -> Result<LocalStore, BackendError> {
        match self.claims {
            Some(_) => drive_live::open_store(&self.db),
            None => open_drive_writable(&self.db),
        }
    }

    fn live(&self) -> bool {
        self.claims.is_some()
    }
}

/// One swap waiting for the app.
struct Waiter {
    tx: Sender<SwapReport>,
    worktree: String,
    store: SwapStore,
    /// The human confirmed it (the row is `running` again).
    accepted: bool,
}

/// The app's swaps in flight, and whether an app confirms them.
#[derive(Default)]
pub(crate) struct SwapRuntime {
    /// By (resolved project, request id).
    waiters: Mutex<HashMap<(String, i64), Waiter>>,
    confirmer: AtomicBool,
    /// The confirm and run timeouts; `None`: the defaults.
    timeouts: Mutex<Option<(Duration, Duration)>>,
}

impl SwapRuntime {
    /// An app shows [`Event::DriveSwap`] to the human from now on.
    pub(crate) fn set_confirmer(&self) {
        self.confirmer.store(true, Ordering::SeqCst);
    }

    fn confirmer(&self) -> bool {
        self.confirmer.load(Ordering::SeqCst)
    }

    /// Shorter timeouts, for tests.
    #[cfg(test)]
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    pub(crate) fn set_timeouts(&self, confirm: Duration, run: Duration) {
        *lock(&self.timeouts) = Some((confirm, run));
    }

    fn timeouts(&self) -> (Duration, Duration) {
        lock(&self.timeouts).unwrap_or((SWAP_CONFIRM_TIMEOUT, SWAP_RUN_TIMEOUT))
    }

    fn insert(&self, key: (String, i64), w: Waiter) {
        lock(&self.waiters).insert(key, w);
    }

    fn remove(&self, key: &(String, i64)) -> Option<Waiter> {
        lock(&self.waiters).remove(key)
    }
}

/// The app's answer to swap `request_id` of the project resolved as `project`, or its
/// transfer's outcome. Sent under the waiters' lock, so a waiter that already gave up (and
/// removed itself) refuses it. A first `Accepted` puts the row back to `running` before it
/// answers, so the app starts a transfer only for a row that will record it; one for a lane
/// already transferring, or on real projects while a Keitora app holds the user's
/// `status.db`, is refused here and resolves the row with why. Every other report ends the
/// swap, so its waiter leaves the map here, under the same lock: a later report is refused
/// at once, never accepted while the waiter thread is still settling and then dropped.
pub(crate) fn report(
    state: &State,
    project: &str,
    request_id: i64,
    report: SwapReport,
) -> Result<(), BackendError> {
    let key = (project.to_string(), request_id);
    let mut waiters = lock(&state.drive_rt.swaps.waiters);
    let Some(w) = waiters.get_mut(&key) else {
        return Err(BackendError::Unavailable(SWAP_NOT_WAITING.into()));
    };
    if report == SwapReport::Accepted && !w.accepted {
        let refusal = if w.store.live() && !state.home().live_requests_open() {
            Some(drive_live::APP_RUNNING_SWAP.to_string())
        } else if state.transfers.is_transferring(project, &w.worktree) {
            Some(swap_in_progress(&w.worktree))
        } else if !w
            .store
            .open()
            .ok()
            .and_then(|local| local.drive_request_resume(request_id).ok())
            .unwrap_or(false)
        {
            // Expired or resolved elsewhere: the waiter records nothing more of it.
            Some(SWAP_NOT_WAITING.to_string())
        } else {
            None
        };
        let Some(why) = refusal else {
            w.accepted = true;
            return w
                .tx
                .send(report)
                .map_err(|_| BackendError::Unavailable(SWAP_NOT_WAITING.into()));
        };
        if let Some(w) = waiters.remove(&key) {
            let _ = w.tx.send(SwapReport::Refused(why.clone()));
        }
        return Err(BackendError::Unavailable(why));
    }
    let Some(w) = waiters.remove(&key) else {
        return Err(BackendError::Unavailable(SWAP_NOT_WAITING.into()));
    };
    w.tx.send(report)
        .map_err(|_| BackendError::Unavailable(SWAP_NOT_WAITING.into()))
}

/// Start serving claimed swap row `req` of the project resolved as `name`, whose store
/// `local` is: on real projects, the user's at `live`'s path, recorded in `live`'s claims.
/// `None` when a waiter thread now owns the row (and on real projects its claim): its
/// outcome comes later; else the refusal to record now.
pub(crate) fn start(
    state: &State,
    name: &str,
    local: &LocalStore,
    req: &DriveRequest,
    live: Option<(&Claims, &Path)>,
) -> Option<Outcome> {
    let to = match parse_request(&req.kind, &req.payload) {
        Ok(Parsed::Swap { to }) => to,
        Ok(_) => return Some(Outcome::refused(SERVE_BUG)),
        Err(e) => return Some(Outcome::refused(e)),
    };
    let wt = req.worktree.as_str();
    if !state.drive_rt.swaps.confirmer() {
        return Some(Outcome::refused(NO_CONFIRMER));
    }
    // The transfer the app runs runs on a live lane.
    if let Err(e) = state.guard.require_flows("swapping a worktree") {
        return Some(Outcome::refused(e.message()));
    }
    let (key, _) = match common(state, name, local, req, false) {
        Ok(found) => found,
        Err(reason) => return Some(Outcome::refused(reason)),
    };
    let to = match swap_target(&to) {
        Ok(cli) => cli,
        Err(reason) => return Some(Outcome::refused(reason)),
    };
    let (current, _) = state.agent_target(&key, wt);
    if let Some(reason) = live_refusal(state, name, wt, current, to) {
        return Some(Outcome::refused(reason));
    }
    // Checked now, so the waiter can record the row even once the backend is gone.
    let store = match live {
        Some((claims, db)) => SwapStore {
            db: db.to_path_buf(),
            claims: Some(claims.clone()),
        },
        None => return Some(Outcome::refused(SERVE_BUG)),
    };
    if !state.drive_rt.claim_slot(name, wt) {
        return Some(Outcome::refused(busy(wt)));
    }
    let id = (name.to_string(), req.id);
    let (tx, rx) = mpsc::channel();
    state.drive_rt.swaps.insert(
        id.clone(),
        Waiter {
            tx: tx.clone(),
            worktree: wt.to_string(),
            store: store.clone(),
            accepted: false,
        },
    );
    if !matches!(local.drive_request_await_confirm(req.id), Ok(true)) {
        state.drive_rt.swaps.remove(&id);
        state.drive_rt.release(name, wt);
        return Some(Outcome::refused("the request is no longer running"));
    }
    // From here the guard owns the slot, the waiter, the row and its claim.
    let guard = SwapGuard {
        state: state.weak(),
        id: id.clone(),
        store,
        req: req.clone(),
        _tx: tx,
        settled: false,
    };
    let ask = Event::DriveSwap(DriveSwapAsk {
        request_id: req.id,
        project: name.to_string(),
        worktree: wt.to_string(),
        driver: req.requested_by.clone(),
        to: model_cli(to),
    });
    let timeouts = state.drive_rt.swaps.timeouts();
    let config_key = to.spec().config_key;
    // A failed spawn drops the closure, and with it the guard, which refuses the row.
    let _ = std::thread::Builder::new()
        .name("keitora-real-drive-swap".into())
        .spawn(move || {
            let mut guard = guard;
            // Asked only once a waiter runs: a failed spawn shows the human nothing.
            if let Some(s) = guard.state.upgrade() {
                s.send(ask);
            }
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                wait(&mut guard, &rx, timeouts, config_key)
            }));
            // On a panic the guard refuses the row as it drops.
            if let Ok(outcome) = outcome {
                guard.settle(&outcome);
            }
        });
    None
}

/// The waiter: the human's answer, then the transfer's outcome.
fn wait(
    guard: &mut SwapGuard,
    rx: &Receiver<SwapReport>,
    (confirm, run): (Duration, Duration),
    config_key: &str,
) -> Outcome {
    let wt = guard.req.worktree.clone();
    match guard.next(rx, confirm) {
        Next::Stopped => return Outcome::refused(LEFTOVER),
        Next::Timeout => {
            return Outcome::refused(format!(
                "swap was not confirmed in {} within {}",
                keitora_surfaces::brand::APP_NAME,
                minutes(confirm)
            ))
        }
        Next::Report(SwapReport::Refused(why)) => return Outcome::refused(why),
        Next::Report(SwapReport::Applied(_)) => return applied(guard, config_key),
        // [`report`] put the row back to running before it answered.
        Next::Report(SwapReport::Accepted) => {}
    }
    match guard.next(rx, run) {
        Next::Stopped => Outcome::refused(LEFTOVER),
        Next::Timeout => Outcome::refused(format!(
            "the transfer did not finish within {}; check @{wt}'s pane",
            minutes(run)
        )),
        Next::Report(SwapReport::Accepted) => Outcome::refused("the swap was confirmed twice"),
        Next::Report(SwapReport::Refused(why)) => Outcome::refused(why),
        Next::Report(SwapReport::Applied(_)) => applied(guard, config_key),
    }
}

/// A swap's success: the turn a send awaited ended with the old agent.
fn applied(guard: &SwapGuard, config_key: &str) -> Outcome {
    if let Ok(local) = guard.store.open() {
        let _ = local.drive_restore_awaiting_turn(&guard.req.worktree, None);
    }
    Outcome::applied(serde_json::json!({ "provider": config_key }).to_string())
}

/// "5 minutes", "1 minute", or (a test's short timeout) the seconds.
fn minutes(d: Duration) -> String {
    match d.as_secs() {
        60 => "1 minute".into(),
        s if s % 60 == 0 && s > 0 => format!("{} minutes", s / 60),
        s => format!("{s} s"),
    }
}

/// What a waiter heard before a deadline.
enum Next {
    Report(SwapReport),
    Timeout,
    /// The backend stopped or went away.
    Stopped,
}

/// Owns a swap's slot, waiter and row (and on real projects its claim) while its waiter
/// thread runs. Dropped without a recorded outcome (a panic, a failed spawn), it refuses the
/// row; settling, either way, releases the slot and removes the waiter.
struct SwapGuard {
    state: Weak<State>,
    id: (String, i64),
    /// The project's task store.
    store: SwapStore,
    req: DriveRequest,
    /// Keeps the channel open while the waiter is out of the map (at a deadline).
    _tx: Sender<SwapReport>,
    settled: bool,
}

impl SwapGuard {
    /// The next report within `within`. At the deadline the waiter is removed first (under
    /// the reports' lock) and anything already sent is honoured; one that lets the swap go
    /// on (an `Accepted`) registers the waiter again.
    fn next(&self, rx: &Receiver<SwapReport>, within: Duration) -> Next {
        let deadline = Instant::now() + within;
        loop {
            let live = self.state.upgrade().is_some_and(|s| s.is_live());
            if !live {
                return Next::Stopped;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                let Some(s) = self.state.upgrade() else {
                    return Next::Stopped;
                };
                let removed = s.drive_rt.swaps.remove(&self.id);
                return match rx.try_recv() {
                    Ok(r) => {
                        if r == SwapReport::Accepted {
                            if let Some(w) = removed {
                                s.drive_rt.swaps.insert(self.id.clone(), w);
                            }
                        }
                        Next::Report(r)
                    }
                    Err(_) => Next::Timeout,
                };
            }
            match rx.recv_timeout(left.min(SLICE)) {
                Ok(r) => return Next::Report(r),
                Err(RecvTimeoutError::Timeout) => {}
                // The guard keeps a sender, so this never happens; read it as a deadline.
                Err(RecvTimeoutError::Disconnected) => return Next::Timeout,
            }
        }
    }

    /// Record `outcome` on the row (once), with or without the backend, and on real projects
    /// forget its claim once the row reads settled. The waiter leaves the map and the lane's
    /// slot is freed first, so whoever reads the row settled finds the lane free and the swap
    /// no longer waiting.
    fn settle(&mut self, outcome: &Outcome) {
        self.settled = true;
        if let Some(s) = self.state.upgrade() {
            s.drive_rt.swaps.remove(&self.id);
            s.drive_rt.release(&self.id.0, &self.req.worktree);
        }
        match self.store.open() {
            Ok(local) => {
                resolve_row(&local, &self.req, &self.id.0, outcome);
                if let Some(claims) = &self.store.claims {
                    claims.forget_if_settled(&self.store.db, &local, self.req.id);
                }
            }
            Err(e) => eprintln!(
                "keitora-app: couldn't record drive swap {}: {e:?}",
                self.req.id
            ),
        }
    }
}

impl Drop for SwapGuard {
    fn drop(&mut self) {
        if !self.settled {
            self.settle(&Outcome::refused(SERVE_BUG));
        }
    }
}

/// The agent `to` names, for a swap.
fn swap_target(to: &str) -> Result<CliKind, String> {
    CliKind::from_name(to).ok_or_else(|| format!("unknown agent {to:?} (claude or codex)"))
}

/// Why `wt`, on `current`, can't swap to `to`: it is on it already, or the pair carries no
/// context (only Claude and Codex transfer).
pub(crate) fn swap_refusal(current: CliKind, to: CliKind, wt: &str) -> Option<String> {
    if current == to {
        return Some(format!("@{wt} is already on {}", to.spec().config_key));
    }
    if !keitora_core::transfer::is_transfer_pair(current, to) {
        return Some(format!(
            "swap can't carry context from {} to {}; use reset --to {} instead",
            current.spec().config_key,
            to.spec().config_key,
            to.spec().config_key
        ));
    }
    None
}

/// Why live lane `wt` of the project resolved as `name`, on `current`, can't swap to `to`:
/// [`live_swap_refusal`], or a transfer that couldn't run there, so the human is never asked
/// to confirm it (the transfer vets again when it runs).
fn live_refusal(
    state: &State,
    name: &str,
    wt: &str,
    current: CliKind,
    to: CliKind,
) -> Option<String> {
    live_swap_refusal(current, to, wt).or_else(|| {
        super::transfer::live_ready(state, name, wt, to)
            .err()
            .map(|e| e.message().to_string())
    })
}

/// [`swap_refusal`] on a live lane, where a swap from or to Antigravity is a pair no transfer
/// carries: from it, the text names `reset --to` (a live lane resets) and the switch in the
/// app; to it, the switch in the app.
fn live_swap_refusal(current: CliKind, to: CliKind, wt: &str) -> Option<String> {
    let app = keitora_surfaces::brand::APP_NAME;
    let key = to.spec().config_key;
    if current == to {
        return swap_refusal(current, to, wt);
    }
    if current == CliKind::Antigravity {
        return Some(format!(
            "swap can't carry context from antigravity to {key}; use reset --to {key} instead, or \
             switch @{wt}'s agent to {key} in {app}"
        ));
    }
    if to == CliKind::Antigravity {
        return Some(format!(
            "swap can't carry context to antigravity; switch @{wt}'s agent to {key} in {app} instead"
        ));
    }
    swap_refusal(current, to, wt)
}

fn model_cli(cli: CliKind) -> keitora_surfaces::CliKind {
    match cli {
        CliKind::Claude => keitora_surfaces::CliKind::Claude,
        CliKind::Codex => keitora_surfaces::CliKind::Codex,
        CliKind::Antigravity => keitora_surfaces::CliKind::Antigravity,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::brand::APP_NAME;

    /// On a live lane a swap from Antigravity names `reset --to` and the switch in the app; a
    /// swap to it names the switch; every other refusal, and the home's text, keep their
    /// wording.
    #[test]
    fn a_live_swap_from_antigravity_names_reset_and_the_switch() {
        use CliKind::{Antigravity, Claude, Codex};
        for to in [Claude, Codex] {
            let live = live_swap_refusal(Antigravity, to, "alpha").unwrap();
            let key = to.spec().config_key;
            assert_eq!(
                live,
                format!(
                    "swap can't carry context from antigravity to {key}; use reset --to {key} \
                     instead, or switch @alpha's agent to {key} in {APP_NAME}"
                )
            );
            assert_eq!(
                swap_refusal(Antigravity, to, "alpha").unwrap(),
                format!(
                    "swap can't carry context from antigravity to {key}; use reset --to {key} \
                     instead"
                ),
                "the home keeps its text"
            );
        }
        for current in [Claude, Codex] {
            let live = live_swap_refusal(current, Antigravity, "alpha").unwrap();
            assert_eq!(
                live,
                format!(
                    "swap can't carry context to antigravity; switch @alpha's agent to \
                     antigravity in {APP_NAME} instead"
                )
            );
            assert!(!live.contains("reset"), "{live}");
            assert!(swap_refusal(current, Antigravity, "alpha")
                .unwrap()
                .contains("use reset --to antigravity"));
        }
        for (current, to) in [
            (Claude, Claude),
            (Antigravity, Antigravity),
            (Claude, Codex),
        ] {
            assert_eq!(
                live_swap_refusal(current, to, "alpha"),
                swap_refusal(current, to, "alpha")
            );
        }
    }
}
