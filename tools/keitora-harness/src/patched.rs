//! `--terminals isolated-patched`: the panes on a private patched keitora-herdr server
//! this run starts, through the app's isolated-server seam (the boot, the run that owns
//! the server, its teardown report). The server itself is the perf fork
//! ([`keitora_harness::isolated::PatchedSession`]).

use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::Arc;

use gpui_kit::App;
use keitora_app::boot::isolated::{start, Booted, IsolatedBoot};
#[cfg(windows)]
use keitora_app::boot::isolated::{Exited, ServerReport, ServerRun};
use keitora_app::boot::{Scenario, ScenarioCtx, Terminals};
use keitora_core::run::RunSettings;

use keitora_terminal::opener::OpenerKind;
#[cfg(windows)]
use serde_json::{json, Value};

/// The terminals on a private patched server: `pin`'s build (`--herdr-patched-bin`), else
/// the pinned sidecar build ([`keitora_probe::pick_fork_bin`]; a flagged path is checked by
/// the session's guards). `report` is the run's `--perf-out`: a trace the server wrote is
/// copied beside it at teardown.
pub fn patched_terminals(pin: Option<PathBuf>, report: Option<PathBuf>) -> Terminals {
    match keitora_probe::pick_fork_bin(pin.as_deref(), &|p: &Path| p.is_file()) {
        Ok(bin) => start(&PatchedBoot { bin, report }),
        Err(e) => Terminals::Failed(e),
    }
}

/// A plain run of the Demo world on a private patched server's terminals
/// (`--terminals isolated-patched`).
pub struct PatchedDemo {
    /// The patched build; `None` is the fork's default one.
    pub pin: Option<PathBuf>,
}

impl Scenario for PatchedDemo {
    fn links(&self) -> OpenerKind {
        OpenerKind::Real
    }

    fn terminals(&self, _: &RunSettings) -> Option<Terminals> {
        Some(patched_terminals(self.pin.clone(), None))
    }

    fn start(&self, _: ScenarioCtx, _: &mut App) {}
}

/// The real boot: [`keitora_harness::isolated::PatchedSession`] from `bin`.
pub struct PatchedBoot {
    // Read only by the Windows boot; elsewhere the boot refuses without it.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub bin: PathBuf,
    /// The run's report (`--perf-out`), beside which the server's trace is kept.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub report: Option<PathBuf>,
}

#[cfg(windows)]
impl IsolatedBoot for PatchedBoot {
    fn boot(&self) -> Result<Booted, String> {
        use keitora_harness::isolated::PatchedSession;
        use keitora_live::server::scratch_source::ScratchConfig;
        let (session, source) = PatchedSession::start(self.bin.clone(), ScratchConfig::default())
            .map_err(|e| e.to_string())?;
        let exited = match session.exit_signal() {
            Ok(rx) => rx,
            Err(e) => {
                // Without a watch on it the server cannot run: end it now.
                drop(source);
                let report = session.teardown();
                return Err(format!("{e} (teardown: {:?})", report.issues));
            }
        };
        let s = session.start_info();
        let pid = |p: Option<u32>| p.map_or_else(|| "none".to_string(), |p| p.to_string());
        eprintln!(
            "keitora-harness: private herdr {} running as pid {} (stock live server pid {}, managed server pid {} unchanged; evidence {:?})",
            s.version.as_deref().unwrap_or("?"),
            s.pid,
            pid(s.live_pid()),
            pid(s.managed_pid()),
            s.evidence
        );
        Ok((
            Arc::new(source),
            Box::new(PatchedRun {
                session,
                exited,
                report: self.report.clone(),
            }),
        ))
    }
}

#[cfg(not(windows))]
impl IsolatedBoot for PatchedBoot {
    fn boot(&self) -> Result<Booted, String> {
        Err("the private herdr server runs on Windows only".into())
    }
}

#[cfg(windows)]
struct PatchedRun {
    session: keitora_harness::isolated::PatchedSession,
    exited: Exited,
    /// The run's report, beside which the server's trace is kept.
    report: Option<PathBuf>,
}

#[cfg(windows)]
impl ServerRun for PatchedRun {
    fn start_json(&self) -> Value {
        let s = self.session.start_info();
        json!({
            "server": "private patched herdr",
            "version": s.version,
            "server_vars": s.server_vars,
            "evidence": s.evidence,
            "live_panes_before": s.live_panes,
            "stock_absent": s.live_pid().is_none(),
            "managed_present": s.managed_pid().is_some(),
        })
    }

    fn check(&self) -> Result<(), String> {
        self.session.check_alive().map_err(|e| e.to_string())
    }

    fn exited(&self) -> Exited {
        self.exited.clone()
    }

    fn teardown(self: Box<Self>) -> ServerReport {
        let trace = self.session.trace_file();
        let r = self.session.teardown();
        // After the server's Job ended (its trace is complete), before the home is left
        // behind. Best-effort: a failed copy is logged, never a failed run.
        let fork_trace =
            self.report.as_deref().map(|report| {
                match keitora_probe::copy_fork_trace(&trace, report) {
                    Ok(Some(dest)) => {
                        eprintln!("keitora-harness: fork trace copied to {}", dest.display());
                        true
                    }
                    Ok(None) => false,
                    Err(e) => {
                        eprintln!("keitora-harness: {e}");
                        false
                    }
                }
            });
        let t = r.teardown.as_ref();
        let diff = r.live_diff.as_ref();
        let json = json!({
            "clean": r.clean(),
            "issues": r.issues,
            "private_panes_left": r.iso_panes_left,
            "private_panes_under_root": r.iso_panes_under_root,
            "private_ledger_open": r.ledger_open.len(),
            "job_left": t.map(|t| t.job_left),
            "killed_stragglers": t.map(|t| t.killed.len()),
            "left_running": t.map(|t| t.left_running),
            "live_identity_changes": t.map(|t| t.live_changes),
            "shared_state_changes": t.map(|t| t.shared_state_changes),
            "live_leaks": t.map(|t| t.live_leaks),
            "live_panes_before": r.live_before,
            "live_panes_after": r.live_after,
            "live_panes_missing": diff.map(|d| d.missing.len()),
            "live_panes_changed": diff.map(|d| d.changed.len()),
            "live_panes_new": diff.map(|d| d.new.len()),
            "live_panes_identical": diff.map(|d| d.identical()),
            "fork_trace_copied": fork_trace,
        });
        let summary = if r.clean() {
            let panes = |n: Option<usize>| n.map_or_else(|| "none".to_string(), |n| n.to_string());
            format!(
                "clean (private panes left {:?}, live panes {} -> {}, live identity and shared state unchanged)",
                r.iso_panes_left,
                panes(r.live_before),
                panes(r.live_after)
            )
        } else {
            format!("NOT clean: {}", r.issues.join("; "))
        };
        ServerReport {
            clean: r.clean(),
            summary,
            json,
        }
    }
}
