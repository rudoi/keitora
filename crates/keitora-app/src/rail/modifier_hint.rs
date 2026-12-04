//! The hold-modifier hint that reveals the rail's lane numbers (`hintReducer` in
//! `src/lib/useModifierHint.ts`): Ctrl held for 300 ms without another key shows the
//! badges; releasing it hides them.

use std::time::Duration;

/// How long the modifier must be held before the hint shows.
pub const HINT_DELAY: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HintState {
    #[default]
    Idle,
    /// The modifier is down and the delay is running.
    Pending,
    Visible,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HintAction {
    ModifierDown,
    TimerFired,
    /// Any other key while the modifier is held.
    OtherKey,
    /// The modifier went up, or the window lost focus.
    Release,
}

/// The next hint state. A chord key cancels only a *pending* reveal, so a quick Ctrl+1
/// never flashes the badges; once visible they stay until the modifier is released.
pub fn hint_reducer(state: HintState, action: HintAction) -> HintState {
    use HintAction::*;
    use HintState::*;
    match (action, state) {
        (ModifierDown, Idle) => Pending,
        (TimerFired, Pending) => Visible,
        (OtherKey, Pending) => Idle,
        (Release, _) => Idle,
        (_, s) => s,
    }
}

#[cfg(test)]
mod tests {
    use super::HintAction::*;
    use super::HintState::*;
    use super::*;

    fn run(initial: HintState, actions: &[HintAction]) -> HintState {
        actions.iter().fold(initial, |s, a| hint_reducer(s, *a))
    }

    #[test]
    fn idle_to_pending_on_modifier_down() {
        assert_eq!(hint_reducer(Idle, ModifierDown), Pending);
    }

    #[test]
    fn pending_to_visible_on_timer_fired() {
        assert_eq!(hint_reducer(Pending, TimerFired), Visible);
    }

    #[test]
    fn release_from_every_state_is_idle() {
        assert_eq!(hint_reducer(Idle, Release), Idle);
        assert_eq!(hint_reducer(Pending, Release), Idle);
        assert_eq!(hint_reducer(Visible, Release), Idle);
    }

    #[test]
    fn other_key_cancels_a_pending_reveal() {
        assert_eq!(hint_reducer(Pending, OtherKey), Idle);
    }

    #[test]
    fn visible_stays_visible_on_other_key() {
        assert_eq!(hint_reducer(Visible, OtherKey), Visible);
    }

    #[test]
    fn idle_stays_idle_on_other_key() {
        assert_eq!(hint_reducer(Idle, OtherKey), Idle);
    }

    #[test]
    fn visible_survives_repeated_chords_and_hides_only_on_release() {
        assert_eq!(run(Visible, &[OtherKey, OtherKey, OtherKey]), Visible);
        assert_eq!(run(Visible, &[OtherKey, Release]), Idle);
    }

    #[test]
    fn modifier_down_is_ignored_unless_idle() {
        assert_eq!(hint_reducer(Pending, ModifierDown), Pending);
        assert_eq!(hint_reducer(Visible, ModifierDown), Visible);
    }

    #[test]
    fn timer_fired_is_ignored_unless_pending() {
        assert_eq!(hint_reducer(Idle, TimerFired), Idle);
        assert_eq!(hint_reducer(Visible, TimerFired), Visible);
    }

    #[test]
    fn full_cycle_returns_to_idle() {
        assert_eq!(run(Idle, &[ModifierDown, TimerFired, Release]), Idle);
    }

    #[test]
    fn a_quick_chord_never_reaches_visible() {
        assert_eq!(run(Idle, &[ModifierDown, OtherKey]), Idle);
    }

    #[test]
    fn the_delay_is_300ms() {
        assert_eq!(HINT_DELAY, Duration::from_millis(300));
    }
}
