//! The terminal pane's status and how it reacts to daemon connectivity and
//! herdr server recovery, ported from the earlier TypeScript `paneStatus`. Pure, so the
//! reaction is unit-testable. Panes never restart themselves: recovery is
//! owned elsewhere.

/// The per-pane status. No other values are valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    /// Streaming live output; input enabled.
    Running,
    /// The attach is in flight; input gated.
    Attaching,
    /// The daemon holds a live session; the pane is not streaming yet.
    DetachedAlive,
    /// The daemon is unreachable; the pane is frozen (not ended).
    DaemonDown,
    /// herdr is recovering; the session resumes on its own.
    Recovering,
    /// Recovery parked this session; it resumes when the pane is focused.
    Suspended,
    /// Creating the session failed.
    SpawnFailed,
    /// The process exited normally.
    Ended,
    /// The process exited while detached; found on a re-attach attempt.
    EndedWhileAway,
    /// The session was held but the daemon restarted without it.
    Lost,
    /// The user terminated the session; it stays down until launched.
    Terminated,
}

/// Every status, in declaration order.
pub const ALL_STATUSES: [Status; 11] = [
    Status::Running,
    Status::Attaching,
    Status::DetachedAlive,
    Status::DaemonDown,
    Status::Recovering,
    Status::Suspended,
    Status::SpawnFailed,
    Status::Ended,
    Status::EndedWhileAway,
    Status::Lost,
    Status::Terminated,
];

/// The daemon's connection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonState {
    NeverStarted,
    Connected,
    Disconnected,
}

/// The pane's recovery state (`None` in TS: recovery does not hold it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneRecovery {
    Idle,
    Recovering,
    Suspended,
}

/// What the pane does next: its status, and whether to (re)attach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneReaction {
    pub status: Status,
    pub attach: bool,
}

impl PaneReaction {
    const fn stay(status: Status) -> Self {
        Self {
            status,
            attach: false,
        }
    }
}

const LIVE: [Status; 3] = [Status::Running, Status::Attaching, Status::DetachedAlive];

/// Statuses a recovery state may replace: the session is (or was) live.
const RECOVERABLE: [Status; 6] = [
    Status::Running,
    Status::Attaching,
    Status::DetachedAlive,
    Status::DaemonDown,
    Status::Recovering,
    Status::Suspended,
];

/// Statuses that re-attach once recovery lets go of the pane.
const WAITING: [Status; 3] = [Status::DaemonDown, Status::Recovering, Status::Suspended];

/// Statuses whose session can't take input right now: keystrokes and scrolls
/// are dropped.
const INPUT_BLOCKED: [Status; 6] = [
    Status::Attaching,
    Status::DetachedAlive,
    Status::DaemonDown,
    Status::Recovering,
    Status::Suspended,
    Status::Terminated,
];

/// Whether a pane in `status` drops keystrokes and scrolls.
pub fn input_blocked(status: Status) -> bool {
    INPUT_BLOCKED.contains(&status)
}

/// React to the daemon state and the pane's recovery state. A terminated pane
/// stays terminated (only a launch brings it back). A suspended session shows
/// as suspended whatever the pane was doing; while herdr recovers, a live or
/// frozen pane goes quiet; ended and failed panes keep their state. Once
/// recovery lets go and the daemon is connected, a waiting pane re-attaches; a
/// daemon that drops while recovery is idle freezes the pane. Nothing here
/// ever restarts a session.
pub fn next_pane_status(status: Status, daemon: DaemonState, rec: PaneRecovery) -> PaneReaction {
    if status == Status::Terminated {
        return PaneReaction::stay(status);
    }
    match rec {
        PaneRecovery::Suspended => return PaneReaction::stay(Status::Suspended),
        PaneRecovery::Recovering => {
            return if RECOVERABLE.contains(&status) {
                PaneReaction::stay(Status::Recovering)
            } else {
                PaneReaction::stay(status)
            };
        }
        PaneRecovery::Idle => {}
    }
    if daemon == DaemonState::Connected && WAITING.contains(&status) {
        return PaneReaction {
            status,
            attach: true,
        };
    }
    if daemon == DaemonState::Disconnected && LIVE.contains(&status) {
        return PaneReaction::stay(Status::DaemonDown);
    }
    PaneReaction::stay(status)
}

/// What a pane does after it was refused because herdr is recovering: a pane
/// recovery no longer holds tries again at once.
pub fn after_recovering_refusal(daemon: DaemonState, rec: PaneRecovery) -> PaneReaction {
    next_pane_status(Status::Recovering, daemon, rec)
}

/// How a pane takes its byte stream's end: the status it moves to and the
/// line its overlay shows under the status message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamEnd {
    pub status: Status,
    pub text: String,
}

/// The pane's reaction to its stream ending. A takeover, an exit, a pane
/// gone from herdr and a detach end the session ([`Status::Ended`], Kill &
/// Restart); a server that cannot stream the pane, or cannot be reached, is a
/// failed start ([`Status::SpawnFailed`]) whose buttons retry.
pub fn stream_end(reason: &keitora_term::stream::EndReason) -> StreamEnd {
    use keitora_term::stream::EndReason as R;
    let (status, text) = match reason {
        R::TakenOver => (
            Status::Ended,
            "another client took control of this pane".to_string(),
        ),
        R::PaneExited => (Status::Ended, "the shell exited".to_string()),
        R::PaneGone => (Status::Ended, "herdr no longer has this pane".to_string()),
        R::Detached => (Status::Ended, "herdr closed the pane's stream".to_string()),
        R::Incompatible(msg) => (
            Status::SpawnFailed,
            format!("herdr cannot stream this pane: {msg}"),
        ),
        R::Unreachable => (
            Status::SpawnFailed,
            "herdr's stream could not be reached; restart to reconnect".to_string(),
        ),
    };
    StreamEnd { status, text }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every way a stream ends has its own line; only the two a retry can fix
    // offer it, and a server's refusal text is carried.
    #[test]
    fn each_stream_end_has_its_own_status_and_text() {
        use keitora_term::stream::EndReason as R;
        let ends = [
            R::TakenOver,
            R::PaneExited,
            R::PaneGone,
            R::Detached,
            R::Incompatible("version 9".into()),
            R::Unreachable,
        ];
        let got: Vec<StreamEnd> = ends.iter().map(stream_end).collect();
        let statuses: Vec<Status> = got.iter().map(|e| e.status).collect();
        assert_eq!(
            statuses,
            [
                Status::Ended,
                Status::Ended,
                Status::Ended,
                Status::Ended,
                Status::SpawnFailed,
                Status::SpawnFailed
            ]
        );
        let texts: std::collections::HashSet<&str> = got.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts.len(), ends.len(), "no two share a line");
        assert!(got[4].text.ends_with("version 9"));
    }
    use DaemonState::*;

    const DAEMON_STATES: [DaemonState; 3] = [NeverStarted, Connected, Disconnected];
    const RECS: [PaneRecovery; 3] = [
        PaneRecovery::Idle,
        PaneRecovery::Recovering,
        PaneRecovery::Suspended,
    ];

    fn r(status: Status, attach: bool) -> PaneReaction {
        PaneReaction { status, attach }
    }

    #[test]
    fn parks_a_running_pane_while_herdr_is_recovering() {
        assert_eq!(
            next_pane_status(Status::Running, Connected, PaneRecovery::Recovering),
            r(Status::Recovering, false)
        );
        assert_eq!(
            next_pane_status(Status::DaemonDown, Disconnected, PaneRecovery::Recovering).status,
            Status::Recovering
        );
    }

    #[test]
    fn shows_a_suspended_session_as_suspended_whatever_the_pane_was_doing() {
        for s in ALL_STATUSES.iter().filter(|s| **s != Status::Terminated) {
            assert_eq!(
                next_pane_status(*s, Connected, PaneRecovery::Suspended),
                r(Status::Suspended, false)
            );
        }
    }

    #[test]
    fn a_suspended_pane_goes_back_to_recovering_when_resumed() {
        assert_eq!(
            next_pane_status(Status::Suspended, Connected, PaneRecovery::Recovering).status,
            Status::Recovering
        );
    }

    #[test]
    fn re_attaches_a_waiting_pane_once_recovery_lets_go_and_the_daemon_is_connected() {
        for s in [Status::Recovering, Status::Suspended, Status::DaemonDown] {
            assert_eq!(
                next_pane_status(s, Connected, PaneRecovery::Idle),
                r(s, true)
            );
        }
    }

    #[test]
    fn waits_for_the_connection_before_re_attaching() {
        assert_eq!(
            next_pane_status(Status::Recovering, Disconnected, PaneRecovery::Idle),
            r(Status::Recovering, false)
        );
    }

    #[test]
    fn freezes_a_live_pane_when_the_daemon_drops_while_recovery_is_idle() {
        for s in [Status::Running, Status::Attaching, Status::DetachedAlive] {
            assert_eq!(
                next_pane_status(s, Disconnected, PaneRecovery::Idle),
                r(Status::DaemonDown, false)
            );
        }
    }

    #[test]
    fn leaves_ended_and_failed_panes_alone_unless_suspended() {
        for s in [
            Status::Ended,
            Status::EndedWhileAway,
            Status::Lost,
            Status::SpawnFailed,
        ] {
            for rec in [PaneRecovery::Idle, PaneRecovery::Recovering] {
                assert_eq!(next_pane_status(s, Connected, rec), r(s, false));
            }
        }
    }

    #[test]
    fn keeps_a_terminated_pane_terminated() {
        for d in DAEMON_STATES {
            for rec in RECS {
                assert_eq!(
                    next_pane_status(Status::Terminated, d, rec),
                    r(Status::Terminated, false)
                );
            }
        }
    }

    #[test]
    fn enumerates_the_terminated_status_once_each() {
        assert!(ALL_STATUSES.contains(&Status::Terminated));
        let unique: std::collections::HashSet<_> = ALL_STATUSES.iter().collect();
        assert_eq!(unique.len(), ALL_STATUSES.len());
    }

    #[test]
    fn never_restarts_every_reaction_is_a_status_plus_an_optional_attach() {
        for s in ALL_STATUSES {
            for d in DAEMON_STATES {
                for rec in RECS {
                    let reaction = next_pane_status(s, d, rec);
                    assert!(ALL_STATUSES.contains(&reaction.status));
                    if reaction.attach {
                        assert!(WAITING.contains(&s), "{s:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn after_a_refusal_it_tries_again_when_recovery_let_go() {
        assert_eq!(
            after_recovering_refusal(Connected, PaneRecovery::Idle),
            r(Status::Recovering, true)
        );
    }

    #[test]
    fn after_a_refusal_it_waits_while_recovery_holds_or_the_daemon_is_away() {
        assert_eq!(
            after_recovering_refusal(Connected, PaneRecovery::Recovering),
            r(Status::Recovering, false)
        );
        assert_eq!(
            after_recovering_refusal(Connected, PaneRecovery::Suspended),
            r(Status::Suspended, false)
        );
        for d in DAEMON_STATES.into_iter().filter(|d| *d != Connected) {
            assert!(!after_recovering_refusal(d, PaneRecovery::Idle).attach);
        }
    }

    #[test]
    fn blocks_input_exactly_while_the_session_cannot_take_it() {
        let blocked: Vec<Status> = ALL_STATUSES
            .into_iter()
            .filter(|s| input_blocked(*s))
            .collect();
        assert_eq!(
            blocked,
            vec![
                Status::Attaching,
                Status::DetachedAlive,
                Status::DaemonDown,
                Status::Recovering,
                Status::Suspended,
                Status::Terminated,
            ]
        );
    }
}
