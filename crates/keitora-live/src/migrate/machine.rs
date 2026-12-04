//! The move's steps, as a pure machine: each event (what the last action found) gives the
//! next action. No I/O here; the driver ([`super::Move`]) does what the actions say.
//!
//! The rules it keeps, whatever the order of events:
//! - the old server is stopped only right after the journal was saved as `StopSent`;
//! - the new app's files are written only once the old server is confirmed gone (or there
//!   was none), and the journal says so;
//! - no action names a process: the only stop is the old server's own;
//! - the hold is released exactly once, before the end.

use super::journal::State;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Wait for the old app to be gone.
    CheckOldApp,
    /// Find the old server.
    Identify,
    /// The journal said `StopSent`: what became of that server?
    RecheckStopped,
    /// Save the journal in this state.
    Journal(State),
    /// Back up, and list the sessions.
    Save,
    /// Ask the person, if the list needs it.
    Ask,
    /// Read the panes again after the answer.
    Reread,
    /// Check the new server, the old app and the old server once more, and note the old
    /// server's processes.
    FinalCheck,
    /// Ask the old server to stop.
    Stop,
    /// Wait until the old server and its processes are gone.
    Confirm,
    /// With no server: check that both sockets stay dead.
    ConfirmAbsent,
    /// Write the sessions into the new app's files.
    Write,
    /// End the hold: recovery starts.
    Release,
    /// Wait until each session has a result.
    AwaitResults,
    End(Outcome),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Finished (or there was nothing to do); it never runs again.
    Done,
    /// Nothing was stopped; the next start tries again.
    LeftAlone(String),
    /// The old server was asked to stop, and something isn't as it should be: told, and
    /// tried again next start.
    Stuck(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The journal as it was found: `None` when there was none, `Err` when it can't be read.
    Started(Result<Option<State>, String>),
    OldAppGone,
    OldAppRunning(String),
    Found,
    Absent {
        old_data: bool,
    },
    Doubt(String),
    /// The server the journal stopped still runs.
    SameServer,
    /// Neither it nor any process under it runs.
    StoppedServerGone,
    /// It, a process under it, or another server, is still there.
    StoppedNotGone(String),
    JournalSaved,
    JournalFailed(String),
    Saved {
        ask: bool,
    },
    SaveFailed(String),
    Agreed,
    Declined,
    /// "Don't ask again": the old sessions stay where they are, for good.
    NeverAsk,
    Unchanged,
    Changed,
    Ready,
    StopReturned,
    Gone,
    NotGone(String),
    Written,
    WriteFailed(String),
    Released,
    AllResulted,
}

/// The most times the person is asked again because the panes changed.
const ROUNDS: u8 = 3;

#[derive(Clone, Debug, Default)]
pub struct Machine {
    /// The last action, which the next event answers.
    last: Option<Action>,
    /// No server: nothing is stopped.
    absent: bool,
    rounds: u8,
    released: bool,
    /// After the release: what comes next.
    then: Option<Action>,
    /// Why it is being left alone, while that is saved.
    leaving: Option<String>,
}

impl Machine {
    /// A machine whose first event is [`Event::Started`].
    pub fn new() -> Machine {
        Machine::default()
    }

    /// Why the move is being left alone, while that is saved.
    pub fn leaving(&self) -> Option<&str> {
        self.leaving.as_deref()
    }

    pub fn released(&self) -> bool {
        self.released
    }

    /// The next action after `event`.
    pub fn on(&mut self, event: Event) -> Action {
        let next = self.next(event);
        self.last = Some(next.clone());
        next
    }

    /// Leave the old server alone: say why in the journal, then release.
    fn leave(&mut self, why: String) -> Action {
        self.leaving = Some(why);
        Action::Journal(State::LeftAlone)
    }

    /// Release, then `then`.
    fn release(&mut self, then: Action) -> Action {
        if self.released {
            return then;
        }
        self.then = Some(then);
        Action::Release
    }

    fn stuck(&mut self, why: String) -> Action {
        self.release(Action::End(Outcome::Stuck(why)))
    }

    fn next(&mut self, event: Event) -> Action {
        use Action as A;
        use Event as E;
        let Some(last) = self.last.clone() else {
            // The first event is the journal.
            return match event {
                E::Started(Ok(None)) => A::CheckOldApp,
                E::Started(Ok(Some(state))) => match state {
                    State::Waiting
                    | State::Found
                    | State::Saved
                    | State::Approved
                    | State::LeftAlone => A::CheckOldApp,
                    State::StopSent => A::RecheckStopped,
                    State::Stopped => A::Write,
                    State::Written | State::Resuming => self.release(A::Journal(State::Resuming)),
                    State::Done => self.release(A::End(Outcome::Done)),
                },
                E::Started(Err(why)) => self.stuck(why),
                other => self.stuck(format!("the move began with {other:?}")),
            };
        };
        match (last, event) {
            (A::CheckOldApp, E::OldAppGone) => A::Identify,
            (A::CheckOldApp, E::OldAppRunning(why)) => self.leave(why),
            (A::Identify, E::Found) => A::Journal(State::Found),
            (A::Identify, E::Absent { old_data: true }) => {
                self.absent = true;
                A::Save
            }
            (A::Identify, E::Absent { old_data: false }) => A::Journal(State::Done),
            (A::Identify | A::Reread | A::FinalCheck | A::ConfirmAbsent, E::Doubt(why)) => {
                self.leave(why)
            }
            (A::RecheckStopped, E::SameServer) => A::Save,
            (A::RecheckStopped, E::StoppedServerGone) => A::Journal(State::Stopped),
            (A::RecheckStopped, E::StoppedNotGone(why) | E::Doubt(why)) => self.stuck(why),
            (A::Save, E::Saved { ask }) => {
                self.then = Some(match ask {
                    true => A::Ask,
                    false if self.absent => A::ConfirmAbsent,
                    false => A::Journal(State::Approved),
                });
                A::Journal(State::Saved)
            }
            (A::Save, E::SaveFailed(why)) => self.leave(why),
            (A::Ask, E::Agreed) if self.absent => A::ConfirmAbsent,
            (A::Ask, E::Agreed) => A::Reread,
            (A::Ask, E::Declined) => self.leave("you chose to leave them running".into()),
            (A::Ask, E::NeverAsk) if self.absent => A::Journal(State::Done),
            (A::Reread, E::Unchanged) => A::Journal(State::Approved),
            (A::Reread, E::Changed) => {
                self.rounds += 1;
                match self.rounds >= ROUNDS {
                    true => self.leave("the old terminals kept changing".into()),
                    false => A::Save,
                }
            }
            (A::FinalCheck, E::Ready) => A::Journal(State::StopSent),
            (A::Stop, E::StopReturned) => A::Confirm,
            (A::Confirm | A::ConfirmAbsent, E::Gone) => A::Journal(State::Stopped),
            (A::Confirm, E::NotGone(why)) => self.stuck(why),
            (A::ConfirmAbsent, E::NotGone(why)) => self.leave(why),
            (A::Write, E::Written) => A::Journal(State::Written),
            (A::Write, E::WriteFailed(why)) => self.stuck(why),
            (A::Release, E::Released) => {
                self.released = true;
                self.then.take().unwrap_or(A::End(Outcome::Done))
            }
            (A::AwaitResults, E::AllResulted) => A::Journal(State::Done),
            (A::Journal(state), E::JournalSaved) => self.saved(state),
            (A::Journal(state), E::JournalFailed(why)) => self.not_saved(state, why),
            (A::End(o), _) => A::End(o),
            (last, event) => {
                let why = format!("{event:?} after {last:?}");
                match self.stopped_maybe(&last) {
                    true => self.stuck(why),
                    false => self.leave(why),
                }
            }
        }
    }

    /// Whether the old server may have been asked to stop by now.
    fn stopped_maybe(&self, last: &Action) -> bool {
        matches!(
            last,
            Action::RecheckStopped
                | Action::Stop
                | Action::Confirm
                | Action::Write
                | Action::AwaitResults
                | Action::Release
                | Action::Journal(
                    State::StopSent
                        | State::Stopped
                        | State::Written
                        | State::Resuming
                        | State::Done
                )
        )
    }

    fn saved(&mut self, state: State) -> Action {
        use Action as A;
        match state {
            State::Found => A::Save,
            State::Saved => self.then.take().unwrap_or(A::Journal(State::Approved)),
            State::Approved => A::FinalCheck,
            State::StopSent => A::Stop,
            State::Stopped => A::Write,
            State::Written => self.release(A::Journal(State::Resuming)),
            State::Resuming => A::AwaitResults,
            State::Done => self.release(A::End(Outcome::Done)),
            State::LeftAlone => {
                let why = self.leaving.take().unwrap_or_default();
                self.release(A::End(Outcome::LeftAlone(why)))
            }
            State::Waiting => A::CheckOldApp,
        }
    }

    fn not_saved(&mut self, state: State, why: String) -> Action {
        let why = format!("the move's journal can't be saved: {why}");
        match state {
            // Nothing was stopped.
            State::Waiting | State::Found | State::Saved | State::Approved | State::StopSent => {
                self.leave(why)
            }
            State::LeftAlone => {
                let first = self.leaving.take().unwrap_or(why);
                self.release(Action::End(Outcome::LeftAlone(first)))
            }
            // The sessions are on the new server or written: only the record is behind.
            State::Resuming | State::Done if self.released => Action::End(Outcome::Done),
            _ => self.stuck(why),
        }
    }
}

#[cfg(test)]
#[path = "machine_tests.rs"]
mod tests;
