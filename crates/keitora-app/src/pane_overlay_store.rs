//! The pane overlays' state (the earlier `App` component's transfer controller and `AgentUpdatesProvider`'s pane
//! marks): one store, read by the shell for the shown pane only. It owns the transfer map and
//! its backstop timers, the update-prompt and restart marks, each session's last failed
//! launch, the panes' last statuses and which sessions have an open pane, the installed
//! CLI versions, and each session's resume notice line (how its last launch came back)
//! with the timer that takes it down.
//!
//! Keys are `transfer_key(resolved, worktree)`: the daemon namespace the backend's events
//! carry, never the rail's registry lane key. The store notifies only when something the
//! overlays show changed, and nothing here runs on a pane's output path.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::banners::agent_update::{pending_restart_action, PendingRestartAction};
use crate::banners::resume::resume_notice_line;
use crate::focus::launch_failure::LaunchFailure;
use crate::focus::transfer_phase::{
    already_in_flight_message, same_visible_entry, transfer_reduce, EntryPhase, SpawnResult,
    TransferEffect, TransferEntry, TransferEvent, TransferMap, INJECT_CAP, INJECT_FIRST_DELAY,
    INJECT_POLL, RESTARTING_BACKSTOP,
};
use futures::StreamExt;
use gpui_kit::{App, AppContext, ClipboardItem, Context, Entity, Global, Task};
use keitora_surfaces::agent_updates::{AgentSessionsEvent, AgentUpdatesSnapshot};
use keitora_surfaces::clock::Clock;
use keitora_surfaces::drive::{swap_in_progress, DriveSwapAsk, SwapReport};
use keitora_surfaces::providers::{cli_title, ByCli};
use keitora_surfaces::{
    keys::transfer_key,
    transfer::{TransferMode, TransferOutcome},
};
use keitora_surfaces::{BackendError, BackendFuture, Event, Keitora, Sessions, SWAP_NOT_WAITING};
use keitora_surfaces::{CliKind, SessionState};
use keitora_terminal::pane_status::Status;

use crate::dialog::confirm::{Choice, ConfirmOptions};
use crate::focus::overlay::RESUME_NOTICE_FOR;
use crate::toast::{self, Toast};

/// What a cancelled drive swap is refused with.
pub const SWAP_CANCELLED: &str = "swap cancelled in Keitora";
/// What a drive swap no window can show is refused with.
pub const SWAP_NO_WINDOW: &str = "Keitora has no window to confirm a swap in";
/// The toast for a swap confirmed after its request stopped waiting.
pub const SWAP_EXPIRED: &str = "That swap request expired before you confirmed it.";

/// The confirm a driver's swap shows: who asked, what moves where, and what it costs.
pub fn drive_swap_confirm(ask: &DriveSwapAsk) -> ConfirmOptions {
    let to = cli_title(ask.to);
    let cost = match ask.to {
        CliKind::Codex => {
            "The Claude conversation is imported into a new Codex session and the worktree's \
             agent restarts on Codex. This can't be undone."
        }
        _ => {
            "The agent restarts on Claude with a summary of the Codex conversation, so some \
             details can be lost."
        }
    };
    ConfirmOptions::new(
        format!("Transfer {} to {to}?", ask.worktree),
        format!(
            "{} asked to transfer {} in {} to {to}.\n\n{cost}",
            ask.driver, ask.worktree, ask.project
        ),
        format!("Transfer to {to}"),
    )
    .danger()
}

pub struct PaneOverlayStore {
    keitora: Keitora,
    clock: Arc<dyn Clock>,
    transfers: TransferMap,
    backstops: HashMap<String, Task<()>>,
    prompted: HashMap<String, CliKind>,
    /// Restart marks, by session key.
    restart: HashMap<String, RestartMark>,
    /// Each session's last failed launch, until the next one starts or the session runs.
    failures: HashMap<String, LaunchFailure>,
    /// Bumped whenever `failures` changes, so the shell hands panes theirs only then.
    failures_gen: u64,
    statuses: HashMap<String, Status>,
    mounted: HashSet<String>,
    versions: ByCli<Option<String>>,
    /// Resume notice lines, by session key.
    notices: HashMap<String, Notice>,
    /// The drive swaps whose transfer runs, by transfer key: (project, request id), so its
    /// outcome is reported to the backend.
    drive_swaps: HashMap<String, (String, i64)>,
    #[cfg(test)]
    reads: std::cell::Cell<u64>,
    _events: Task<()>,
}

/// A session's resume notice line: shown for [`RESUME_NOTICE_FOR`], until the next notice
/// for its key replaces it, or until its session ends, whichever comes first.
struct Notice {
    line: String,
    /// The session's pane reported running since the notice arrived: an end it reports
    /// after that is this session's (one before it may be the session the launch replaced).
    live: bool,
    /// Takes the line down when its time is up; dropped (cancelled) with the entry.
    _expiry: Task<()>,
}

/// A session to restart onto an updated CLI.
#[derive(Clone, Debug)]
struct RestartMark {
    cli: CliKind,
    /// Set before the session's pane mounted: offer the restart, never force it.
    before_mount: bool,
    /// The names the event carried (a worktree name may hold a `/`).
    project: String,
    worktree: String,
}

struct PaneOverlayCenter(Entity<PaneOverlayStore>);

impl Global for PaneOverlayCenter {}

/// Create the store and set the global (main.rs and the focus and board rigs, beside
/// `updates::init`).
pub fn init(keitora: Keitora, clock: Arc<dyn Clock>, cx: &mut App) -> Entity<PaneOverlayStore> {
    let store = cx.new(|cx| PaneOverlayStore::new(keitora, clock, cx));
    cx.set_global(PaneOverlayCenter(store.clone()));
    store
}

/// The app's store; panics if `init` was not called.
#[cfg_attr(not(any(test, feature = "screenshot")), allow(dead_code))] // tests and the demos
pub fn store(cx: &App) -> Entity<PaneOverlayStore> {
    cx.global::<PaneOverlayCenter>().0.clone()
}

/// The app's store, when there is one (rail-only rigs have none).
pub fn store_opt(cx: &App) -> Option<Entity<PaneOverlayStore>> {
    cx.try_global::<PaneOverlayCenter>().map(|c| c.0.clone())
}

impl PaneOverlayStore {
    fn new(keitora: Keitora, clock: Arc<dyn Clock>, cx: &mut Context<Self>) -> Self {
        // Subscribe before the seed, so nothing between the two is missed.
        let mut events = keitora.subscribe();
        // Subscribed: a driver's swap now reaches this store, which shows it to the human.
        let confirms = keitora.sessions.drive_swaps_confirmed_here();
        let seed = keitora.agent_updates.agent_updates_status();
        let task = cx.spawn(async move |this, cx| {
            let _ = confirms.await;
            if let Ok(s) = seed.await {
                let versions = versions_of(&s);
                if this
                    .update(cx, |st, cx| st.set_versions(versions, cx))
                    .is_err()
                {
                    return;
                }
            }
            while let Some(ev) = events.next().await {
                if this.update(cx, |st, cx| st.event(ev, cx)).is_err() {
                    return;
                }
            }
        });
        PaneOverlayStore {
            keitora,
            clock,
            transfers: TransferMap::new(),
            backstops: HashMap::new(),
            prompted: HashMap::new(),
            restart: HashMap::new(),
            failures: HashMap::new(),
            failures_gen: 0,
            statuses: HashMap::new(),
            mounted: HashSet::new(),
            versions: ByCli::default(),
            notices: HashMap::new(),
            drive_swaps: HashMap::new(),
            #[cfg(test)]
            reads: std::cell::Cell::new(0),
            _events: task,
        }
    }

    fn event(&mut self, ev: Event, cx: &mut Context<Self>) {
        match ev {
            Event::TransferProgress(p) => {
                let key = transfer_key(&p.project, &p.worktree);
                let Some(before) = self.transfers.get(&key) else {
                    return;
                };
                // Reduced on its entry alone: one that changes nothing visible is dropped
                // (no render), as React's controller does.
                let mut one = TransferMap::from([(key.clone(), before.clone())]);
                let step = transfer_reduce(
                    &mut one,
                    TransferEvent::Progress {
                        key: key.clone(),
                        progress: p,
                    },
                );
                let Some(after) = one.remove(&key) else {
                    return;
                };
                if step.changed && !same_visible_entry(before, &after) {
                    self.transfers.insert(key, after);
                    cx.notify();
                }
            }
            Event::AgentUpdatePrompt {
                project,
                worktree,
                cli,
            } => {
                let key = transfer_key(&project, &worktree);
                if self.prompted.insert(key, cli) != Some(cli) {
                    cx.notify();
                }
                // React's provider checks quietly when a launch hits an update prompt.
                let check = self.keitora.agent_updates.agent_updates_check(false);
                forget(check, cx);
            }
            Event::AgentUpdateRestart(AgentSessionsEvent { cli, keys }) => {
                for k in keys {
                    let key = transfer_key(&k.project, &k.worktree);
                    let mark = RestartMark {
                        cli,
                        before_mount: !self.mounted.contains(&key),
                        project: k.project,
                        worktree: k.worktree,
                    };
                    self.restart.insert(key.clone(), mark);
                    self.resolve_restart(&key, cx);
                }
                cx.notify();
            }
            Event::AgentUpdatesStatus(s) => self.set_versions(versions_of(&s), cx),
            Event::ResumeNotice {
                project,
                worktree,
                outcome,
                fell_back,
            } => {
                let key = transfer_key(&project, &worktree);
                // A Codex transfer's restart that fell back to a fresh session ends on the
                // fresh-session toast.
                if self.transfers.contains_key(&key) {
                    self.dispatch(
                        TransferEvent::ResumeNotice {
                            key: key.clone(),
                            fell_back,
                        },
                        cx,
                    );
                }
                self.set_notice(key, resume_notice_line(outcome, fell_back), cx);
            }
            Event::PlainShellNotice { worktree, why, .. } => {
                toast::show(cx, Toast::info(plain_shell_message(&worktree, &why)));
            }
            Event::DriveSwap(ask) => self.drive_swap(ask, cx),
            _ => {}
        }
    }

    // ── Drive swaps ──────────────────────────────────────────────────────────

    /// A driver asked to swap a worktree: ask the human, then run the transfer and report
    /// how it ended. Refused at once while the worktree transfers, or with no window.
    fn drive_swap(&mut self, ask: DriveSwapAsk, cx: &mut Context<Self>) {
        let key = transfer_key(&ask.project, &ask.worktree);
        if self.transfers.contains_key(&key) {
            self.refuse_swap(&ask, swap_in_progress(&ask.worktree), cx);
            return;
        }
        let Some(host) = crate::dialog::Host::active_or_any(cx) else {
            self.refuse_swap(&ask, SWAP_NO_WINDOW.into(), cx);
            return;
        };
        let choice = crate::dialog::confirm::confirm(&host, drive_swap_confirm(&ask), cx);
        let keitora = self.keitora.clone();
        cx.spawn(async move |this, cx| {
            if choice.await != Choice::Confirm {
                let cancelled = SwapReport::Refused(SWAP_CANCELLED.into());
                let fut =
                    keitora
                        .sessions
                        .drive_swap_report(&ask.project, ask.request_id, cancelled);
                log_swap_report(ask.request_id, fut).await;
                return;
            }
            let accepted = keitora
                .sessions
                .drive_swap_report(&ask.project, ask.request_id, SwapReport::Accepted)
                .await;
            let _ = this.update(cx, |s, cx| match accepted {
                Ok(()) => s.begin_drive_swap(ask, cx),
                Err(e) => {
                    toast::show(cx, Toast::info(swap_not_started(&e)));
                }
            });
        })
        .detach();
    }

    /// The confirmed swap's transfer (its own confirm named no transcript: the newest);
    /// refused when the worktree began transferring since.
    fn begin_drive_swap(&mut self, ask: DriveSwapAsk, cx: &mut Context<Self>) {
        let key = transfer_key(&ask.project, &ask.worktree);
        if self.begin(
            &ask.project,
            &ask.worktree,
            ask.to,
            TransferMode::Transfer,
            None,
            cx,
        ) {
            self.drive_swaps.insert(key, (ask.project, ask.request_id));
        } else {
            self.refuse_swap(&ask, swap_in_progress(&ask.worktree), cx);
        }
    }

    fn refuse_swap(&self, ask: &DriveSwapAsk, why: String, cx: &mut Context<Self>) {
        self.report_swap(&ask.project, ask.request_id, SwapReport::Refused(why), cx);
    }

    /// Tell the backend; a swap that stopped waiting is only logged.
    fn report_swap(
        &self,
        project: &str,
        request_id: i64,
        report: SwapReport,
        cx: &mut Context<Self>,
    ) {
        let fut = self
            .keitora
            .sessions
            .drive_swap_report(project, request_id, report);
        cx.spawn(async move |_, _| log_swap_report(request_id, fut).await)
            .detach();
    }

    /// Show `line` as `key`'s resume notice (re-arming its expiry), or take the notice down
    /// (`None`: a plain fresh start). Notifies only when the text changed.
    fn set_notice(&mut self, key: String, line: Option<String>, cx: &mut Context<Self>) {
        let Some(line) = line else {
            if self.notices.remove(&key).is_some() {
                cx.notify();
            }
            return;
        };
        let changed = self.notices.get(&key).is_none_or(|n| n.line != line);
        let k = key.clone();
        let expiry = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESUME_NOTICE_FOR).await;
            let _ = this.update(cx, |s, cx| {
                if s.notices.remove(&k).is_some() {
                    cx.notify();
                }
            });
        });
        self.notices.insert(
            key,
            Notice {
                line,
                live: false,
                _expiry: expiry,
            },
        );
        if changed {
            cx.notify();
        }
    }

    fn set_versions(&mut self, versions: ByCli<Option<String>>, cx: &mut Context<Self>) {
        if versions != self.versions {
            self.versions = versions;
            cx.notify();
        }
    }

    // ── Transfers ────────────────────────────────────────────────────────────

    /// Start a transfer or switch of `worktree` (project `resolved`) to `to`; `false` (and
    /// a toast) when one is in flight there already. `jsonl` is the Claude transcript the
    /// user confirmed for a transfer (`None`: the newest); a switch ignores it.
    pub fn begin(
        &mut self,
        resolved: &str,
        worktree: &str,
        to: CliKind,
        mode: TransferMode,
        jsonl: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = transfer_key(resolved, worktree);
        if self.transfers.contains_key(&key) {
            toast::show(cx, Toast::info(already_in_flight_message(mode)));
            return false;
        }
        let now_ms = self.clock.now_ms();
        self.dispatch(
            TransferEvent::Begin {
                project: resolved.into(),
                worktree: worktree.into(),
                to,
                now_ms,
                mode,
            },
            cx,
        );
        let fut = start(&*self.keitora.sessions, resolved, worktree, to, mode, jsonl);
        cx.spawn(async move |this, cx| {
            let r = fut.await;
            let _ = this.update(cx, |s, cx| {
                let ev = match r {
                    Ok(outcome) => TransferEvent::Outcome { key, outcome },
                    Err(e) => TransferEvent::Failed {
                        key,
                        error: e.message().to_string(),
                    },
                };
                s.dispatch(ev, cx);
            });
        })
        .detach();
        true
    }

    /// The overlay's Cancel.
    pub fn cancel(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(e) = self.transfers.get(key) else {
            return;
        };
        let (project, worktree) = (e.project.clone(), e.worktree.clone());
        // Only an accepted request reaches the backend (React's `canCancel`).
        if self.dispatch(TransferEvent::CancelRequested { key: key.into() }, cx) {
            let fut = self.keitora.sessions.cancel_transfer(&project, &worktree);
            forget(fut, cx);
        }
    }

    /// Reduce `event`, notify when the map changed, sync the backstops, run the effects,
    /// then act on any restart mark a transfer that just ended was holding. Whether the map
    /// changed.
    fn dispatch(&mut self, event: TransferEvent, cx: &mut Context<Self>) -> bool {
        let before: Vec<String> = self.transfers.keys().cloned().collect();
        let step = transfer_reduce(&mut self.transfers, event);
        self.sync_backstops(cx);
        if step.changed {
            cx.notify();
        }
        for e in step.effects {
            self.run_effect(e, cx);
        }
        for key in before {
            if !self.transfers.contains_key(&key) && self.restart.contains_key(&key) {
                self.resolve_restart(&key, cx);
            }
        }
        step.changed
    }

    /// One backstop per restarting entry; none for importing ones.
    fn sync_backstops(&mut self, cx: &mut Context<Self>) {
        let transfers = &self.transfers;
        self.backstops.retain(|k, _| {
            transfers
                .get(k)
                .is_some_and(|e| e.phase == EntryPhase::Restarting)
        });
        let due: Vec<String> = self
            .transfers
            .iter()
            .filter(|(k, e)| e.phase == EntryPhase::Restarting && !self.backstops.contains_key(*k))
            .map(|(k, _)| k.clone())
            .collect();
        for key in due {
            let k = key.clone();
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(RESTARTING_BACKSTOP).await;
                let _ = this.update(cx, |s, cx| {
                    s.backstops.remove(&k);
                    s.dispatch(TransferEvent::Backstop { key: k }, cx);
                });
            });
            self.backstops.insert(key, task);
        }
    }

    fn run_effect(&mut self, effect: TransferEffect, cx: &mut Context<Self>) {
        match effect {
            TransferEffect::Restart {
                project,
                worktree,
                fresh,
            } => {
                let key = transfer_key(&project, &worktree);
                self.prompted.remove(&key);
                self.launch_started(&key, cx);
                let fut = self
                    .keitora
                    .sessions
                    .session_restart(&project, &worktree, fresh);
                cx.spawn(async move |this, cx| {
                    let r = fut.await;
                    let _ = this.update(cx, |s, cx| {
                        let result = match r {
                            Ok(_) => SpawnResult::Ok,
                            Err(e) => {
                                let error = e.message().to_string();
                                // The transfer's target, read before the settle drops it.
                                if let Some(to) = s.transfers.get(&key).map(|t| t.to) {
                                    let f = LaunchFailure::new(to, error.clone(), true, fresh);
                                    s.launch_failed(&key, f, cx);
                                }
                                SpawnResult::Err(error)
                            }
                        };
                        s.dispatch(TransferEvent::SpawnSettled { key, result }, cx);
                    });
                })
                .detach();
            }
            TransferEffect::InjectHandoff { project, worktree } => {
                self.inject_when_idle(project, worktree, cx);
            }
            TransferEffect::Toast {
                message,
                tone,
                diagnostics,
            } => {
                let toast = Toast::new(tone, message);
                match diagnostics {
                    Some((project, worktree)) => {
                        let sessions = Arc::clone(&self.keitora.sessions);
                        toast::show_with(
                            cx,
                            toast.action(COPY_DIAGNOSTICS),
                            toast::Handlers::on_action(move |_, cx| {
                                copy_diagnostics(
                                    Arc::clone(&sessions),
                                    project.clone(),
                                    worktree.clone(),
                                    cx,
                                )
                            }),
                        );
                    }
                    None => {
                        toast::show(cx, toast);
                    }
                }
            }
            TransferEffect::Settle { project, worktree } => {
                let fut = self.keitora.sessions.transfer_settled(&project, &worktree);
                forget(fut, cx);
            }
            // Only a driver's swap is reported; the human's own transfers aren't.
            TransferEffect::Report {
                project,
                worktree,
                ok,
                message,
            } => {
                if let Some((p, id)) = self.drive_swaps.remove(&transfer_key(&project, &worktree)) {
                    let report = match ok {
                        true => SwapReport::Applied(message),
                        false => SwapReport::Refused(message),
                    };
                    self.report_swap(&p, id, report, cx);
                }
            }
        }
    }

    /// Best-effort: type the handoff summary once the restarted session reads idle. An
    /// inject the pane refuses for now (`Unavailable`) is tried again on each poll; any
    /// other answer ends it. Quiet when the active project changed since the transfer, or
    /// the session never goes idle (or the pane keeps refusing) within the cap (the summary
    /// file is kept).
    fn inject_when_idle(&mut self, project: String, worktree: String, cx: &mut Context<Self>) {
        let keitora = self.keitora.clone();
        cx.spawn(async move |_, cx| {
            let executor = cx.background_executor().clone();
            let mut elapsed = INJECT_FIRST_DELAY;
            executor.timer(INJECT_FIRST_DELAY).await;
            loop {
                let active = matches!(
                    keitora.projects.current_project().await,
                    Ok(Some(p)) if p.resolved_name == project
                );
                if !active {
                    return;
                }
                let idle = keitora.sessions.sessions_list().await.is_ok_and(|rows| {
                    rows.iter().any(|s| {
                        s.project == project
                            && s.worktree == worktree
                            && s.state == SessionState::Idle
                    })
                });
                if idle {
                    match keitora
                        .sessions
                        .inject_handoff_summary(&project, &worktree)
                        .await
                    {
                        // A pane not ready yet: tried again on the next poll.
                        Err(BackendError::Unavailable(_)) => {}
                        // Typed, nothing pending, or a refusal a retry can't change.
                        _ => return,
                    }
                }
                if elapsed >= INJECT_CAP {
                    return;
                }
                executor.timer(INJECT_POLL).await;
                elapsed += INJECT_POLL;
            }
        })
        .detach();
    }

    // ── Pane facts ───────────────────────────────────────────────────────────

    /// A pane for `key` opened (`on`, starting in `status`) or closed.
    pub fn mounted(&mut self, key: &str, on: bool, status: Status, cx: &mut Context<Self>) {
        if on {
            self.mounted.insert(key.into());
            self.statuses.insert(key.into(), status);
            // React decides "marked before mount" per mount.
            if let Some(m) = self.restart.get_mut(key) {
                m.before_mount = true;
            }
            self.resolve_restart(key, cx);
        } else {
            self.mounted.remove(key);
            self.statuses.remove(key);
        }
    }

    /// A pane's status changed.
    /// The shell re-composes the shown pane itself; the store notifies only when a mark
    /// changed.
    pub fn status(&mut self, key: &str, status: Status, cx: &mut Context<Self>) {
        self.statuses.insert(key.into(), status);
        // A session that runs has no failed launch to show.
        if status == Status::Running {
            self.launch_started(key, cx);
        }
        self.notice_status(key, status, cx);
        // The prompt lasts while its session does; it survives an attach.
        if !matches!(status, Status::Running | Status::Attaching)
            && self.prompted.remove(key).is_some()
        {
            cx.notify();
        }
        self.resolve_restart(key, cx);
    }

    /// The notice lasts while its session does: it goes when the pane, having run the
    /// session the notice is about, reports it ended.
    fn notice_status(&mut self, key: &str, status: Status, cx: &mut Context<Self>) {
        let Some(n) = self.notices.get_mut(key) else {
            return;
        };
        match status {
            Status::Running => n.live = true,
            Status::Ended
            | Status::EndedWhileAway
            | Status::Lost
            | Status::Terminated
            | Status::SpawnFailed
                if n.live =>
            {
                self.notices.remove(key);
                cx.notify();
            }
            _ => {}
        }
    }

    /// Act on `key`'s restart mark against its last status (`pendingRestartAction`).
    fn resolve_restart(&mut self, key: &str, cx: &mut Context<Self>) {
        let (Some(before), Some(&status)) = (
            self.restart.get(key).map(|m| m.before_mount),
            self.statuses.get(key),
        ) else {
            return;
        };
        let transferring = self.transfers.contains_key(key);
        match pending_restart_action(true, before, status, transferring) {
            PendingRestartAction::Restart => self.restart_now(key, cx),
            PendingRestartAction::Drop => {
                self.restart.remove(key);
                cx.notify();
            }
            PendingRestartAction::Notice | PendingRestartAction::None => {}
        }
    }

    /// The hint's `×`.
    pub fn dismiss_prompt(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.prompted.remove(key).is_some() {
            cx.notify();
        }
    }

    /// Take the restart mark; whether there was one.
    pub fn take_restart(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let had = self.restart.remove(key).is_some();
        if had {
            cx.notify();
        }
        had
    }

    /// Take the mark and restart the session onto the updated CLI.
    pub fn restart_now(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(mark) = self.restart.remove(key) else {
            return;
        };
        cx.notify();
        self.prompted.remove(key);
        self.launch_started(key, cx);
        let fut = self
            .keitora
            .sessions
            .session_restart(&mark.project, &mark.worktree, false);
        let (key, cli) = (key.to_string(), mark.cli);
        cx.spawn(async move |this, cx| {
            if let Err(e) = fut.await {
                let _ = this.update(cx, |st, cx| {
                    toast::failure(cx, Some("Could not restart"), &e);
                    st.launch_failed(&key, LaunchFailure::new(cli, e.message(), false, false), cx);
                });
            }
        })
        .detach();
    }

    /// A launch or restart of `key`'s session started, or it was terminated: its last
    /// failure is over.
    pub fn launch_started(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.failures.remove(key).is_some() {
            self.failures_gen += 1;
            cx.notify();
        }
    }

    /// A launch or restart of `key`'s session failed: its pane's spawn-failed screen says so.
    pub fn launch_failed(&mut self, key: &str, failure: LaunchFailure, cx: &mut Context<Self>) {
        if self.failures.get(key) != Some(&failure) {
            self.failures.insert(key.to_string(), failure);
            self.failures_gen += 1;
            cx.notify();
        }
    }

    /// Which change of the failed launches this is (not a counted read: the shell checks it
    /// on every notify, and reads the failures only when it moved).
    pub fn launch_failures_gen(&self) -> u64 {
        self.failures_gen
    }

    /// `key`'s session's last failed launch.
    pub fn launch_failure(&self, key: &str) -> Option<&LaunchFailure> {
        self.read();
        self.failures.get(key)
    }

    // ── Reads (the shell's, counted in tests) ────────────────────────────────

    fn read(&self) {
        #[cfg(test)]
        self.reads.set(self.reads.get() + 1);
    }

    pub fn transfer(&self, key: &str) -> Option<&TransferEntry> {
        self.read();
        self.transfers.get(key)
    }

    pub fn prompted(&self, key: &str) -> Option<CliKind> {
        self.read();
        self.prompted.get(key).copied()
    }

    pub fn restart_mark(&self, key: &str) -> Option<(CliKind, bool)> {
        self.read();
        self.restart.get(key).map(|m| (m.cli, m.before_mount))
    }

    pub fn version(&self, cli: CliKind) -> Option<&str> {
        self.read();
        self.versions.get(cli).as_deref()
    }

    /// `key`'s resume notice line, while it shows.
    pub fn resume_notice(&self, key: &str) -> Option<&str> {
        self.read();
        self.notices.get(key).map(|n| n.line.as_str())
    }

    /// The last status `key`'s pane reported (attaching until it reports one).
    pub fn pane_status(&self, key: &str) -> Status {
        self.read();
        self.statuses.get(key).copied().unwrap_or(Status::Attaching)
    }

    pub fn clock(&self) -> Arc<dyn Clock> {
        self.clock.clone()
    }

    #[cfg(test)]
    pub fn reads(&self) -> u64 {
        self.reads.get()
    }

    /// Hear `ev` as if the backend had sent it.
    #[cfg(test)]
    pub fn hear(&mut self, ev: Event, cx: &mut Context<Self>) {
        self.event(ev, cx);
    }
}

/// The installed version of each CLI, as the snapshot reports it.
fn versions_of(s: &AgentUpdatesSnapshot) -> ByCli<Option<String>> {
    ByCli::from_fn(|cli| s.agents.get(&cli).and_then(|e| e.installed.clone()))
}

#[cfg(test)]
#[path = "pane_overlay_store_tests.rs"]
mod tests;

/// Await a swap report nobody else reads; a failure (it stopped waiting) is logged.
async fn log_swap_report(request_id: i64, fut: BackendFuture<()>) {
    if let Err(e) = fut.await {
        eprintln!("keitora-app: drive swap {request_id}: {}", e.message());
    }
}

/// The toast for a worktree that opened a plain shell instead of its agent.
fn plain_shell_message(worktree: &str, why: &str) -> String {
    format!("@{worktree} opened a plain shell: {why}")
}

/// The toast for a confirmed swap the backend wouldn't start: expired, or why.
fn swap_not_started(e: &BackendError) -> String {
    match e {
        BackendError::Unavailable(m) if m == SWAP_NOT_WAITING => SWAP_EXPIRED.to_string(),
        other => format!("The swap didn't start: {}", other.message()),
    }
}

/// Run a backend call whose answer nobody reads (its errors are not shown either).
pub(crate) fn forget<T: Send + 'static>(fut: BackendFuture<T>, cx: &App) {
    cx.background_executor()
        .spawn(async move {
            let _ = fut.await;
        })
        .detach();
}

/// The backend call that starts a transfer or a switch.
pub(crate) fn start(
    sessions: &dyn Sessions,
    resolved: &str,
    worktree: &str,
    to: CliKind,
    mode: TransferMode,
    jsonl: Option<String>,
) -> BackendFuture<TransferOutcome> {
    let jsonl = match mode {
        TransferMode::Transfer => jsonl,
        TransferMode::Switch => None,
    };
    sessions.transfer(resolved, worktree, to, mode, jsonl)
}

/// The action a transfer's toast offers when its trail can be copied.
pub const COPY_DIAGNOSTICS: &str = "Copy diagnostics";
/// The toast once the diagnostics are on the clipboard.
pub const DIAGNOSTICS_COPIED: &str = "Diagnostics copied.";
/// The toast when the transfer left no trail to copy.
pub const NO_DIAGNOSTICS: &str = "No diagnostics available.";

/// "Copy diagnostics": `worktree`'s last transfer trail in `project` (resolved name) onto
/// the clipboard, and a toast that says how it went (React's `copyTransferDiagnostics`).
pub(crate) fn copy_diagnostics(
    sessions: Arc<dyn Sessions>,
    project: String,
    worktree: String,
    cx: &mut App,
) {
    let fut = sessions.transfer_diagnostics(&project, &worktree);
    cx.spawn(async move |cx| {
        let r = fut.await;
        cx.update(|cx| match r {
            Ok(Some(text)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                toast::show(cx, Toast::info(DIAGNOSTICS_COPIED));
            }
            Ok(None) => {
                toast::show(cx, Toast::info(NO_DIAGNOSTICS));
            }
            Err(e) => {
                toast::failure(cx, Some("Could not copy diagnostics"), &e);
            }
        });
    })
    .detach();
}
