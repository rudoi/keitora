//! The CLI-transfer phase machine (`src/lib/transferPhase.ts`): which worktrees are mid
//! transfer, what phase each is in, and what the app must do as the backend's signals arrive
//! (restart the pane, inject the handoff summary, toast, tell the backend the transfer
//! settled). Pure: the reducer returns effects instead of running them, and the app's store
//! owns the backstop timers. Also the transfer overlay's content (`TransferOverlay.tsx`).
//! The wire types are in `keitora_surfaces::transfer`.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::toast::queue::ToastKind;
use keitora_surfaces::providers::cli_title;
use keitora_surfaces::CliKind;

use keitora_surfaces::keys::transfer_key;
use keitora_surfaces::transfer::{TransferMode, TransferOutcome, TransferPhase, TransferProgress};

// ── The machine ──────────────────────────────────────────────────────────────

/// How long a transfer restart may take to report its spawn before the app gives up.
pub const RESTARTING_BACKSTOP: Duration = Duration::from_secs(120);

/// The wait before the first read of the restarted session's state, so a stale `idle` from
/// the replaced session cannot pass.
pub const INJECT_FIRST_DELAY: Duration = Duration::from_millis(800);
/// The gap between reads of the session's state while it is not yet idle.
pub const INJECT_POLL: Duration = Duration::from_millis(400);
/// How long the handoff injection waits for the session to read idle before giving up.
pub const INJECT_CAP: Duration = Duration::from_secs(15);

/// Where an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryPhase {
    Importing,
    Restarting,
}

/// What the transfer produced; decides the toast shown once the spawn settles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferResult {
    Imported,
    /// `reason_text` `None`: the strict launch fell back to fresh after a good import.
    Fresh {
        reason_text: Option<String>,
    },
    /// Codex to Claude.
    Done,
    /// A switch: the new agent starts fresh.
    Switched,
}

/// One worktree mid transfer (`TransferEntry`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferEntry {
    pub project: String,
    pub worktree: String,
    pub to: CliKind,
    pub mode: TransferMode,
    pub phase: EntryPhase,
    /// Milliseconds on the caller's clock at `Begin`: the overlay's elapsed clock.
    pub started_at_ms: i64,
    /// The latest progress event; advisory, only meaningful while importing.
    pub progress: Option<TransferProgress>,
    /// The user clicked Cancel (or the backend reported it is cancelling).
    pub cancelling: bool,
    /// `None` while importing (or, for a switch, until its outcome arrives).
    pub result: Option<TransferResult>,
}

/// Entries keyed by [`transfer_key`].
pub type TransferMap = BTreeMap<String, TransferEntry>;

/// How a transfer restart's spawn ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpawnResult {
    Ok,
    Err(String),
}

/// What happened (`TransferEvent`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferEvent {
    Begin {
        project: String,
        worktree: String,
        to: CliKind,
        now_ms: i64,
        mode: TransferMode,
    },
    Progress {
        key: String,
        progress: TransferProgress,
    },
    CancelRequested {
        key: String,
    },
    Outcome {
        key: String,
        outcome: TransferOutcome,
    },
    /// The transfer call failed: nothing changed.
    Failed {
        key: String,
        error: String,
    },
    SpawnSettled {
        key: String,
        result: SpawnResult,
    },
    /// The restart's resume notice (`pty://resume`).
    ResumeNotice {
        key: String,
        fell_back: bool,
    },
    Backstop {
        key: String,
    },
}

/// What the app must do (`TransferEffect`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferEffect {
    /// Restart the worktree's session for the transfer.
    Restart {
        project: String,
        worktree: String,
        fresh: bool,
    },
    InjectHandoff {
        project: String,
        worktree: String,
    },
    /// `diagnostics`: the transfer whose trail the toast offers to copy (project's
    /// resolved name, worktree), as React's Copy diagnostics; `None`: no action. React has
    /// one toast kind; the app's toasts have tones (`tone`: success, info or error).
    Toast {
        message: String,
        tone: ToastKind,
        diagnostics: Option<(String, String)>,
    },
    /// Tell the backend the transfer settled.
    Settle {
        project: String,
        worktree: String,
    },
    /// How the transfer ended, for a driver that asked for it.
    Report {
        project: String,
        worktree: String,
        ok: bool,
        message: String,
    },
}

/// One reduction: whether the map changed, and the effects to run in order.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct TransferStep {
    pub changed: bool,
    pub effects: Vec<TransferEffect>,
}

/// Apply `event` to `map`. An event for an unknown key, or for an entry in the wrong phase,
/// changes nothing (`changed` false), where React returns the same map object.
pub fn transfer_reduce(map: &mut TransferMap, event: TransferEvent) -> TransferStep {
    let key = match event {
        TransferEvent::Begin {
            project,
            worktree,
            to,
            now_ms,
            mode,
        } => {
            let key = transfer_key(&project, &worktree);
            if map.contains_key(&key) {
                return TransferStep::default();
            }
            // A switch has no import: it restarts once the backend reports the outcome, and
            // the restarting backstop covers the backend call too.
            let phase = match mode {
                TransferMode::Switch => EntryPhase::Restarting,
                TransferMode::Transfer => EntryPhase::Importing,
            };
            map.insert(
                key,
                TransferEntry {
                    project,
                    worktree,
                    to,
                    mode,
                    phase,
                    started_at_ms: now_ms,
                    progress: None,
                    cancelling: false,
                    result: None,
                },
            );
            return changed(Vec::new());
        }
        TransferEvent::Progress { ref key, .. }
        | TransferEvent::CancelRequested { ref key }
        | TransferEvent::Outcome { ref key, .. }
        | TransferEvent::Failed { ref key, .. }
        | TransferEvent::SpawnSettled { ref key, .. }
        | TransferEvent::ResumeNotice { ref key, .. }
        | TransferEvent::Backstop { ref key } => key.clone(),
    };
    let Some(e) = map.get_mut(&key) else {
        return TransferStep::default();
    };
    let target = (e.project.clone(), e.worktree.clone());
    let restart = |fresh| TransferEffect::Restart {
        project: target.0.clone(),
        worktree: target.1.clone(),
        fresh,
    };
    match event {
        TransferEvent::Begin { .. } => unreachable!("handled above"),
        TransferEvent::Progress { progress, .. } => {
            if e.phase != EntryPhase::Importing {
                return TransferStep::default();
            }
            e.cancelling = e.cancelling || progress.phase == TransferPhase::Cancelling;
            e.progress = Some(progress);
            changed(Vec::new())
        }
        TransferEvent::CancelRequested { .. } => {
            if e.phase != EntryPhase::Importing || e.to != CliKind::Codex || e.cancelling {
                return TransferStep::default();
            }
            e.cancelling = true;
            changed(Vec::new())
        }
        TransferEvent::Outcome { outcome, .. } => {
            if !awaiting_outcome(e) {
                return TransferStep::default();
            }
            match outcome {
                TransferOutcome::Imported { .. } => {
                    e.phase = EntryPhase::Restarting;
                    e.result = Some(TransferResult::Imported);
                    changed(vec![restart(false)])
                }
                TransferOutcome::Fresh { reason_text } => {
                    e.phase = EntryPhase::Restarting;
                    e.result = Some(TransferResult::Fresh {
                        reason_text: Some(reason_text),
                    });
                    changed(vec![restart(true)])
                }
                // The handoff is injected only once the restarted Claude reported its spawn.
                TransferOutcome::Done => {
                    e.phase = EntryPhase::Restarting;
                    e.result = Some(TransferResult::Done);
                    changed(vec![restart(false)])
                }
                TransferOutcome::Cancelled => finish(
                    map,
                    &key,
                    "Transfer cancelled.".into(),
                    ToastKind::Info,
                    false,
                    false,
                ),
                TransferOutcome::Switched { .. } => {
                    if e.mode != TransferMode::Switch {
                        return TransferStep::default();
                    }
                    e.result = Some(TransferResult::Switched);
                    changed(vec![restart(true)])
                }
            }
        }
        TransferEvent::Failed { error, .. } => {
            if !awaiting_outcome(e) {
                return TransferStep::default();
            }
            let diagnostics = codex_diagnostics(e);
            finish(map, &key, error, ToastKind::Error, diagnostics, false)
        }
        TransferEvent::SpawnSettled { result, .. } => {
            // A switch's restart has not been asked for before its outcome arrived.
            if e.phase != EntryPhase::Restarting || e.result.is_none() {
                return TransferStep::default();
            }
            match result {
                SpawnResult::Ok => {
                    let diagnostics = matches!(
                        e.result,
                        Some(TransferResult::Fresh { .. } | TransferResult::Imported)
                    );
                    let tone = if matches!(e.result, Some(TransferResult::Fresh { .. })) {
                        ToastKind::Info
                    } else {
                        ToastKind::Success
                    };
                    let done = e.result == Some(TransferResult::Done);
                    let message = result_toast(e);
                    let mut step = finish(map, &key, message, tone, diagnostics, true);
                    if done {
                        step.effects.push(TransferEffect::InjectHandoff {
                            project: target.0,
                            worktree: target.1,
                        });
                    }
                    step
                }
                SpawnResult::Err(error) => {
                    let diagnostics = codex_diagnostics(e);
                    finish(map, &key, error, ToastKind::Error, diagnostics, false)
                }
            }
        }
        TransferEvent::ResumeNotice { fell_back, .. } => {
            if e.phase != EntryPhase::Restarting
                || e.to != CliKind::Codex
                || !fell_back
                || e.result != Some(TransferResult::Imported)
            {
                return TransferStep::default();
            }
            e.result = Some(TransferResult::Fresh { reason_text: None });
            changed(Vec::new())
        }
        TransferEvent::Backstop { .. } => {
            if e.phase != EntryPhase::Restarting {
                return TransferStep::default();
            }
            let diagnostics = codex_diagnostics(e);
            let message = backstop_message(e);
            finish(map, &key, message, ToastKind::Error, diagnostics, false)
        }
    }
}

fn changed(effects: Vec<TransferEffect>) -> TransferStep {
    TransferStep {
        changed: true,
        effects,
    }
}

/// Whether the entry still waits for the backend's outcome: a transfer while importing, a
/// switch while restarting with no result yet.
fn awaiting_outcome(e: &TransferEntry) -> bool {
    e.phase == EntryPhase::Importing
        || (e.mode == TransferMode::Switch
            && e.phase == EntryPhase::Restarting
            && e.result.is_none())
}

/// Diagnostics are offered only for Codex-bound transfers; never for a switch.
fn codex_diagnostics(e: &TransferEntry) -> bool {
    e.mode == TransferMode::Transfer && e.to == CliKind::Codex
}

/// Remove the entry, toast `message`, settle and report (`ok` only for a restart that
/// spawned). Every terminal path goes through here.
fn finish(
    map: &mut TransferMap,
    key: &str,
    message: String,
    tone: ToastKind,
    diagnostics: bool,
    ok: bool,
) -> TransferStep {
    let Some(e) = map.remove(key) else {
        return TransferStep::default();
    };
    let diagnostics = diagnostics.then(|| (e.project.clone(), e.worktree.clone()));
    changed(vec![
        TransferEffect::Toast {
            message: message.clone(),
            tone,
            diagnostics,
        },
        TransferEffect::Settle {
            project: e.project.clone(),
            worktree: e.worktree.clone(),
        },
        TransferEffect::Report {
            project: e.project,
            worktree: e.worktree,
            ok,
            message,
        },
    ])
}

/// Whether two entries render the same (`sameVisibleEntry`): phase, cancelling, and the
/// progress phase and message.
pub fn same_visible_entry(a: &TransferEntry, b: &TransferEntry) -> bool {
    a.phase == b.phase
        && a.cancelling == b.cancelling
        && a.progress.as_ref().map(|p| p.phase) == b.progress.as_ref().map(|p| p.phase)
        && a.progress.as_ref().map(|p| &p.message) == b.progress.as_ref().map(|p| &p.message)
}

/// The toast for a transfer whose restart spawned (`resultToast`).
pub fn result_toast(e: &TransferEntry) -> String {
    match &e.result {
        Some(TransferResult::Fresh { reason_text }) => fresh_toast_message(reason_text.as_deref()),
        Some(TransferResult::Switched) => {
            format!("Switched {} to {}.", e.worktree, cli_title(e.to))
        }
        _ => format!("Transferred {} to {}.", e.worktree, cli_title(e.to)),
    }
}

/// The toast for a transfer that ended on a fresh Codex session (`freshToastMessage`).
pub fn fresh_toast_message(reason_text: Option<&str>) -> String {
    match reason_text {
        None => "Codex couldn't resume the imported conversation. Started a fresh Codex session."
            .to_string(),
        Some(r) => {
            format!("Couldn't carry the Claude history over ({r}). Started a fresh Codex session.")
        }
    }
}

/// The toast for a restart that never reported its spawn (`backstopMessage`).
pub fn backstop_message(e: &TransferEntry) -> String {
    format!(
        "{} did not report that it started within {} seconds. Check the {} pane.",
        cli_title(e.to),
        RESTARTING_BACKSTOP.as_secs(),
        e.worktree
    )
}

/// The overlay's line for the latest progress event (`progressLabel`).
pub fn progress_label(p: Option<&TransferProgress>) -> &'static str {
    let Some(p) = p else {
        return "Preparing transfer…";
    };
    match p.phase {
        TransferPhase::Preflight => "Checking the Claude session…",
        TransferPhase::StartingCodex => "Starting Codex…",
        TransferPhase::Initializing => "Initializing Codex…",
        TransferPhase::Importing => "Importing the conversation…",
        TransferPhase::AwaitingCompletion => "Waiting for Codex to finish the import…",
        TransferPhase::ReadingLedger => "Checking the imported session…",
        TransferPhase::Persisting => "Saving the transfer…",
        TransferPhase::Cancelling => "Cancelling…",
    }
}

/// `ms` as `m:ss`; negative durations read as zero (`formatElapsed`).
pub fn format_elapsed(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Whether the overlay's Cancel is live (`canCancel`).
pub fn can_cancel(e: &TransferEntry) -> bool {
    let late = e.progress.as_ref().is_some_and(|p| {
        matches!(
            p.phase,
            TransferPhase::Persisting | TransferPhase::Cancelling
        )
    });
    e.phase == EntryPhase::Importing && e.to == CliKind::Codex && !e.cancelling && !late
}

/// Whether terminal input is blocked (`blocksInput`).
#[cfg(test)]
pub fn blocks_input(e: Option<&TransferEntry>) -> bool {
    e.is_some_and(|e| {
        e.phase == EntryPhase::Importing || (e.mode == TransferMode::Switch && e.result.is_none())
    })
}

/// The refusal when one is already in flight for the worktree (React's two texts).
pub fn already_in_flight_message(mode: TransferMode) -> &'static str {
    match mode {
        TransferMode::Transfer => "A transfer is already in progress for this worktree.",
        TransferMode::Switch => "A transfer or switch is already in progress for this worktree.",
    }
}

// ── The overlay ──────────────────────────────────────────────────────────────

/// What the transfer overlay shows (`TransferOverlay.tsx`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferOverlayView {
    /// The spinner's accessible label: `Switching` or `Transferring`.
    pub spinner_label: &'static str,
    /// The headline.
    pub title: String,
    /// The progress label (importing only).
    pub progress: Option<&'static str>,
    /// Secondary lines, in order.
    pub details: Vec<String>,
    /// `(label, enabled)`, only for an importing Claude→Codex transfer.
    pub cancel: Option<(&'static str, bool)>,
    /// The elapsed line ticks: re-render once a second while true.
    pub ticking: bool,
}

/// The overlay for `e` at `now_ms` on the entry's clock.
pub fn transfer_overlay_view(e: &TransferEntry, now_ms: i64) -> TransferOverlayView {
    let switching = e.mode == TransferMode::Switch;
    let spinner_label = if switching {
        "Switching"
    } else {
        "Transferring"
    };
    let to = cli_title(e.to);
    if switching && e.result.is_none() {
        return TransferOverlayView {
            spinner_label,
            title: format!("Switching to {to}…"),
            progress: None,
            details: Vec::new(),
            cancel: None,
            ticking: false,
        };
    }
    if !switching && e.phase == EntryPhase::Importing {
        let mut details = Vec::new();
        if let Some(m) = e
            .progress
            .as_ref()
            .and_then(|p| p.message.as_deref())
            .filter(|m| !m.is_empty())
        {
            details.push(m.to_string());
        }
        details.push(format!(
            "Elapsed {}",
            format_elapsed(now_ms - e.started_at_ms)
        ));
        details.push("Input is paused while the conversation is imported.".to_string());
        let cancel = (e.to == CliKind::Codex).then(|| {
            let label = if e.cancelling {
                "Cancelling…"
            } else {
                "Cancel"
            };
            (label, can_cancel(e))
        });
        return TransferOverlayView {
            spinner_label,
            title: format!("Transferring to {to}…"),
            progress: Some(progress_label(e.progress.as_ref())),
            details,
            cancel,
            ticking: true,
        };
    }
    TransferOverlayView {
        spinner_label,
        title: format!("Starting {to}…"),
        progress: None,
        details: Vec::new(),
        cancel: None,
        ticking: false,
    }
}

#[cfg(test)]
#[path = "transfer_phase_tests.rs"]
mod tests;
