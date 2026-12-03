//! What the shown terminal pane draws over its terminal (`TerminalPane.tsx`'s drive banner,
//! update hint and transfer overlay), decided apart from the view so every condition is
//! unit-tested. Nothing here runs on the pane's output path: the app composes it only when
//! one of its inputs changes.

use crate::banners::agent_update::{pending_restart_action, PendingRestartAction};
use crate::focus::transfer_phase::TransferEntry;
use crate::rail::drive_badge::{drive_banner_view, DriveBannerView, PaneDrive};
use keitora_surfaces::CliKind;
use keitora_terminal::pane_status::Status;

/// The update hint's two forms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateHint {
    /// The launched CLI sits on its own update screen: `update {cli}` and `×`.
    Prompt(CliKind),
    /// The CLI was updated while the pane was away: `restart` and `×`.
    Restart {
        cli: CliKind,
        version: Option<String>,
    },
}

/// What the pane shows; [`PaneOverlaySpec::is_empty`] means nothing is mounted.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PaneOverlaySpec {
    pub drive: Option<DriveBannerView>,
    pub hint: Option<UpdateHint>,
    pub transfer: Option<TransferEntry>,
    /// The pane isn't running: the transfer overlay's backdrop goes opaque.
    pub pane_down: bool,
}

impl PaneOverlaySpec {
    /// Nothing to draw.
    pub fn is_empty(&self) -> bool {
        self.drive.is_none() && self.hint.is_none() && self.transfer.is_none()
    }
}

/// Everything [`compose`] reads.
#[derive(Clone, Debug)]
pub struct PaneOverlayInputs<'a> {
    pub drive: Option<&'a PaneDrive>,
    pub transfer: Option<&'a TransferEntry>,
    pub prompted: Option<CliKind>,
    /// The restart mark and whether it was set before the pane mounted.
    pub restart_mark: Option<(CliKind, bool)>,
    pub version: Option<&'a str>,
    pub status: Status,
}

/// What the pane shows for `i` (React's render conditions).
pub fn compose(i: &PaneOverlayInputs) -> PaneOverlaySpec {
    let running = i.status == Status::Running;
    // A transfer covers the pane whatever its status, and hides the banner and the hints.
    if let Some(t) = i.transfer {
        return PaneOverlaySpec {
            drive: None,
            hint: None,
            transfer: Some(t.clone()),
            pane_down: !running,
        };
    }
    let drive = i.drive.filter(|_| running).map(drive_banner_view);
    let prompt = i.prompted.filter(|_| running).map(UpdateHint::Prompt);
    let notice = i.restart_mark.and_then(|(cli, before)| {
        (pending_restart_action(true, before, i.status, false) == PendingRestartAction::Notice)
            .then(|| UpdateHint::Restart {
                cli,
                version: i.version.map(str::to_string),
            })
    });
    PaneOverlaySpec {
        drive,
        hint: prompt.or(notice),
        transfer: None,
        pane_down: !running,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::focus::transfer_phase::EntryPhase;
    use keitora_surfaces::transfer::TransferMode;
    use CliKind::{Claude, Codex};

    fn drive() -> PaneDrive {
        PaneDrive {
            driver: "bravo".into(),
            paused: false,
            pending_count: 0,
            first_pending: None,
            escalated_reason: None,
            forced_from: None,
        }
    }

    fn transfer() -> TransferEntry {
        TransferEntry {
            project: "proj".into(),
            worktree: "alpha".into(),
            to: Codex,
            mode: TransferMode::Transfer,
            phase: EntryPhase::Importing,
            started_at_ms: 0,
            progress: None,
            cancelling: false,
            result: None,
        }
    }

    fn inputs(status: Status) -> PaneOverlayInputs<'static> {
        PaneOverlayInputs {
            drive: None,
            transfer: None,
            prompted: None,
            restart_mark: None,
            version: None,
            status,
        }
    }

    // No input: nothing is mounted.
    #[test]
    fn nothing_to_show_is_empty() {
        let spec = compose(&inputs(Status::Running));
        assert!(spec.is_empty());
        assert_eq!(spec, PaneOverlaySpec::default());
        // Not running alone shows nothing here: that is the pane's own status overlay.
        assert!(compose(&inputs(Status::Ended)).is_empty());
    }

    // A driven, running pane shows its banner.
    #[test]
    fn a_driven_running_pane_shows_the_banner() {
        let d = drive();
        let spec = compose(&PaneOverlayInputs {
            drive: Some(&d),
            ..inputs(Status::Running)
        });
        assert_eq!(spec.drive, Some(drive_banner_view(&d)));
        assert!(!spec.is_empty());
    }

    // The banner hides while the pane isn't running (a recorded departure).
    #[test]
    fn the_banner_hides_while_the_pane_is_not_running() {
        let d = drive();
        for status in [Status::Attaching, Status::Ended, Status::Terminated] {
            let spec = compose(&PaneOverlayInputs {
                drive: Some(&d),
                ..inputs(status)
            });
            assert!(spec.is_empty(), "{status:?}");
        }
    }

    // The prompt hint shows only while the pane runs.
    #[test]
    fn the_prompt_hint_shows_only_while_running() {
        let running = compose(&PaneOverlayInputs {
            prompted: Some(Codex),
            ..inputs(Status::Running)
        });
        assert_eq!(running.hint, Some(UpdateHint::Prompt(Codex)));
        let attaching = compose(&PaneOverlayInputs {
            prompted: Some(Codex),
            ..inputs(Status::Attaching)
        });
        assert!(attaching.is_empty());
    }

    // The notice shows for a mark set before mount on a running pane, never with the prompt.
    #[test]
    fn the_restart_notice_shows_only_for_a_notice_and_never_with_the_prompt() {
        let notice = compose(&PaneOverlayInputs {
            restart_mark: Some((Claude, true)),
            version: Some("2.1.0"),
            ..inputs(Status::Running)
        });
        assert_eq!(
            notice.hint,
            Some(UpdateHint::Restart {
                cli: Claude,
                version: Some("2.1.0".into())
            })
        );
        // A mark set while mounted restarts instead: no notice.
        let restarting = compose(&PaneOverlayInputs {
            restart_mark: Some((Claude, false)),
            ..inputs(Status::Running)
        });
        assert!(restarting.is_empty());
        // Not running: no notice yet.
        let ended = compose(&PaneOverlayInputs {
            restart_mark: Some((Claude, true)),
            ..inputs(Status::Ended)
        });
        assert!(ended.is_empty());
        // The prompt wins.
        let both = compose(&PaneOverlayInputs {
            prompted: Some(Codex),
            restart_mark: Some((Claude, true)),
            ..inputs(Status::Running)
        });
        assert_eq!(both.hint, Some(UpdateHint::Prompt(Codex)));
    }

    // A transfer covers the pane: no banner, no hint, whatever the status.
    #[test]
    fn a_transfer_hides_the_banner_and_both_hints() {
        let (d, t) = (drive(), transfer());
        for status in [Status::Running, Status::Ended] {
            let spec = compose(&PaneOverlayInputs {
                drive: Some(&d),
                transfer: Some(&t),
                prompted: Some(Codex),
                restart_mark: Some((Claude, true)),
                version: None,
                status,
            });
            assert_eq!(spec.transfer.as_ref(), Some(&t));
            assert_eq!((spec.drive, spec.hint), (None, None), "{status:?}");
            assert_eq!(spec.pane_down, status != Status::Running);
        }
    }
}
