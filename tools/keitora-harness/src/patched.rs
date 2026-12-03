//! `--terminals isolated-patched`: the panes on a private patched keitora-herdr server
//! this run starts, through the app's isolated-server seam (the boot, the run that owns
//! the server, its teardown report). The server itself is the perf fork
//! ([`keitora_harness::isolated::PatchedSession`]).

use std::path::PathBuf;
#[cfg(windows)]
use std::sync::Arc;

use gpui_kit::App;
use keitora_app::boot::isolated::{start, Booted, IsolatedBoot};
#[cfg(windows)]
use keitora_app::boot::isolated::{Exited, ServerReport, ServerRun};
use keitora_app::boot::{Scenario, ScenarioCtx, Terminals};
use keitora_core::run::RunSettings;
use keitora_harness::isolated::default_fork_bin;
use keitora_terminal::opener::OpenerKind;
#[cfg(windows)]
use serde_json::{json, Value};

/// The terminals on a private patched server: `pin`'s build, else the fork's default one
/// under the run's local app data.
pub fn patched_terminals(pin: Option<PathBuf>, settings: &RunSettings) -> Terminals {
    match pin.or_else(|| default_fork_bin(settings.spawn_env.pairs())) {
        Some(bin) => start(&PatchedBoot { bin }),
        None => Terminals::Failed("No LOCALAPPDATA to find the patched herdr in".into()),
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

    fn terminals(&self, settings: &RunSettings) -> Option<Terminals> {
        Some(patched_terminals(self.pin.clone(), settings))
    }

    fn start(&self, _: ScenarioCtx, _: &mut App) {}
}

/// The real boot: [`keitora_harness::isolated::PatchedSession`] from `bin`.
pub struct PatchedBoot {
    // Read only by the Windows boot; elsewhere the boot refuses without it.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub bin: PathBuf,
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
        eprintln!(
            "keitora-harness: private herdr {} running as pid {} (live server pid {} unchanged; evidence {:?})",
            s.version.as_deref().unwrap_or("?"),
            s.pid,
            s.live_pid,
            s.evidence
        );
        Ok((Arc::new(source), Box::new(PatchedRun { session, exited })))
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
        })
    }

    fn check(&self) -> Result<(), String> {
        self.session.check_alive().map_err(|e| e.to_string())
    }

    fn exited(&self) -> Exited {
        self.exited.clone()
    }

    fn teardown(self: Box<Self>) -> ServerReport {
        let r = self.session.teardown();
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
        });
        let summary = if r.clean() {
            format!(
                "clean (private panes left {:?}, live panes {} -> {:?}, live identity and shared state unchanged)",
                r.iso_panes_left, r.live_before, r.live_after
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
