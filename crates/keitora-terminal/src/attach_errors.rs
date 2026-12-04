//! What a terminal pane does with a failed attach, ported from the earlier TypeScript
//! `attachErrors`. TS matched tokens in an error string; here the failure is a
//! typed [`AttachError`], read from such a string or from a [`HerdrError`].

use crate::herdr::HerdrError;

/// Why an attach failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachError {
    /// The server could not be reached.
    NotConnected,
    /// There is no live session to attach to.
    NoLiveSession,
    /// The session ended while the pane was detached.
    EndedWhileAway,
    /// The server is being recovered.
    Recovering,
    /// The user terminated the session.
    Terminated,
    /// Anything else.
    Internal(String),
}

impl AttachError {
    /// Read the backend's leading token (`NotConnected`, `NoLiveSession`,
    /// `EndedWhileAway`/`ended-while-away`, `Recovering`, `Terminated`,
    /// `Internal: …`). A message naming several reads as the most specific:
    /// ended-while-away, then recovering, then terminated.
    pub fn parse(msg: &str) -> Self {
        if msg.contains("EndedWhileAway") || msg.contains("ended-while-away") {
            AttachError::EndedWhileAway
        } else if msg.contains("Recovering") {
            AttachError::Recovering
        } else if msg.contains("Terminated") {
            AttachError::Terminated
        } else if msg.contains("NotConnected") {
            AttachError::NotConnected
        } else if msg.contains("NoLiveSession") {
            AttachError::NoLiveSession
        } else {
            AttachError::Internal(msg.to_string())
        }
    }
}

impl From<&HerdrError> for AttachError {
    /// A herdr call's failure: a down server or one that could not be reached
    /// is `NotConnected`, a vanished pane is `NoLiveSession`, the rest internal.
    fn from(e: &HerdrError) -> Self {
        match e {
            HerdrError::Down(_) | HerdrError::Spawn(_) | HerdrError::Timeout { .. } => {
                AttachError::NotConnected
            }
            HerdrError::Api { code, .. } if code == "pane_not_found" => AttachError::NoLiveSession,
            other => AttachError::Internal(other.to_string()),
        }
    }
}

/// What the pane does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachErrorAction {
    EndedWhileAway,
    Recovering,
    Terminated,
    Retry,
    Spawn,
}

/// Classify an attach error. `Recovering` parks the pane quietly and never
/// falls through to a spawn, even after the deadline; `Terminated` leaves it
/// down until launched; `NotConnected` retries until `deadline_ms`, then
/// spawns; everything else spawns.
pub fn classify_attach_error(
    err: &AttachError,
    now_ms: u64,
    deadline_ms: u64,
) -> AttachErrorAction {
    match err {
        AttachError::EndedWhileAway => AttachErrorAction::EndedWhileAway,
        AttachError::Recovering => AttachErrorAction::Recovering,
        AttachError::Terminated => AttachErrorAction::Terminated,
        AttachError::NotConnected if now_ms < deadline_ms => AttachErrorAction::Retry,
        _ => AttachErrorAction::Spawn,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AttachErrorAction as A;

    const NOW: u64 = 1_000;
    const BEFORE: u64 = NOW + 5_000;
    const AFTER: u64 = NOW - 1;

    fn classify(msg: &str, now: u64, deadline: u64) -> AttachErrorAction {
        classify_attach_error(&AttachError::parse(msg), now, deadline)
    }

    #[test]
    fn parks_a_recovering_pane_before_and_after_the_deadline() {
        assert_eq!(classify("Recovering", NOW, BEFORE), A::Recovering);
        assert_eq!(classify("Recovering", NOW, AFTER), A::Recovering);
    }

    #[test]
    fn retries_not_connected_until_the_deadline_then_spawns() {
        assert_eq!(classify("NotConnected", NOW, BEFORE), A::Retry);
        assert_eq!(classify("NotConnected", NOW, AFTER), A::Spawn);
    }

    #[test]
    fn spawns_on_no_live_session_and_other_errors() {
        assert_eq!(classify("NoLiveSession", NOW, BEFORE), A::Spawn);
        assert_eq!(classify("Internal: boom", NOW, BEFORE), A::Spawn);
    }

    #[test]
    fn leaves_a_terminated_session_down() {
        assert_eq!(classify("Terminated", NOW, BEFORE), A::Terminated);
        assert_eq!(classify("Terminated", NOW, AFTER), A::Terminated);
    }

    #[test]
    fn prefers_recovering_over_terminated() {
        assert_eq!(
            classify("Recovering; Terminated", NOW, BEFORE),
            A::Recovering
        );
    }

    #[test]
    fn reports_a_session_that_ended_while_away() {
        assert_eq!(classify("EndedWhileAway", NOW, BEFORE), A::EndedWhileAway);
        assert_eq!(classify("ended-while-away", NOW, AFTER), A::EndedWhileAway);
    }

    #[test]
    fn herdr_failures_map_to_attach_errors() {
        let down = HerdrError::Down("x".into());
        assert_eq!(AttachError::from(&down), AttachError::NotConnected);
        let timeout = HerdrError::Timeout { args: "a".into() };
        assert_eq!(AttachError::from(&timeout), AttachError::NotConnected);
        let gone = HerdrError::Api {
            code: "pane_not_found".into(),
            message: "m".into(),
        };
        assert_eq!(AttachError::from(&gone), AttachError::NoLiveSession);
        let refused = HerdrError::Refused("no".into());
        assert!(matches!(
            AttachError::from(&refused),
            AttachError::Internal(_)
        ));
        assert_eq!(
            classify_attach_error(&AttachError::from(&refused), NOW, BEFORE),
            A::Spawn
        );
    }
}
