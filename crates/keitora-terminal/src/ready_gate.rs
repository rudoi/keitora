//! The cmd ready gate a Scratch pane runs on its own model.
//!
//! A new Scratch pane starts in the server's default shell. The pane types
//! [`CMD_SWITCH`] to land in cmd at a bare prompt, then waits for cmd to answer:
//! it types [`gate_cmd`] at [`GateTiming::first`] and again at
//! [`GateTiming::second`] (both counted from the start), and the shell is ready
//! once [`TermModel::find_output_row`] finds [`gate_marker`] at the start of a
//! row; then it types [`CLEAR_AFTER_GATE`]. No marker by
//! [`GateTiming::deadline`] fails the pane.
//!
//! The gate keeps no timers and no model of its own: the pane passes its own
//! model and its clock's `now`, after every pump that changed the model and
//! when the wake the gate asked for comes ([`GateStep::Wait`]).

use std::time::{Duration, Instant};

use crate::source::{gate_cmd, gate_marker, CLEAR_AFTER_GATE, CMD_SWITCH};
use keitora_term::model::TermModel;

/// When the ready gate types its marker command, and when it gives up, all
/// counted from the moment the pane's stream was connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateTiming {
    pub first: Duration,
    pub second: Duration,
    pub deadline: Duration,
}

impl Default for GateTiming {
    fn default() -> Self {
        Self {
            first: Duration::from_millis(1000),
            second: Duration::from_millis(4000),
            deadline: Duration::from_secs(15),
        }
    }
}

/// Why a gate that never saw its marker failed the pane.
pub const NOT_READY: &str = "the shell did not reach its prompt";

/// What the pane does after a check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateStep {
    /// Not ready: type `send` now (it may be empty), then check again by
    /// `next`, or sooner when output arrives.
    Wait { send: Vec<String>, next: Instant },
    /// The marker is on screen: type `send` (the clear) and run.
    Ready { send: &'static str },
    /// No marker by the deadline.
    Failed { reason: String },
}

/// One pane's gate (see the module docs).
#[derive(Debug, Clone)]
pub struct ReadyGate {
    n: u32,
    timing: GateTiming,
    start: Instant,
    /// Marker commands typed so far (at most two).
    typed: usize,
}

impl ReadyGate {
    /// The gate for pane `n`, started at `now`. The pane types
    /// [`ReadyGate::first_input`] right away.
    pub fn new(n: u32, timing: GateTiming, now: Instant) -> Self {
        Self {
            n,
            timing,
            start: now,
            typed: 0,
        }
    }

    /// What the pane types first: the switch to cmd.
    pub fn first_input(&self) -> &'static str {
        CMD_SWITCH
    }

    /// Check `model` at `now`. The marker wins even right at the deadline;
    /// past it without one, the gate fails. A marker command whose time has
    /// come is handed back to type (both, if the check came late).
    pub fn check(&mut self, model: &TermModel, now: Instant) -> GateStep {
        if model.find_output_row(&gate_marker(self.n)).is_some() {
            return GateStep::Ready {
                send: CLEAR_AFTER_GATE,
            };
        }
        let elapsed = now.saturating_duration_since(self.start);
        let deadline = self.timing.deadline;
        if elapsed >= deadline {
            return GateStep::Failed {
                reason: NOT_READY.into(),
            };
        }
        let marks = [self.timing.first, self.timing.second];
        let mut send = Vec::new();
        while self.typed < marks.len() && elapsed >= marks[self.typed].min(deadline) {
            send.push(gate_cmd(self.n));
            self.typed += 1;
        }
        let next = marks
            .get(self.typed)
            .copied()
            .unwrap_or(deadline)
            .min(deadline);
        GateStep::Wait {
            send,
            next: self.start + next,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_term::stream::Screen;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn timing() -> GateTiming {
        GateTiming {
            first: ms(20),
            second: ms(60),
            deadline: ms(10_000),
        }
    }

    fn wait(send: &[String], next: Instant) -> GateStep {
        GateStep::Wait {
            send: send.to_vec(),
            next,
        }
    }

    // The gate types cmd's marker command once at the first mark and again at
    // the second, waits for the marker at the start of a row (the echoed
    // command line never is one), and then clears.
    #[test]
    fn the_gate_types_at_both_marks_and_passes_on_the_marker_then_clears() {
        let t0 = Instant::now();
        let mut gate = ReadyGate::new(1, timing(), t0);
        assert_eq!(gate.first_input(), CMD_SWITCH);
        let mut model = TermModel::new(40, 6);
        assert_eq!(gate.check(&model, t0), wait(&[], t0 + ms(20)));
        assert_eq!(gate.check(&model, t0 + ms(19)), wait(&[], t0 + ms(20)));
        let cmd = gate_cmd(1);
        assert_eq!(
            gate.check(&model, t0 + ms(20)),
            wait(std::slice::from_ref(&cmd), t0 + ms(60))
        );
        assert_eq!(gate.check(&model, t0 + ms(30)), wait(&[], t0 + ms(60)));
        assert_eq!(
            gate.check(&model, t0 + ms(61)),
            wait(std::slice::from_ref(&cmd), t0 + ms(10_000)),
            "the second mark types once more; then only the deadline is left"
        );
        // The echoed command line, and a pwsh-style echo of it, are not the marker.
        model.feed(b"echo RDY_^1\r\nRDY_^1\r\n");
        assert_eq!(gate.check(&model, t0 + ms(70)), wait(&[], t0 + ms(10_000)));
        model.feed(b"RDY_1\r\n");
        assert_eq!(
            gate.check(&model, t0 + ms(80)),
            GateStep::Ready {
                send: CLEAR_AFTER_GATE
            }
        );
    }

    // A check that comes late types every marker command whose time has come.
    #[test]
    fn a_late_check_types_both_marker_commands_at_once() {
        let t0 = Instant::now();
        let mut gate = ReadyGate::new(4, timing(), t0);
        let model = TermModel::new(40, 6);
        let cmd = gate_cmd(4);
        assert_eq!(
            gate.check(&model, t0 + ms(100)),
            wait(&[cmd.clone(), cmd], t0 + ms(10_000))
        );
    }

    // No marker by the deadline fails the pane with the reason the overlay shows.
    #[test]
    fn a_gate_that_never_sees_its_marker_fails_at_the_deadline() {
        let t0 = Instant::now();
        let timing = GateTiming {
            first: ms(10),
            second: ms(20),
            deadline: ms(80),
        };
        let mut gate = ReadyGate::new(2, timing, t0);
        let mut model = TermModel::new(40, 6);
        model.feed(b"RDY_1\r\n");
        assert!(matches!(
            gate.check(&model, t0 + ms(79)),
            GateStep::Wait { .. }
        ));
        assert_eq!(
            gate.check(&model, t0 + ms(80)),
            GateStep::Failed {
                reason: NOT_READY.into()
            },
            "another pane's marker is not this one's"
        );
    }

    // The marker wins over the deadline when both are due at one check.
    #[test]
    fn the_marker_wins_at_the_deadline() {
        let t0 = Instant::now();
        let mut gate = ReadyGate::new(3, timing(), t0);
        let mut model = TermModel::new(40, 6);
        model.feed(b"RDY_3\r\n");
        assert_eq!(
            gate.check(&model, t0 + ms(10_000)),
            GateStep::Ready {
                send: CLEAR_AFTER_GATE
            }
        );
    }

    // A deadline shorter than the marks caps them: nothing is typed after it.
    #[test]
    fn marks_after_the_deadline_never_type() {
        let t0 = Instant::now();
        let timing = GateTiming {
            first: ms(50),
            second: ms(90),
            deadline: ms(40),
        };
        let mut gate = ReadyGate::new(1, timing, t0);
        let model = TermModel::new(40, 6);
        assert_eq!(gate.check(&model, t0), wait(&[], t0 + ms(40)));
        assert!(matches!(
            gate.check(&model, t0 + ms(40)),
            GateStep::Failed { .. }
        ));
    }
}
