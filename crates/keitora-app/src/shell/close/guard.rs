//! The window close guard (`host.rs`'s `should_prevent_close` and `QuitConfirmModal.tsx`):
//! closing the window while the daemon holds live sessions asks first, whether to quit and
//! leave them running, stop them all and quit, or cancel.

/// Hold the close and ask: not already quitting, and the daemon holds live sessions.
pub fn should_prevent_close(quitting: bool, live: u32) -> bool {
    !quitting && live > 0
}

/// What the quit dialog says (`QuitConfirmModal.tsx`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuitPrompt {
    pub title: &'static str,
    pub detail: String,
}

impl QuitPrompt {
    /// The first choice, and its muted note.
    pub const KEEP: &'static str = "Quit anyway";
    pub const KEEP_NOTE: &'static str = "(sessions keep running)";
    pub const STOP: &'static str = "Stop all & quit";
    pub const CANCEL: &'static str = "Cancel";

    pub fn new(live: u32) -> Self {
        let sessions = if live == 1 {
            "1 live session".to_string()
        } else {
            format!("{live} live sessions")
        };
        QuitPrompt {
            title: "Quit Keitora?",
            detail: format!("The daemon is holding {sessions}. Choose what happens when you quit."),
        }
    }
}

/// The user's answer to the quit prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuitChoice {
    /// Quit; the daemon keeps every session running.
    Keep,
    /// Stop every session, then quit.
    Stop,
    /// Stay.
    Cancel,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prevents_close_when_live_sessions_and_not_quitting() {
        assert!(should_prevent_close(false, 2));
    }

    #[test]
    fn allows_close_when_no_live_sessions() {
        assert!(!should_prevent_close(false, 0));
    }

    #[test]
    fn allows_close_when_already_quitting() {
        assert!(!should_prevent_close(true, 3));
    }

    #[test]
    fn the_prompt_counts_one_session_in_the_singular() {
        let p = QuitPrompt::new(1);
        assert_eq!(p.title, "Quit Keitora?");
        assert_eq!(
            p.detail,
            "The daemon is holding 1 live session. Choose what happens when you quit."
        );
    }

    #[test]
    fn the_prompt_counts_several_sessions_in_the_plural() {
        assert_eq!(
            QuitPrompt::new(3).detail,
            "The daemon is holding 3 live sessions. Choose what happens when you quit."
        );
    }

    #[test]
    fn the_choices_read_as_react_s() {
        assert_eq!(QuitPrompt::KEEP, "Quit anyway");
        assert_eq!(QuitPrompt::KEEP_NOTE, "(sessions keep running)");
        assert_eq!(QuitPrompt::STOP, "Stop all & quit");
        assert_eq!(QuitPrompt::CANCEL, "Cancel");
    }
}
