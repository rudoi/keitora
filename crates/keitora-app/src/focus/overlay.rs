//! The pane's status overlay (`TerminalPane.tsx`, `.pane-overlay`): what covers the
//! terminal in each status, as data, so the copy and the buttons are unit-tested apart
//! from the view.
//!
//! A running pane has none. Every other status dims the pane; attaching shows its
//! spinner only after a delay, so a fast attach never flashes one. A session's failed launch
//! names its CLI and says why (`spawnFailedCopy`), and one stopped by the CLI's update screen
//! offers the update.

use std::time::Duration;

use crate::focus::launch_failure::LaunchFailure;
use keitora_surfaces::launch_error::{spawn_failed_copy, update_prompt_cli_of};
use keitora_surfaces::CliKind;
use keitora_terminal::pane_status::Status;

/// How long an attach runs before its spinner shows.
pub const SPINNER_DELAY: Duration = Duration::from_millis(500);

/// How long the "↩ reattached" pill stays.
pub const REATTACHED_PILL: Duration = Duration::from_millis(2500);

/// How long the pane's resume notice line stays (unless replaced or its session ends).
pub const RESUME_NOTICE_FOR: Duration = Duration::from_secs(10);

/// An overlay button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayButton {
    /// Ended or failed: recreate the Scratch pane.
    KillRestart,
    /// Ended or failed: recreate the Scratch pane (a fresh conversation in React).
    StartFresh,
    /// Terminated: launch it again.
    Launch,
    /// Terminated: launch it fresh.
    LaunchFresh,
    /// Daemon down: ask again.
    Retry,
    /// A launch stopped by the CLI's update screen: open the update for that CLI.
    UpdateAgent(CliKind),
    /// A launch stopped by the CLI's update screen: try it again (a Kill & Restart, or on a
    /// terminated lane a Launch).
    RetryLaunch,
    /// Suspended after a crash: resume its conversation now.
    RecoveryResume,
    /// Recovering or suspended: drop the conversation recovery holds and start fresh.
    RecoveryStartFresh,
}

impl OverlayButton {
    pub fn label(self) -> &'static str {
        match self {
            OverlayButton::KillRestart => "Kill & Restart",
            OverlayButton::StartFresh => "Start fresh conversation",
            OverlayButton::Launch => "Launch",
            OverlayButton::LaunchFresh => "Launch fresh",
            OverlayButton::Retry => "Retry connection",
            OverlayButton::UpdateAgent(CliKind::Claude) => "Update Claude",
            OverlayButton::UpdateAgent(CliKind::Codex) => "Update Codex",
            OverlayButton::UpdateAgent(CliKind::Antigravity) => "Update Antigravity",
            OverlayButton::RetryLaunch => "Retry",
            OverlayButton::RecoveryResume => "Resume",
            OverlayButton::RecoveryStartFresh => "Start fresh conversation",
        }
    }

    /// The accent-filled button of its row (`.pane-btn` without `-secondary`).
    pub fn primary(self) -> bool {
        matches!(
            self,
            OverlayButton::KillRestart
                | OverlayButton::Launch
                | OverlayButton::Retry
                | OverlayButton::UpdateAgent(_)
                | OverlayButton::RecoveryResume
        )
    }

    /// A stable name for element ids.
    pub fn id(self) -> &'static str {
        match self {
            OverlayButton::KillRestart => "kill-restart",
            OverlayButton::StartFresh => "start-fresh",
            OverlayButton::Launch => "launch",
            OverlayButton::LaunchFresh => "launch-fresh",
            OverlayButton::Retry => "retry",
            OverlayButton::UpdateAgent(_) => "update-agent",
            OverlayButton::RetryLaunch => "retry-launch",
            OverlayButton::RecoveryResume => "recovery-resume",
            OverlayButton::RecoveryStartFresh => "recovery-start-fresh",
        }
    }
}

const RESTART: &[OverlayButton] = &[OverlayButton::KillRestart, OverlayButton::StartFresh];
const LAUNCH: &[OverlayButton] = &[OverlayButton::Launch, OverlayButton::LaunchFresh];
const RETRY: &[OverlayButton] = &[OverlayButton::Retry];
const RECOVERING: &[OverlayButton] = &[OverlayButton::RecoveryStartFresh];
const SUSPENDED: &[OverlayButton] = &[
    OverlayButton::RecoveryResume,
    OverlayButton::RecoveryStartFresh,
];

/// The update screen's row: update `cli`, or try again.
fn update_buttons(cli: CliKind) -> &'static [OverlayButton] {
    const CLAUDE: &[OverlayButton] = &[
        OverlayButton::UpdateAgent(CliKind::Claude),
        OverlayButton::RetryLaunch,
    ];
    const CODEX: &[OverlayButton] = &[
        OverlayButton::UpdateAgent(CliKind::Codex),
        OverlayButton::RetryLaunch,
    ];
    const ANTIGRAVITY: &[OverlayButton] = &[
        OverlayButton::UpdateAgent(CliKind::Antigravity),
        OverlayButton::RetryLaunch,
    ];
    match cli {
        CliKind::Claude => CLAUDE,
        CliKind::Codex => CODEX,
        CliKind::Antigravity => ANTIGRAVITY,
    }
}

/// What the overlay shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlaySpec {
    pub spinner: bool,
    pub message: Option<String>,
    /// A secondary line (a failure's error text).
    pub detail: Option<String>,
    pub buttons: &'static [OverlayButton],
}

impl OverlaySpec {
    fn new(message: &str, buttons: &'static [OverlayButton]) -> Self {
        OverlaySpec {
            spinner: false,
            message: Some(message.to_string()),
            detail: None,
            buttons,
        }
    }
}

/// The overlay for `status` with no failed launch; `None` while running. `spinner_due` is
/// whether the attach has run past [`SPINNER_DELAY`]; `failure` is a failed start's error text;
/// `recovery_message` is what a recovering pane says, and `has_item` whether recovery holds
/// a queue entry for its session (only then can it start that session fresh).
#[cfg(test)]
pub fn overlay_spec(
    status: Status,
    spinner_due: bool,
    failure: Option<&str>,
    recovery_message: &str,
    has_item: bool,
) -> Option<OverlaySpec> {
    session_overlay_spec(
        status,
        spinner_due,
        failure,
        None,
        recovery_message,
        has_item,
    )
}

/// [`overlay_spec`] for a session-backed pane whose session's last launch failed with
/// `launch`: a failed start names the CLI and says why, and offers the update when the CLI
/// stopped on its update screen. A terminated lane's failed launch says the same over its
/// Launch buttons (a terminated session is launched, never restarted).
pub fn session_overlay_spec(
    status: Status,
    spinner_due: bool,
    failure: Option<&str>,
    launch: Option<&LaunchFailure>,
    recovery_message: &str,
    has_item: bool,
) -> Option<OverlaySpec> {
    if let (Status::SpawnFailed | Status::Terminated, Some(l)) = (status, launch) {
        let (message, detail) = spawn_failed_copy(l.cli, Some(&l.error));
        let otherwise = if status == Status::Terminated {
            LAUNCH
        } else {
            RESTART
        };
        return Some(OverlaySpec {
            detail,
            buttons: update_prompt_cli_of(&l.error).map_or(otherwise, update_buttons),
            ..OverlaySpec::new(&message, &[])
        });
    }
    let spec = match status {
        Status::Running => return None,
        // The dimmed backdrop shows at once; its spinner and message only once due.
        Status::Attaching => OverlaySpec {
            spinner: spinner_due,
            message: spinner_due.then(|| "Connecting to session…".to_string()),
            detail: None,
            buttons: &[],
        },
        Status::DetachedAlive => OverlaySpec::new("Session active — reattaching…", &[]),
        Status::Recovering => OverlaySpec {
            spinner: true,
            ..OverlaySpec::new(recovery_message, if has_item { RECOVERING } else { &[] })
        },
        Status::Suspended => {
            OverlaySpec::new("Suspended after herdr crash — click to resume", SUSPENDED)
        }
        Status::DaemonDown => OverlaySpec::new("Session paused — daemon unreachable", RETRY),
        Status::Terminated => OverlaySpec::new("Session terminated", LAUNCH),
        Status::SpawnFailed => OverlaySpec {
            detail: failure.filter(|f| !f.is_empty()).map(str::to_string),
            ..OverlaySpec::new("Failed to start the scratch pane", RESTART)
        },
        // The detail says how the pane's stream ended, when it did.
        Status::Ended => OverlaySpec {
            detail: failure.filter(|f| !f.is_empty()).map(str::to_string),
            ..OverlaySpec::new("session ended", RESTART)
        },
        Status::EndedWhileAway => {
            OverlaySpec::new("Session ended while away — restart to continue", RESTART)
        }
        Status::Lost => OverlaySpec::new(
            "Session lost (daemon restarted) — start a new session",
            RESTART,
        ),
    };
    Some(spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_terminal::pane_status::ALL_STATUSES;

    fn labels(s: &OverlaySpec) -> Vec<&'static str> {
        s.buttons.iter().map(|b| b.label()).collect()
    }

    #[test]
    fn only_a_running_pane_has_no_overlay() {
        for s in ALL_STATUSES {
            assert_eq!(
                overlay_spec(s, true, None, "", false).is_none(),
                s == Status::Running,
                "{s:?}"
            );
        }
    }

    #[test]
    fn the_attach_spinner_waits_for_its_delay() {
        let early = overlay_spec(Status::Attaching, false, None, "", false).unwrap();
        assert!(!early.spinner && early.message.is_none() && early.buttons.is_empty());
        let late = overlay_spec(Status::Attaching, true, None, "", false).unwrap();
        assert!(late.spinner);
        assert_eq!(late.message.as_deref(), Some("Connecting to session…"));
        assert_eq!(SPINNER_DELAY, Duration::from_millis(500));
    }

    #[test]
    fn ended_and_failed_offer_a_restart() {
        let ended = overlay_spec(Status::Ended, false, None, "", false).unwrap();
        assert_eq!(ended.message.as_deref(), Some("session ended"));
        assert_eq!(
            labels(&ended),
            ["Kill & Restart", "Start fresh conversation"]
        );
        let why = overlay_spec(Status::Ended, false, Some("the shell exited"), "", false).unwrap();
        assert_eq!(why.detail.as_deref(), Some("the shell exited"));
        assert_eq!(ended.detail, None);
        let failed = overlay_spec(Status::SpawnFailed, false, Some("boom"), "", false).unwrap();
        assert_eq!(failed.detail.as_deref(), Some("boom"));
        assert_eq!(labels(&failed), labels(&ended));
        assert_eq!(
            overlay_spec(Status::SpawnFailed, false, Some(""), "", false)
                .unwrap()
                .detail,
            None
        );
        for s in [Status::EndedWhileAway, Status::Lost] {
            assert_eq!(
                overlay_spec(s, false, None, "", false).unwrap().buttons,
                RESTART,
                "{s:?}"
            );
        }
    }

    #[test]
    fn a_session_s_failed_launch_names_its_cli_and_offers_its_update() {
        let failed = |error: &str| LaunchFailure {
            cli: CliKind::Codex,
            error: error.into(),
            transfer: false,
            fresh: false,
        };
        let f = failed("the server is down");
        let s = session_overlay_spec(Status::SpawnFailed, false, Some("x"), Some(&f), "", false)
            .unwrap();
        assert_eq!(
            s.message.as_deref(),
            Some("Failed to launch codex — is it on PATH?")
        );
        assert_eq!(s.detail.as_deref(), Some("the server is down"));
        assert_eq!(labels(&s), ["Kill & Restart", "Start fresh conversation"]);
        let f = failed("codex did not start: timed out (tried: fresh)");
        let s =
            session_overlay_spec(Status::SpawnFailed, false, None, Some(&f), "", false).unwrap();
        assert_eq!(s.message.as_deref(), Some(f.error.as_str()));
        assert_eq!(s.detail, None);
        let f = failed("AgentUpdatePrompt: codex");
        let s =
            session_overlay_spec(Status::SpawnFailed, false, None, Some(&f), "", false).unwrap();
        assert_eq!(
            s.message.as_deref(),
            Some("Codex wants to update before it starts")
        );
        assert_eq!(labels(&s), ["Update Codex", "Retry"]);
        assert!(s.buttons[0].primary() && !s.buttons[1].primary());
        // No failed launch: the scratch screen, as before. Other statuses ignore it.
        let s = session_overlay_spec(Status::SpawnFailed, false, Some("boom"), None, "", false)
            .unwrap();
        assert_eq!(
            s.message.as_deref(),
            Some("Failed to start the scratch pane")
        );
        let f = failed("x");
        let s = session_overlay_spec(Status::Ended, false, None, Some(&f), "", false).unwrap();
        assert_eq!(s.message.as_deref(), Some("session ended"));
        // A terminated lane's failed launch keeps its Launch buttons.
        let f = failed("the server is down");
        let s = session_overlay_spec(Status::Terminated, false, None, Some(&f), "", false).unwrap();
        assert_eq!(
            s.message.as_deref(),
            Some("Failed to launch codex — is it on PATH?")
        );
        assert_eq!(labels(&s), ["Launch", "Launch fresh"]);
    }

    #[test]
    fn terminated_offers_launch_and_daemon_down_a_retry() {
        let t = overlay_spec(Status::Terminated, false, None, "", false).unwrap();
        assert_eq!(t.message.as_deref(), Some("Session terminated"));
        assert_eq!(labels(&t), ["Launch", "Launch fresh"]);
        let d = overlay_spec(Status::DaemonDown, false, None, "", false).unwrap();
        assert_eq!(
            d.message.as_deref(),
            Some("Session paused — daemon unreachable")
        );
        assert_eq!(labels(&d), ["Retry connection"]);
    }

    #[test]
    fn each_row_leads_with_its_one_primary_button() {
        for s in ALL_STATUSES {
            let Some(spec) = overlay_spec(s, true, None, "", false) else {
                continue;
            };
            if let Some((first, rest)) = spec.buttons.split_first() {
                assert!(first.primary(), "{s:?}");
                assert!(rest.iter().all(|b| !b.primary()), "{s:?}");
            }
        }
        // A recovering pane's lone Start fresh stays secondary, as in React.
        assert!(!OverlayButton::RecoveryStartFresh.primary());
        let ids: std::collections::HashSet<_> = [
            RESTART,
            LAUNCH,
            RETRY,
            SUSPENDED,
            update_buttons(CliKind::Claude),
        ]
        .iter()
        .flat_map(|r| r.iter().map(|b| b.id()))
        .collect();
        assert_eq!(ids.len(), 9);
    }

    const WAITING: &str = "Waiting for its turn to resume\u{2026}";

    #[test]
    fn recovering_shows_its_message_and_start_fresh_only_with_an_item() {
        let bare = overlay_spec(Status::Recovering, false, None, WAITING, false).unwrap();
        assert!(bare.spinner);
        assert_eq!(bare.message.as_deref(), Some(WAITING));
        assert!(bare.buttons.is_empty());
        let queued = overlay_spec(Status::Recovering, false, None, WAITING, true).unwrap();
        assert!(queued.spinner);
        assert_eq!(labels(&queued), ["Start fresh conversation"]);
        assert_eq!(queued.buttons, [OverlayButton::RecoveryStartFresh]);
        assert!(!OverlayButton::RecoveryStartFresh.primary());
        assert_eq!(
            OverlayButton::RecoveryStartFresh.id(),
            "recovery-start-fresh"
        );
    }

    #[test]
    fn suspended_offers_resume_and_start_fresh_without_a_spinner() {
        for has_item in [false, true] {
            let s = overlay_spec(Status::Suspended, true, None, WAITING, has_item).unwrap();
            assert!(!s.spinner);
            assert_eq!(
                s.message.as_deref(),
                Some("Suspended after herdr crash \u{2014} click to resume")
            );
            assert_eq!(labels(&s), ["Resume", "Start fresh conversation"]);
            assert_eq!(
                s.buttons,
                [
                    OverlayButton::RecoveryResume,
                    OverlayButton::RecoveryStartFresh
                ]
            );
        }
        assert!(OverlayButton::RecoveryResume.primary());
        assert_eq!(OverlayButton::RecoveryResume.id(), "recovery-resume");
    }

    #[test]
    fn only_recovering_spins_outside_an_attach() {
        for s in ALL_STATUSES {
            let Some(spec) = overlay_spec(s, false, None, WAITING, true) else {
                continue;
            };
            assert_eq!(spec.spinner, s == Status::Recovering, "{s:?}");
        }
    }
}
