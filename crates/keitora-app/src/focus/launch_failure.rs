//! A session launch that failed, as the pane's spawn-failed screen shows it
//! (`src/lib/transferPhase.ts` `restartAfterFailure`). The backend's error wording it reads is
//! in `keitora_surfaces::launch_error`.

use keitora_surfaces::types::CliKind;

/// A session's last failed launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchFailure {
    /// The CLI it launched: the transfer's target, else the worktree's.
    pub cli: CliKind,
    /// The backend's error, without its kind prefix.
    pub error: String,
    /// A transfer's restart.
    pub transfer: bool,
    /// It started a new conversation.
    pub fresh: bool,
}

impl LaunchFailure {
    pub fn new(cli: CliKind, error: impl Into<String>, transfer: bool, fresh: bool) -> Self {
        LaunchFailure {
            cli,
            error: error.into(),
            transfer,
            fresh,
        }
    }
}

/// What the spawn-failed screen's restart buttons ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestartChoice {
    /// Kill & Restart (and the update screen's Retry).
    KillRestart,
    /// Start fresh conversation.
    StartFresh,
}

/// Whether the restart `choice` starts a new conversation. After a failed transfer launch the
/// buttons repeat its flavour (a worktree that came over fresh is never resumed instead); any
/// other failure restarts as chosen.
pub fn restart_after_failure(failure: Option<&LaunchFailure>, choice: RestartChoice) -> bool {
    match failure {
        Some(f) if f.transfer => choice == RestartChoice::StartFresh || f.fresh,
        _ => choice == RestartChoice::StartFresh,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(transfer: bool, fresh: bool) -> LaunchFailure {
        LaunchFailure {
            cli: CliKind::Codex,
            error: "x".into(),
            transfer,
            fresh,
        }
    }

    #[test]
    fn a_failed_transfer_launch_is_repeated_in_its_flavour() {
        use RestartChoice::{KillRestart, StartFresh};
        assert!(!restart_after_failure(None, KillRestart));
        assert!(restart_after_failure(None, StartFresh));
        let plain = failure(false, true);
        assert!(
            !restart_after_failure(Some(&plain), KillRestart),
            "as chosen"
        );
        let fresh = failure(true, true);
        assert!(
            restart_after_failure(Some(&fresh), KillRestart),
            "came over fresh"
        );
        let resumed = failure(true, false);
        assert!(!restart_after_failure(Some(&resumed), KillRestart));
        assert!(restart_after_failure(Some(&resumed), StartFresh));
    }
}
