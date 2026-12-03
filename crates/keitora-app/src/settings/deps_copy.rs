//! The dependency surfaces' rules (`src/lib/deps.ts`): the rail's dependency line, the
//! running and failed run's copy, the upgrade dialog, the "Replace existing herdr?"
//! question and the Settings "Dependencies" section. The rail's line shows the stage label
//! without the download progress (it is fed no progress events).

use crate::banners::update::format_progress;
use crate::dialog::copy::running_sessions_label;
use keitora_core::deps::floor::HERDR_FLOOR;
use keitora_surfaces::types::{
    DepsFailureKind, DepsNextStep, DepsProgressEvent, DepsRunState, DepsStage, DepsStatus,
    DepsTier, DoctorAction, DoctorRow, DoctorStatus, FloorState, ManualRoute, UpgradePromptKind,
    UpgradeRoute,
};

/// The deps line's tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CardTone {
    Info,
    Warn,
    Error,
}

/// What the deps line's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CardActionKind {
    Install,
    Upgrade,
    RestartToFinish,
    TryDirect,
}

/// The button beside the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardAction {
    pub kind: CardActionKind,
    pub label: String,
}

/// The rail's dependency line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardModel {
    pub text: String,
    pub tone: CardTone,
    pub action: Option<CardAction>,
    /// An install is running: the button area shows progress instead.
    pub busy: bool,
}

/// A stage as the line shows it.
pub fn stage_label(stage: DepsStage) -> &'static str {
    match stage {
        DepsStage::Checking => "Checking for a release…",
        DepsStage::Downloading => "Downloading…",
        DepsStage::Installing => "Installing…",
        DepsStage::Verifying => "Verifying…",
        DepsStage::Restarting => "Restarting herdr…",
        DepsStage::Done => "Done",
        DepsStage::Failed => "Failed",
    }
}

/// What went wrong, in one plain sentence per failure kind.
pub fn failure_copy(kind: DepsFailureKind) -> &'static str {
    match kind {
        DepsFailureKind::Offline => {
            "You appear to be offline. Check your connection and try again."
        }
        DepsFailureKind::Network => {
            "The download failed. A proxy, firewall or TLS problem may be blocking it."
        }
        DepsFailureKind::PolicyBlocked => "A system policy blocked the install script.",
        DepsFailureKind::Checksum => {
            "The download didn't match its checksum, so nothing was installed."
        }
        DepsFailureKind::BlockedByAv => {
            "Antivirus software blocked herdr. Allow it, then try again."
        }
        DepsFailureKind::Timeout => "The install took too long and was stopped.",
        DepsFailureKind::Incomplete => "The install didn't finish: herdr isn't where it should be.",
        DepsFailureKind::TooOldAfterInstall => {
            "The installed herdr is still older than Keitora needs."
        }
        DepsFailureKind::NoCompatibleRelease => {
            "No herdr release works with this Keitora on this machine yet."
        }
        DepsFailureKind::Other => "The install failed.",
    }
}

fn action(kind: CardActionKind, label: &str) -> Option<CardAction> {
    Some(CardAction {
        kind,
        label: label.to_string(),
    })
}

fn card(text: String, tone: CardTone, action: Option<CardAction>) -> Option<CardModel> {
    Some(CardModel {
        text,
        tone,
        action,
        busy: false,
    })
}

/// The rail's dependency line, or `None` when herdr is fine and nothing is running.
pub fn card_model(snapshot: Option<&DepsStatus>) -> Option<CardModel> {
    let s = snapshot?;
    match &s.run {
        DepsRunState::Running { stage, upgrade, .. } => {
            let verb = if *upgrade {
                "Upgrading herdr"
            } else {
                "Installing herdr"
            };
            return Some(CardModel {
                text: format!("{verb}: {}", stage_label(*stage)),
                tone: CardTone::Info,
                action: None,
                busy: true,
            });
        }
        DepsRunState::Failed { kind, next, .. } => {
            let act = if *next == DepsNextStep::TryDirect {
                action(CardActionKind::TryDirect, "Try direct download")
            } else if s.herdr_installed {
                None
            } else {
                action(CardActionKind::Install, "Retry")
            };
            return card(failure_copy(*kind).to_string(), CardTone::Error, act);
        }
        DepsRunState::Done {
            restart_pending: true,
            ..
        } => {
            return card(
                "herdr is installed and starts once recovery settles.".to_string(),
                CardTone::Info,
                None,
            );
        }
        _ => {}
    }
    if !s.herdr_installed {
        let act = s
            .platform
            .as_ref()
            .and_then(|_| action(CardActionKind::Install, "Install herdr"));
        return card("herdr is not installed.".to_string(), CardTone::Error, act);
    }
    match &s.floor {
        FloorState::TooOld { found } => card(
            format!("herdr {found} is older than Keitora needs ({HERDR_FLOOR}+)."),
            CardTone::Warn,
            action(CardActionKind::Upgrade, "Upgrade"),
        ),
        FloorState::ProtocolMismatch { found, want, newer } => {
            if *newer {
                card(
                    format!("herdr speaks protocol {found}, newer than this Keitora ({want}). Panes can't open."),
                    CardTone::Error,
                    action(CardActionKind::Upgrade, "Resolve"),
                )
            } else {
                card(
                    format!(
                        "herdr speaks protocol {found}; Keitora needs {want}. Panes can't open."
                    ),
                    CardTone::Error,
                    action(CardActionKind::Upgrade, "Upgrade"),
                )
            }
        }
        FloorState::RestartToFinish { binary, server } => card(
            format!("herdr {binary} is installed; {server} is still running."),
            CardTone::Info,
            action(CardActionKind::RestartToFinish, "Restart to finish"),
        ),
        FloorState::BundledMismatch { found, want } => card(
            format!(
                "The bundled terminal server is {found}, but this {app} needs {want}. Reinstall {app}.",
                app = keitora_surfaces::brand::APP_NAME
            ),
            CardTone::Error,
            None,
        ),
        FloorState::Ok | FloorState::Unknown => None,
    }
}

/// The running run's label, with a percentage or size while downloading (when `progress`
/// belongs to this run and has bytes).
pub fn run_label(run_id: u64, stage: DepsStage, progress: Option<&DepsProgressEvent>) -> String {
    match progress {
        Some(p) if stage == DepsStage::Downloading && p.run_id == run_id && p.downloaded > 0 => {
            format_progress(p.downloaded, p.total)
        }
        _ => stage_label(stage).to_string(),
    }
}

/// herdr is installed but too old or speaks the wrong protocol: something must change.
pub fn is_below_floor(floor: &FloorState) -> bool {
    matches!(
        floor,
        FloorState::TooOld { .. } | FloorState::ProtocolMismatch { .. }
    )
}

/// herdr speaks a newer protocol than Keitora: upgrading herdr can't help.
pub fn is_newer_protocol(floor: &FloorState) -> bool {
    matches!(floor, FloorState::ProtocolMismatch { newer: true, .. })
}

/// The fix for a herdr ahead of Keitora, in one sentence.
fn newer_protocol_copy(found: &str, want: u32) -> String {
    format!(
        "herdr speaks protocol {found}, newer than this Keitora ({want}). Update Keitora, or install a Keitora-managed herdr that speaks protocol {want}."
    )
}

/// A failed run as every surface shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunFailure {
    /// The plain sentence for the failure kind.
    pub text: String,
    /// The backend's own message.
    pub message: String,
    /// Offer "Try direct download".
    pub try_direct: bool,
}

/// The running run's label and the failed run's copy, shared by every surface.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunView {
    pub running: Option<String>,
    pub failure: Option<RunFailure>,
}

/// The running label and failure of the snapshot's run.
pub fn run_view(snapshot: Option<&DepsStatus>, progress: Option<&DepsProgressEvent>) -> RunView {
    match snapshot.map(|s| &s.run) {
        Some(DepsRunState::Running { run_id, stage, .. }) => RunView {
            running: Some(run_label(*run_id, *stage, progress)),
            failure: None,
        },
        Some(DepsRunState::Failed {
            kind,
            message,
            next,
            ..
        }) => RunView {
            running: None,
            failure: Some(RunFailure {
                text: failure_copy(*kind).to_string(),
                message: message.clone(),
                try_direct: *next == DepsNextStep::TryDirect,
            }),
        },
        _ => RunView::default(),
    }
}

// ── Upgrade dialog ────────────────────────────────────────────────────────────

/// The upgrade dialog's main button: Upgrade, or a managed copy for an external install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogPrimary {
    pub label: String,
    /// The tier to install with; `None` lets the backend pick.
    pub tier: Option<DepsTier>,
}

/// The upgrade dialog's content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogModel {
    pub title: String,
    pub body: String,
    /// No "Later" and no snooze: panes can't open until this is fixed.
    pub hard: bool,
    /// The package manager's instruction when herdr was installed outside Keitora.
    pub external: Option<String>,
    pub primary: DialogPrimary,
    /// Running sessions an upgrade restarts (0: no confirmation needed).
    pub live_sessions: usize,
    /// Progress while an install runs (the buttons are disabled).
    pub running: Option<String>,
    pub failure: Option<RunFailure>,
}

/// The upgrade dialog, or `None` when it should be closed. Driven by the backend's prompt;
/// `forced` (an Upgrade button elsewhere) opens it from the floor when the prompt was
/// snoozed. Never shown while the upgrade only needs a restart.
pub fn dialog_model(
    snapshot: Option<&DepsStatus>,
    forced: bool,
    progress: Option<&DepsProgressEvent>,
) -> Option<DialogModel> {
    let s = snapshot?;
    let floor = &s.floor;
    if matches!(floor, FloorState::RestartToFinish { .. }) {
        return None;
    }
    let (kind, found, hard) = match (&s.prompt, floor) {
        (Some(p), _) => (p.kind, p.found.clone(), p.hard),
        (None, FloorState::TooOld { found }) if forced => {
            (UpgradePromptKind::TooOld, found.clone(), false)
        }
        (None, FloorState::ProtocolMismatch { found, .. }) if forced => {
            (UpgradePromptKind::ProtocolMismatch, found.to_string(), true)
        }
        _ => return None,
    };
    let want = match floor {
        FloorState::ProtocolMismatch { want, .. } => Some(*want),
        _ => None,
    };
    let view = run_view(Some(s), progress);
    if let (UpgradePromptKind::ProtocolMismatch, true, Some(want)) =
        (kind, is_newer_protocol(floor), want)
    {
        // Upgrading herdr can't fix this, and neither can the package manager's upgrade.
        return Some(DialogModel {
            title: "herdr is newer than Keitora".to_string(),
            body: format!(
                "{} Panes can't open until then.",
                newer_protocol_copy(&found, want)
            ),
            hard,
            external: None,
            primary: DialogPrimary {
                label: "Install a compatible herdr".to_string(),
                tier: Some(DepsTier::Direct),
            },
            live_sessions: s.live_sessions,
            running: view.running,
            failure: view.failure,
        });
    }
    let body = match kind {
        UpgradePromptKind::TooOld => {
            format!("herdr {found} is older than Keitora needs ({HERDR_FLOOR}+). Upgrade now?")
        }
        UpgradePromptKind::ProtocolMismatch => {
            let needs = want
                .map(|w| format!("; Keitora needs {w}"))
                .unwrap_or_default();
            format!(
                "herdr speaks protocol {found}{needs}. Panes can't open until herdr is upgraded."
            )
        }
    };
    let external = match &s.route {
        Some(UpgradeRoute::External { instruction }) => Some(instruction.clone()),
        _ => None,
    };
    let primary = if external.is_some() {
        DialogPrimary {
            label: "Install a Keitora-managed copy instead".to_string(),
            tier: Some(DepsTier::Direct),
        }
    } else {
        DialogPrimary {
            label: "Upgrade".to_string(),
            tier: None,
        }
    };
    Some(DialogModel {
        title: match kind {
            UpgradePromptKind::TooOld => "Upgrade herdr?",
            UpgradePromptKind::ProtocolMismatch => "herdr needs an upgrade",
        }
        .to_string(),
        body,
        hard,
        external,
        primary,
        live_sessions: s.live_sessions,
        running: view.running,
        failure: view.failure,
    })
}

/// What the user picked in "Replace existing herdr?".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverwriteChoice {
    Replace,
    /// Keep it and install a separate Keitora-managed copy.
    Keep,
    /// Cancel, Escape or an outside click.
    Cancel,
}

/// The install an answer starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallRequest {
    pub tier: Option<DepsTier>,
    pub confirm_overwrite: bool,
}

/// Whether an install with `tier` asks "Replace existing herdr?" first: the vendor script
/// would overwrite a herdr Keitora didn't install. A direct install never touches it.
pub fn asks_overwrite(overwrite_target: Option<&str>, tier: Option<DepsTier>) -> bool {
    overwrite_target.is_some() && tier != Some(DepsTier::Direct)
}

/// The install a "Replace existing herdr?" answer starts, or `None` for none. Replace lets
/// the script overwrite it; Keep installs a separate Keitora-managed copy; dismissing the
/// question installs nothing.
pub fn overwrite_install(
    choice: OverwriteChoice,
    tier: Option<DepsTier>,
) -> Option<InstallRequest> {
    match choice {
        OverwriteChoice::Replace => Some(InstallRequest {
            tier,
            confirm_overwrite: true,
        }),
        OverwriteChoice::Keep => Some(InstallRequest {
            tier: Some(DepsTier::Direct),
            confirm_overwrite: false,
        }),
        OverwriteChoice::Cancel => None,
    }
}

/// The "Replace existing herdr?" question's copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverwriteQuestion {
    pub title: &'static str,
    pub body: String,
    pub confirm_label: &'static str,
    pub alt_label: &'static str,
    pub cancel_label: &'static str,
}

/// The question asked before an install would replace the herdr at `target`.
pub fn overwrite_question(target: &str) -> OverwriteQuestion {
    OverwriteQuestion {
        title: "Replace existing herdr?",
        body: format!(
            "Keitora didn't install the herdr at {target}. Replace it, or keep it and install a separate copy for Keitora."
        ),
        confirm_label: "Replace",
        alt_label: "Keep it, install a copy",
        cancel_label: "Cancel",
    }
}

/// The confirmation before an upgrade restarts live sessions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpgradeConfirmCopy {
    pub title: &'static str,
    pub description: String,
    pub confirm_label: &'static str,
}

/// The confirmation's copy for `live_sessions` running sessions.
pub fn upgrade_confirm_copy(live_sessions: usize) -> UpgradeConfirmCopy {
    let sessions = running_sessions_label(u32::try_from(live_sessions).unwrap_or(u32::MAX));
    UpgradeConfirmCopy {
        title: "Upgrade herdr?",
        description: format!(
            "Upgrading restarts herdr and interrupts {sessions} mid-turn. Their agents resume afterwards with their conversation transcript kept."
        ),
        confirm_label: "Upgrade",
    }
}

// ── Settings section ──────────────────────────────────────────────────────────

/// A settings row's detail tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowTone {
    Ok,
    Warn,
    Error,
    Muted,
}

/// What a settings row's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowActionKind {
    Install,
    Upgrade,
    Browse,
    RestartToFinish,
}

/// A settings row's button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowAction {
    pub kind: RowActionKind,
    pub label: String,
}

/// One row of the Dependencies section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsRow {
    pub tool: String,
    /// The version, or why there isn't one.
    pub detail: String,
    pub tone: RowTone,
    pub path: Option<String>,
    pub action: Option<RowAction>,
    /// The install command for a missing agent CLI Keitora doesn't install itself.
    pub hint: Option<String>,
}

/// The Dependencies section's rows and status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsModel {
    pub rows: Vec<SettingsRow>,
    /// The pinned herdr, shown with "Clear (use discovery)".
    pub pinned: Option<String>,
    pub running: Option<String>,
    pub failure: Option<RunFailure>,
    /// The manual commands when Keitora can't install on this machine.
    pub manual: Option<ManualRoute>,
}

fn row_action(kind: RowActionKind) -> RowAction {
    let label = match kind {
        RowActionKind::Install => "Install",
        RowActionKind::Upgrade => "Upgrade",
        RowActionKind::Browse => "Browse…",
        RowActionKind::RestartToFinish => "Restart to finish",
    };
    RowAction {
        kind,
        label: label.to_string(),
    }
}

fn row_detail(row: &DoctorRow) -> (String, RowTone) {
    match row.status {
        DoctorStatus::Ok => (
            row.version.clone().unwrap_or_else(|| "found".to_string()),
            RowTone::Ok,
        ),
        DoctorStatus::Missing => (
            "not found".to_string(),
            if row.tool == "herdr" {
                RowTone::Error
            } else {
                RowTone::Muted
            },
        ),
        DoctorStatus::TooOld => (
            format!(
                "{}, needs {}+",
                row.version.as_deref().unwrap_or("?"),
                row.floor.clone().unwrap_or_else(|| HERDR_FLOOR.to_string())
            ),
            RowTone::Warn,
        ),
        DoctorStatus::Unknown => ("version unknown".to_string(), RowTone::Muted),
    }
}

/// The herdr row as the floor overrides it: restart to finish, or a protocol mismatch.
fn herdr_floor_row(base: SettingsRow, floor: &FloorState) -> SettingsRow {
    match floor {
        FloorState::RestartToFinish { binary, server } => SettingsRow {
            detail: format!("{binary} installed, {server} running"),
            tone: RowTone::Warn,
            action: Some(row_action(RowActionKind::RestartToFinish)),
            ..base
        },
        FloorState::ProtocolMismatch { found, want, newer } => {
            let mut action = row_action(RowActionKind::Upgrade);
            if *newer {
                action.label = "Resolve".to_string();
            }
            SettingsRow {
                detail: if *newer {
                    format!("protocol {found}, newer than Keitora's {want}")
                } else {
                    format!("protocol {found}, needs {want}")
                },
                tone: RowTone::Error,
                action: Some(action),
                ..base
            }
        }
        _ => base,
    }
}

/// The Dependencies section's rows from the doctor's, with the snapshot's run, pin and
/// manual route.
pub fn settings_model(
    snapshot: Option<&DepsStatus>,
    rows: &[DoctorRow],
    progress: Option<&DepsProgressEvent>,
) -> SettingsModel {
    let unsupported = snapshot.is_some_and(|s| s.platform.is_none());
    let out = rows
        .iter()
        .map(|row| {
            let (detail, tone) = row_detail(row);
            // Keitora can't install on an unsupported platform; offer Browse instead.
            let kind = row.action.map(|a| match a {
                DoctorAction::Install if unsupported => RowActionKind::Browse,
                DoctorAction::Install => RowActionKind::Install,
                DoctorAction::Upgrade => RowActionKind::Upgrade,
                DoctorAction::Browse => RowActionKind::Browse,
            });
            let base = SettingsRow {
                tool: row.tool.clone(),
                detail,
                tone,
                path: row.path.clone(),
                action: kind.map(row_action),
                hint: row.hint.clone(),
            };
            match snapshot {
                Some(s) if row.tool == "herdr" => herdr_floor_row(base, &s.floor),
                _ => base,
            }
        })
        .collect();
    let view = run_view(snapshot, progress);
    SettingsModel {
        rows: out,
        pinned: snapshot.and_then(|s| s.pinned_bin.clone()),
        running: view.running,
        failure: view.failure,
        manual: snapshot
            .filter(|s| s.platform.is_none() || s.manual.reason.is_some())
            .map(|s| s.manual.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::types::{ManualCommand, ManualReason, UpgradePrompt};

    fn snap() -> DepsStatus {
        DepsStatus {
            herdr_installed: true,
            floor: FloorState::Ok,
            platform: Some("windows-x86_64".into()),
            run: DepsRunState::Idle,
            ..Default::default()
        }
    }

    fn running(stage: DepsStage, upgrade: bool) -> DepsRunState {
        DepsRunState::Running {
            run_id: 1,
            tier: "direct".into(),
            stage,
            upgrade,
        }
    }

    fn failed(next: DepsNextStep) -> DepsRunState {
        DepsRunState::Failed {
            run_id: 1,
            kind: DepsFailureKind::Network,
            message: "boom".into(),
            next,
        }
    }

    fn missing() -> DepsStatus {
        DepsStatus {
            herdr_installed: false,
            ..snap()
        }
    }

    #[test]
    fn none_before_a_snapshot_and_when_herdr_is_fine() {
        assert_eq!(card_model(None), None);
        assert_eq!(card_model(Some(&snap())), None);
        let unknown = DepsStatus {
            floor: FloorState::Unknown,
            ..snap()
        };
        assert_eq!(card_model(Some(&unknown)), None);
    }

    /// A bundled build mismatch can't be fixed by installing herdr: the card says to reinstall
    /// the app, with no install or upgrade button.
    #[test]
    fn a_bundled_mismatch_asks_to_reinstall_the_app() {
        let s = DepsStatus {
            floor: FloorState::BundledMismatch {
                found: "0.9.5".into(),
                want: "0.9.5-keitora.0123456789ab".into(),
            },
            ..snap()
        };
        let m = card_model(Some(&s)).unwrap();
        assert_eq!(m.tone, CardTone::Error);
        assert_eq!(m.action, None);
        assert_eq!(
            m.text,
            format!(
                "The bundled terminal server is 0.9.5, but this {app} needs \
                 0.9.5-keitora.0123456789ab. Reinstall {app}.",
                app = keitora_surfaces::brand::APP_NAME
            )
        );
    }

    #[test]
    fn offers_install_when_herdr_is_missing() {
        let m = card_model(Some(&missing())).unwrap();
        assert_eq!(m.action, action(CardActionKind::Install, "Install herdr"));
        assert_eq!(m.tone, CardTone::Error);
    }

    #[test]
    fn has_no_install_on_an_unsupported_platform() {
        let s = DepsStatus {
            platform: None,
            ..missing()
        };
        assert_eq!(card_model(Some(&s)).unwrap().action, None);
    }

    #[test]
    fn offers_upgrade_when_too_old() {
        let s = DepsStatus {
            floor: FloorState::TooOld {
                found: "0.9.1".into(),
            },
            ..snap()
        };
        let m = card_model(Some(&s)).unwrap();
        assert!(m.text.contains("0.9.1"));
        assert!(m.text.contains("0.9.5+"));
        assert_eq!(m.action.unwrap().kind, CardActionKind::Upgrade);
        assert_eq!(m.tone, CardTone::Warn);
    }

    #[test]
    fn offers_upgrade_on_a_protocol_mismatch() {
        let s = DepsStatus {
            floor: FloorState::ProtocolMismatch {
                found: 21,
                want: 22,
                newer: false,
            },
            ..snap()
        };
        let m = card_model(Some(&s)).unwrap();
        assert!(m.text.contains("21") && m.text.contains("22"));
        assert_eq!(m.action.unwrap().kind, CardActionKind::Upgrade);
        assert_eq!(m.tone, CardTone::Error);
    }

    #[test]
    fn offers_restart_to_finish() {
        let s = DepsStatus {
            floor: FloorState::RestartToFinish {
                binary: "0.9.6".into(),
                server: "0.9.1".into(),
            },
            ..snap()
        };
        assert_eq!(
            card_model(Some(&s)).unwrap().action,
            action(CardActionKind::RestartToFinish, "Restart to finish")
        );
    }

    #[test]
    fn shows_the_stage_while_installing() {
        let s = DepsStatus {
            run: running(DepsStage::Downloading, false),
            ..missing()
        };
        let m = card_model(Some(&s)).unwrap();
        assert!(m.busy);
        assert_eq!(m.action, None);
        assert_eq!(m.text, "Installing herdr: Downloading…");
        let up = DepsStatus {
            run: running(DepsStage::Installing, true),
            ..snap()
        };
        assert_eq!(
            card_model(Some(&up)).unwrap().text,
            "Upgrading herdr: Installing…"
        );
    }

    #[test]
    fn offers_try_direct_after_a_failed_script_run() {
        let s = DepsStatus {
            run: failed(DepsNextStep::TryDirect),
            ..missing()
        };
        let m = card_model(Some(&s)).unwrap();
        assert_eq!(
            m.action,
            action(CardActionKind::TryDirect, "Try direct download")
        );
        assert_eq!(m.text, failure_copy(DepsFailureKind::Network));
    }

    #[test]
    fn offers_retry_after_a_manual_failure_only_while_missing() {
        let s = DepsStatus {
            run: failed(DepsNextStep::Manual),
            ..missing()
        };
        assert_eq!(
            card_model(Some(&s)).unwrap().action.unwrap().kind,
            CardActionKind::Install
        );
        let s = DepsStatus {
            run: failed(DepsNextStep::Manual),
            ..snap()
        };
        assert_eq!(card_model(Some(&s)).unwrap().action, None);
    }

    #[test]
    fn notes_a_pending_restart_after_a_done_run() {
        let done = |restart_pending| DepsStatus {
            run: DepsRunState::Done {
                run_id: 1,
                path: "/x".into(),
                restart_pending,
            },
            ..snap()
        };
        assert!(card_model(Some(&done(true)))
            .unwrap()
            .text
            .contains("recovery"));
        assert_eq!(card_model(Some(&done(false))), None);
    }

    // ── run_label / run_view / floor ─────────────────────────────────────────

    fn progress(run_id: u64, downloaded: u64, total: Option<u64>) -> DepsProgressEvent {
        DepsProgressEvent {
            run_id,
            stage: DepsStage::Downloading,
            downloaded,
            total,
            line: None,
        }
    }

    fn full() -> DepsStatus {
        DepsStatus {
            route: Some(UpgradeRoute::Direct),
            manual: ManualRoute {
                reason: None,
                commands: vec![ManualCommand {
                    shell: "Terminal".into(),
                    command: "curl -fsSL https://example.com/install.sh | sh".into(),
                }],
                link: "https://example.com/docs/install/".into(),
            },
            ..snap()
        }
    }

    fn failed_with(next: DepsNextStep, kind: DepsFailureKind) -> DepsRunState {
        DepsRunState::Failed {
            run_id: 1,
            kind,
            message: "connection reset".into(),
            next,
        }
    }

    #[test]
    fn run_label_shows_a_percentage_while_downloading() {
        let p = progress(1, 25, Some(100));
        assert_eq!(
            run_label(1, DepsStage::Downloading, Some(&p)),
            "Downloading 25%…"
        );
        assert_eq!(run_label(1, DepsStage::Downloading, None), "Downloading…");
        assert_eq!(
            run_label(1, DepsStage::Downloading, Some(&progress(2, 25, Some(100)))),
            "Downloading…"
        );
        assert_eq!(
            run_label(1, DepsStage::Downloading, Some(&progress(1, 0, Some(100)))),
            "Downloading…"
        );
        assert_eq!(run_label(1, DepsStage::Verifying, Some(&p)), "Verifying…");
        let s = DepsStatus {
            run: running(DepsStage::Downloading, false),
            ..full()
        };
        assert_eq!(
            run_view(Some(&s), Some(&p)).running.as_deref(),
            Some("Downloading 25%…")
        );
        assert_eq!(run_view(Some(&full()), Some(&p)), RunView::default());
        assert_eq!(run_view(None, None), RunView::default());
    }

    #[test]
    fn run_view_describes_a_failed_run() {
        let s = DepsStatus {
            run: failed_with(DepsNextStep::Manual, DepsFailureKind::Checksum),
            ..full()
        };
        assert_eq!(
            run_view(Some(&s), None),
            RunView {
                running: None,
                failure: Some(RunFailure {
                    text: failure_copy(DepsFailureKind::Checksum).into(),
                    message: "connection reset".into(),
                    try_direct: false,
                }),
            }
        );
    }

    #[test]
    fn is_below_the_floor_only_when_too_old_or_mismatched() {
        assert!(is_below_floor(&FloorState::TooOld {
            found: "0.9.1".into()
        }));
        assert!(is_below_floor(&FloorState::ProtocolMismatch {
            found: 21,
            want: 22,
            newer: false
        }));
        assert!(!is_below_floor(&FloorState::Ok));
        assert!(!is_below_floor(&FloorState::Unknown));
        assert!(!is_below_floor(&FloorState::RestartToFinish {
            binary: "0.9.6".into(),
            server: "0.9.1".into()
        }));
    }

    // ── dialog_model ─────────────────────────────────────────────────────────

    fn too_old() -> FloorState {
        FloorState::TooOld {
            found: "0.9.1".into(),
        }
    }

    fn soft_prompt() -> Option<UpgradePrompt> {
        Some(UpgradePrompt {
            kind: UpgradePromptKind::TooOld,
            found: "0.9.1".into(),
            hard: false,
        })
    }

    #[test]
    fn dialog_is_closed_without_a_prompt_unless_forced() {
        assert_eq!(dialog_model(None, false, None), None);
        let s = DepsStatus {
            floor: too_old(),
            ..full()
        };
        assert_eq!(dialog_model(Some(&s), false, None), None);
        assert!(!dialog_model(Some(&s), true, None).unwrap().hard);
        assert_eq!(dialog_model(Some(&full()), true, None), None);
    }

    #[test]
    fn dialog_builds_a_soft_prompt_with_later() {
        let s = DepsStatus {
            floor: too_old(),
            prompt: soft_prompt(),
            ..full()
        };
        let m = dialog_model(Some(&s), false, None).unwrap();
        assert!(!m.hard);
        assert_eq!(m.title, "Upgrade herdr?");
        assert_eq!(
            m.body,
            "herdr 0.9.1 is older than Keitora needs (0.9.5+). Upgrade now?"
        );
        assert_eq!(
            m.primary,
            DialogPrimary {
                label: "Upgrade".into(),
                tier: None
            }
        );
        assert_eq!(m.external, None);
    }

    #[test]
    fn dialog_builds_a_hard_prompt_for_a_protocol_mismatch() {
        let floor = FloorState::ProtocolMismatch {
            found: 21,
            want: 22,
            newer: false,
        };
        let s = DepsStatus {
            floor: floor.clone(),
            prompt: Some(UpgradePrompt {
                kind: UpgradePromptKind::ProtocolMismatch,
                found: "21".into(),
                hard: true,
            }),
            ..full()
        };
        let m = dialog_model(Some(&s), false, None).unwrap();
        assert!(m.hard);
        assert_eq!(m.title, "herdr needs an upgrade");
        assert_eq!(
            m.body,
            "herdr speaks protocol 21; Keitora needs 22. Panes can't open until herdr is upgraded."
        );
        let forced = DepsStatus { floor, ..full() };
        assert!(dialog_model(Some(&forced), true, None).unwrap().hard);
    }

    #[test]
    fn dialog_lays_out_an_external_install_with_a_managed_copy_instead() {
        let s = DepsStatus {
            floor: too_old(),
            prompt: soft_prompt(),
            route: Some(UpgradeRoute::External {
                instruction: "brew upgrade herdr".into(),
            }),
            ..full()
        };
        let m = dialog_model(Some(&s), false, None).unwrap();
        assert_eq!(m.external.as_deref(), Some("brew upgrade herdr"));
        assert_eq!(
            m.primary,
            DialogPrimary {
                label: "Install a Keitora-managed copy instead".into(),
                tier: Some(DepsTier::Direct)
            }
        );
    }

    #[test]
    fn dialog_is_hidden_while_the_upgrade_only_needs_a_restart() {
        let s = DepsStatus {
            floor: FloorState::RestartToFinish {
                binary: "0.9.6".into(),
                server: "0.9.1".into(),
            },
            prompt: soft_prompt(),
            ..full()
        };
        assert_eq!(dialog_model(Some(&s), true, None), None);
    }

    #[test]
    fn dialog_carries_live_sessions_progress_and_failure() {
        let busy = DepsStatus {
            floor: too_old(),
            prompt: soft_prompt(),
            live_sessions: 3,
            run: running(DepsStage::Verifying, true),
            ..full()
        };
        let m = dialog_model(Some(&busy), false, None).unwrap();
        assert_eq!(m.live_sessions, 3);
        assert_eq!(m.running.as_deref(), Some("Verifying…"));
        let bad = DepsStatus {
            floor: too_old(),
            prompt: soft_prompt(),
            run: failed_with(DepsNextStep::TryDirect, DepsFailureKind::Timeout),
            ..full()
        };
        assert_eq!(
            dialog_model(Some(&bad), false, None).unwrap().failure,
            Some(RunFailure {
                text: failure_copy(DepsFailureKind::Timeout).into(),
                message: "connection reset".into(),
                try_direct: true,
            })
        );
    }

    #[test]
    fn phrases_the_live_session_confirmation() {
        let one = upgrade_confirm_copy(1);
        assert!(one.description.contains("1 running session "));
        assert_eq!(one.title, "Upgrade herdr?");
        assert_eq!(
            upgrade_confirm_copy(2).description,
            "Upgrading restarts herdr and interrupts 2 running sessions mid-turn. Their agents resume afterwards with their conversation transcript kept."
        );
        assert_eq!(upgrade_confirm_copy(2).confirm_label, "Upgrade");
    }

    // ── a herdr newer than Keitora ───────────────────────────────────────────

    fn newer() -> FloorState {
        FloorState::ProtocolMismatch {
            found: 23,
            want: 22,
            newer: true,
        }
    }

    #[test]
    fn a_newer_protocol_is_told_apart_from_an_old_one() {
        assert!(is_newer_protocol(&newer()));
        assert!(!is_newer_protocol(&FloorState::ProtocolMismatch {
            found: 21,
            want: 22,
            newer: false
        }));
        assert!(!is_newer_protocol(&too_old()));
    }

    #[test]
    fn a_newer_herdr_never_asks_to_upgrade_herdr() {
        let s = DepsStatus {
            floor: newer(),
            route: Some(UpgradeRoute::External {
                instruction: "brew upgrade herdr".into(),
            }),
            prompt: Some(UpgradePrompt {
                kind: UpgradePromptKind::ProtocolMismatch,
                found: "23".into(),
                hard: true,
            }),
            ..full()
        };
        let d = dialog_model(Some(&s), false, None).unwrap();
        assert_eq!(d.title, "herdr is newer than Keitora");
        assert!(d
            .body
            .contains("Update Keitora, or install a Keitora-managed herdr"));
        assert!(!d.body.contains("upgrade"));
        assert_eq!(d.external, None);
        assert_eq!(
            d.primary,
            DialogPrimary {
                label: "Install a compatible herdr".into(),
                tier: Some(DepsTier::Direct)
            }
        );
        assert!(d.hard);

        let herdr = DoctorRow {
            tool: "herdr".into(),
            path: Some("/opt/homebrew/bin/herdr".into()),
            version: Some("0.12.0".into()),
            floor: Some("0.9.5".into()),
            status: DoctorStatus::Ok,
            action: None,
            hint: None,
        };
        let m = settings_model(
            Some(&DepsStatus {
                floor: newer(),
                ..full()
            }),
            &[herdr],
            None,
        );
        assert_eq!(m.rows[0].detail, "protocol 23, newer than Keitora's 22");
        assert_eq!(
            m.rows[0].action,
            Some(RowAction {
                kind: RowActionKind::Upgrade,
                label: "Resolve".into()
            })
        );
    }

    // ── overwrite question ───────────────────────────────────────────────────

    #[test]
    fn overwrite_installs_only_for_replace_or_keep() {
        assert_eq!(
            overwrite_install(OverwriteChoice::Replace, None),
            Some(InstallRequest {
                tier: None,
                confirm_overwrite: true
            })
        );
        assert_eq!(
            overwrite_install(OverwriteChoice::Keep, None),
            Some(InstallRequest {
                tier: Some(DepsTier::Direct),
                confirm_overwrite: false
            })
        );
        assert_eq!(overwrite_install(OverwriteChoice::Cancel, None), None);
        assert_eq!(
            overwrite_install(OverwriteChoice::Cancel, Some(DepsTier::Script)),
            None
        );
    }

    #[test]
    fn asks_before_overwriting_only_a_foreign_herdr_and_never_for_direct() {
        let target = Some("C:/Users/x/.local/bin/herdr.exe");
        assert!(asks_overwrite(target, None));
        assert!(asks_overwrite(target, Some(DepsTier::Script)));
        assert!(!asks_overwrite(target, Some(DepsTier::Direct)));
        assert!(!asks_overwrite(None, None));
    }

    #[test]
    fn words_the_overwrite_question() {
        let q = overwrite_question("C:/Users/x/.local/bin/herdr.exe");
        assert_eq!(q.title, "Replace existing herdr?");
        assert_eq!(
            q.body,
            "Keitora didn't install the herdr at C:/Users/x/.local/bin/herdr.exe. Replace it, or keep it and install a separate copy for Keitora."
        );
        assert_eq!(
            (q.confirm_label, q.alt_label, q.cancel_label),
            ("Replace", "Keep it, install a copy", "Cancel")
        );
    }

    // ── settings_model ───────────────────────────────────────────────────────

    fn doctor_rows() -> Vec<DoctorRow> {
        let row = |tool: &str, path: Option<&str>, version: Option<&str>, status| DoctorRow {
            tool: tool.into(),
            path: path.map(Into::into),
            version: version.map(Into::into),
            floor: None,
            status,
            action: None,
            hint: None,
        };
        vec![
            DoctorRow {
                floor: Some("0.9.5".into()),
                action: Some(DoctorAction::Upgrade),
                ..row(
                    "herdr",
                    Some("/Users/me/.herdr/bin/herdr"),
                    Some("0.9.1"),
                    DoctorStatus::TooOld,
                )
            },
            row("git", None, Some("2.43.0"), DoctorStatus::Ok),
            row("claude", None, None, DoctorStatus::Missing),
            row(
                "codex",
                Some("/Users/me/bin/codex"),
                None,
                DoctorStatus::Unknown,
            ),
        ]
    }

    #[test]
    fn settings_maps_doctor_rows_to_details_and_actions() {
        let s = DepsStatus {
            pinned_bin: Some("/Users/me/.herdr/bin/herdr".into()),
            ..full()
        };
        let m = settings_model(Some(&s), &doctor_rows(), None);
        let details: Vec<&str> = m.rows.iter().map(|r| r.detail.as_str()).collect();
        assert_eq!(
            details,
            [
                "0.9.1, needs 0.9.5+",
                "2.43.0",
                "not found",
                "version unknown"
            ]
        );
        assert_eq!(
            m.rows[0].action,
            Some(RowAction {
                kind: RowActionKind::Upgrade,
                label: "Upgrade".into()
            })
        );
        assert_eq!(m.rows[0].tone, RowTone::Warn);
        assert_eq!(m.rows[2].tone, RowTone::Muted);
        assert_eq!(m.pinned.as_deref(), Some("/Users/me/.herdr/bin/herdr"));
        assert_eq!((m.running, m.failure, m.manual), (None, None, None));
    }

    #[test]
    fn settings_carries_the_install_hint_on_a_missing_antigravity_row() {
        let hint = "curl -fsSL https://example.com/install.sh | bash";
        let mut rows = doctor_rows();
        rows.push(DoctorRow {
            tool: "antigravity".into(),
            path: None,
            version: None,
            floor: None,
            status: DoctorStatus::Missing,
            action: None,
            hint: Some(hint.into()),
        });
        let m = settings_model(Some(&full()), &rows, None);
        assert_eq!(m.rows[4].tool, "antigravity");
        assert_eq!(m.rows[4].detail, "not found");
        assert_eq!(m.rows[4].tone, RowTone::Muted);
        assert_eq!(m.rows[4].hint.as_deref(), Some(hint));
        assert_eq!(m.rows[2].hint, None);
    }

    #[test]
    fn settings_shows_restart_to_finish_and_the_protocol_on_the_herdr_row() {
        let restart = DepsStatus {
            floor: FloorState::RestartToFinish {
                binary: "0.9.6".into(),
                server: "0.9.1".into(),
            },
            ..full()
        };
        let m = settings_model(Some(&restart), &doctor_rows(), None);
        assert_eq!(
            m.rows[0].action.as_ref().unwrap().kind,
            RowActionKind::RestartToFinish
        );
        assert_eq!(m.rows[0].detail, "0.9.6 installed, 0.9.1 running");
        // Only the herdr row follows the floor.
        assert_eq!(m.rows[1].detail, "2.43.0");
        let mismatch = DepsStatus {
            floor: FloorState::ProtocolMismatch {
                found: 21,
                want: 22,
                newer: false,
            },
            ..full()
        };
        let m = settings_model(Some(&mismatch), &doctor_rows(), None);
        assert_eq!(m.rows[0].detail, "protocol 21, needs 22");
        assert_eq!(m.rows[0].tone, RowTone::Error);
    }

    #[test]
    fn settings_swaps_install_for_browse_on_an_unsupported_platform() {
        let missing = DoctorRow {
            status: DoctorStatus::Missing,
            action: Some(DoctorAction::Install),
            version: None,
            ..doctor_rows()[0].clone()
        };
        let unsupported = DepsStatus {
            platform: None,
            herdr_installed: false,
            ..full()
        };
        let m = settings_model(Some(&unsupported), std::slice::from_ref(&missing), None);
        assert_eq!(
            m.rows[0].action,
            Some(RowAction {
                kind: RowActionKind::Browse,
                label: "Browse…".into()
            })
        );
        assert_eq!(m.rows[0].tone, RowTone::Error);
        assert_eq!(m.manual, Some(full().manual));
        let ok = DepsStatus {
            herdr_installed: false,
            ..full()
        };
        let m = settings_model(Some(&ok), &[missing], None);
        assert_eq!(
            m.rows[0].action.as_ref().unwrap().kind,
            RowActionKind::Install
        );
        assert_eq!(m.manual, None);
    }

    #[test]
    fn settings_shows_manual_commands_after_a_fallback() {
        let s = DepsStatus {
            manual: ManualRoute {
                reason: Some(ManualReason::Offline),
                ..full().manual
            },
            ..full()
        };
        assert_eq!(
            settings_model(Some(&s), &[], None).manual.unwrap().reason,
            Some(ManualReason::Offline)
        );
    }

    #[test]
    fn settings_carries_the_running_run_and_a_failure() {
        let busy = DepsStatus {
            run: running(DepsStage::Installing, false),
            ..full()
        };
        assert_eq!(
            settings_model(Some(&busy), &doctor_rows(), None)
                .running
                .as_deref(),
            Some("Installing…")
        );
        let bad = DepsStatus {
            run: failed(DepsNextStep::TryDirect),
            ..full()
        };
        assert!(
            settings_model(Some(&bad), &doctor_rows(), None)
                .failure
                .unwrap()
                .try_direct
        );
        let empty = settings_model(None, &[], None);
        assert!(empty.rows.is_empty());
        assert_eq!((empty.pinned, empty.manual), (None, None));
    }
}
