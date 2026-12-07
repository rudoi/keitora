//! What dropping or dispatching a card does: `classifyDispatch`
//! (`src/lib/useDispatchActions.ts`), `decideLane` (`src/lib/useDispatchTargets.ts`), the
//! lane styling for a decision (`decisionClasses` in `board/cardHelpers.ts`), and the
//! "Dispatch to…" menu's targets (`src/components/DispatchMenu.tsx`).
//!
//! `decide_lane` asks the task store's own rules (`TaskWithDeps::reserve_refusal` and
//! `release_refusal`), so the board refuses exactly what the backend would: a card that
//! is not `open`, is blocked, or is reserved to another worktree. A card reserved to the
//! lane's own worktree is allowed there (the backend answers an idempotent no-op).

use std::collections::HashMap;

use crate::board::lanes::{session_state, OPEN_LANE};
use keitora_surfaces::tasks::{DispatchOutcome, TaskWithDeps, ALREADY_DISPATCHED};
use keitora_surfaces::{SessionState, WorktreeSession};

// ── classifyDispatch ─────────────────────────────────────────────────────────

/// What a `dispatch_apply` outcome means for the board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DispatchEffect {
    /// A fresh inject: the board may fly the card in.
    Injected,
    /// The target was busy: queued, and the user is told so.
    Queued { toast: String },
    /// An idempotent re-apply: nothing was injected.
    Noop,
}

pub fn classify_dispatch(
    outcome: &DispatchOutcome,
    task_id: i64,
    worktree: &str,
) -> DispatchEffect {
    if outcome.dispatched && outcome.reason.as_deref() != Some(ALREADY_DISPATCHED) {
        return DispatchEffect::Injected;
    }
    if !outcome.dispatched {
        return DispatchEffect::Queued {
            toast: format!("Queued #{task_id} — @{worktree} busy"),
        };
    }
    DispatchEffect::Noop
}

// ── decideLane ───────────────────────────────────────────────────────────────

/// What landing a card on a lane does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Decision {
    /// An idle worktree: inject now.
    Dispatch,
    /// A busy or waiting worktree: reserve it there.
    Queue,
    /// The Open lane, for an assigned card.
    Release,
    /// Nothing happens; the card snaps back.
    Invalid,
}

impl Decision {
    /// The lane header's chip while a card is dragged.
    pub fn chip_label(self) -> &'static str {
        match self {
            Decision::Dispatch => "Dispatch ↵",
            Decision::Queue => "Queue",
            Decision::Release => "Release",
            Decision::Invalid => "—",
        }
    }

    /// Dispatch or queue: the drop calls `dispatch_apply`.
    pub fn applies_dispatch(self) -> bool {
        matches!(self, Decision::Dispatch | Decision::Queue)
    }
}

/// The decision for dropping `card` on the lane `lane_key` (`is_worktree` for a
/// worktree row; otherwise only the Open lane is a target). The task store's rules decide
/// whether the move is allowed at all; the lane's session decides how it lands.
pub fn decide_lane(
    card: &TaskWithDeps,
    lane_key: &str,
    is_worktree: bool,
    sessions: &HashMap<String, WorktreeSession>,
) -> Decision {
    if !is_worktree {
        // Done is never a target; Open releases an assigned card the store would release.
        return if lane_key == OPEN_LANE
            && card.assigned_to.is_some()
            && card.release_refusal().is_none()
        {
            Decision::Release
        } else {
            Decision::Invalid
        };
    }
    if card.reserve_refusal(lane_key).is_some() {
        return Decision::Invalid;
    }
    match session_state(sessions, lane_key) {
        SessionState::Idle => Decision::Dispatch,
        SessionState::Busy | SessionState::Waiting => Decision::Queue,
        SessionState::Offline => Decision::Invalid,
    }
}

// ── decisionClasses ──────────────────────────────────────────────────────────

/// A lane body's border while a card is dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DecisionBorder {
    /// No visible border.
    None,
    /// The accent, at this alpha.
    Accent(f32),
    /// The neutral line colour.
    Line,
}

/// A lane body's fill while a card is dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionFill {
    None,
    /// The accent at 18% (a dispatch target under the pointer).
    AccentStrong,
    /// The accent's dim tint (`bg-accent-dim`).
    AccentDim,
    /// The raised background (`bg-bg-2`).
    Raised,
}

/// How a lane body looks for its live drop decision: solid accent means act now,
/// dashed means defer; release is neutral and invalid fades a little.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecisionStyle {
    pub border: DecisionBorder,
    pub dashed: bool,
    pub fill: DecisionFill,
    pub opacity: f32,
}

impl DecisionStyle {
    const PLAIN: DecisionStyle = DecisionStyle {
        border: DecisionBorder::None,
        dashed: false,
        fill: DecisionFill::None,
        opacity: 1.0,
    };
}

/// The style for `decision` (`None`: no drag in flight), with `is_over` when the pointer
/// is on this lane.
pub fn decision_style(decision: Option<Decision>, is_over: bool) -> DecisionStyle {
    let plain = DecisionStyle::PLAIN;
    match (decision, is_over) {
        (Some(Decision::Dispatch), true) => DecisionStyle {
            border: DecisionBorder::Accent(1.0),
            fill: DecisionFill::AccentStrong,
            ..plain
        },
        (Some(Decision::Dispatch), false) => DecisionStyle {
            border: DecisionBorder::Accent(0.6),
            fill: DecisionFill::AccentDim,
            ..plain
        },
        (Some(Decision::Queue), over) => DecisionStyle {
            border: DecisionBorder::Accent(if over { 0.6 } else { 0.35 }),
            dashed: true,
            fill: DecisionFill::Raised,
            ..plain
        },
        (Some(Decision::Release), over) => DecisionStyle {
            border: DecisionBorder::Line,
            dashed: true,
            fill: if over {
                DecisionFill::Raised
            } else {
                DecisionFill::None
            },
            ..plain
        },
        (Some(Decision::Invalid), _) => DecisionStyle {
            opacity: 0.9,
            ..plain
        },
        (None, _) => plain,
    }
}

// ── DispatchMenu ─────────────────────────────────────────────────────────────

/// A target's group in the menu: separators fall between groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MenuTier {
    Idle,
    /// Busy or waiting.
    Engaged,
    Offline,
}

impl MenuTier {
    pub fn of(state: SessionState) -> MenuTier {
        match state {
            SessionState::Idle => MenuTier::Idle,
            SessionState::Busy | SessionState::Waiting => MenuTier::Engaged,
            SessionState::Offline => MenuTier::Offline,
        }
    }
}

/// The menu's `STATE_ORDER`: idle, busy, waiting, offline.
fn state_order(state: SessionState) -> u8 {
    match state {
        SessionState::Idle => 0,
        SessionState::Busy => 1,
        SessionState::Waiting => 2,
        SessionState::Offline => 3,
    }
}

/// One worktree in the "Dispatch to…" menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuTarget {
    pub worktree: String,
    pub state: SessionState,
    pub tier: MenuTier,
    /// `→ dispatch`, `→ queue` or `offline`.
    pub verb: &'static str,
    /// Idle targets are drawn in the accent.
    pub accent: bool,
    /// Whether choosing it does anything: offline targets never do, and none do for a
    /// card the task store's rules refuse to reserve there (`decide_lane`).
    pub enabled: bool,
    /// A separator goes above this target (it starts a new tier).
    pub separator_before: bool,
}

/// The "Dispatch to…" menu for one card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchMenuModel {
    /// The card is blocked: the menu says "Blocked — resolve deps first" and lists no
    /// targets.
    pub blocked: bool,
    /// Every worktree but the card's own, idle first, then busy, waiting and offline;
    /// the sort is stable, so ties keep the worktree order.
    pub targets: Vec<MenuTarget>,
    /// "Release to Open" is offered (after a separator).
    pub release: bool,
}

/// The menu's label line.
pub const DISPATCH_MENU_LABEL: &str = "Dispatch to…";
/// What a blocked card's menu says instead of targets.
pub const BLOCKED_NOTE: &str = "Blocked — resolve deps first";
/// The release item.
pub const RELEASE_ITEM: &str = "Release to Open";

pub fn dispatch_menu_targets(
    card: &TaskWithDeps,
    worktree_names: &[String],
    sessions: &HashMap<String, WorktreeSession>,
) -> DispatchMenuModel {
    let blocked = card.is_blocked();
    let mut targets = Vec::new();
    if !blocked {
        let mut wts: Vec<(&String, SessionState)> = worktree_names
            .iter()
            .filter(|w| card.assigned_to.as_deref() != Some(w.as_str()))
            .map(|w| (w, session_state(sessions, w)))
            .collect();
        wts.sort_by_key(|(_, st)| state_order(*st));
        let mut prev: Option<MenuTier> = None;
        for (w, state) in wts {
            let tier = MenuTier::of(state);
            targets.push(MenuTarget {
                worktree: w.clone(),
                state,
                tier,
                verb: match tier {
                    MenuTier::Idle => "→ dispatch",
                    MenuTier::Engaged => "→ queue",
                    MenuTier::Offline => "offline",
                },
                accent: tier == MenuTier::Idle,
                enabled: decide_lane(card, w, true, sessions).applies_dispatch(),
                separator_before: prev.is_some_and(|p| p != tier),
            });
            prev = Some(tier);
        }
    }
    DispatchMenuModel {
        blocked,
        targets,
        release: decide_lane(card, OPEN_LANE, false, sessions) == Decision::Release,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::lanes::DONE_LANE;
    use keitora_surfaces::tasks::{Task, TaskStatus};
    use SessionState::{Busy, Idle, Offline, Waiting};

    fn card(id: i64, status: TaskStatus, assigned_to: Option<&str>) -> TaskWithDeps {
        let mut t = Task::new(id, "t", status);
        t.assigned_to = assigned_to.map(String::from);
        TaskWithDeps::new(t)
    }

    fn blocked(mut t: TaskWithDeps) -> TaskWithDeps {
        t.blocked_by = vec![1, 2];
        t
    }

    fn sessions(rows: &[(&str, SessionState)]) -> HashMap<String, WorktreeSession> {
        rows.iter()
            .map(|(w, st)| (w.to_string(), WorktreeSession::new("p", w, *st)))
            .collect()
    }

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    // ── classifyDispatch ─────────────────────────────────────────────────────

    fn outcome(dispatched: bool, reason: Option<&str>) -> DispatchOutcome {
        DispatchOutcome {
            dispatched,
            reason: reason.map(String::from),
        }
    }

    #[test]
    fn a_fresh_inject_is_injected() {
        assert_eq!(
            classify_dispatch(&outcome(true, None), 5, "wt-a"),
            DispatchEffect::Injected
        );
    }

    #[test]
    fn an_inject_with_another_reason_is_injected() {
        assert_eq!(
            classify_dispatch(&outcome(true, Some("claimed+injected")), 5, "wt-a"),
            DispatchEffect::Injected
        );
    }

    #[test]
    fn an_idempotent_re_apply_is_a_noop() {
        assert_eq!(
            classify_dispatch(&outcome(true, Some("already dispatched")), 5, "wt-a"),
            DispatchEffect::Noop
        );
    }

    #[test]
    fn a_non_dispatched_outcome_is_queued_with_a_toast() {
        assert_eq!(
            classify_dispatch(&outcome(false, Some("busy")), 42, "wt-b"),
            DispatchEffect::Queued {
                toast: "Queued #42 — @wt-b busy".into()
            }
        );
    }

    #[test]
    fn a_non_dispatched_outcome_without_a_reason_still_queues() {
        assert_eq!(
            classify_dispatch(&outcome(false, None), 7, "wt-c"),
            DispatchEffect::Queued {
                toast: "Queued #7 — @wt-c busy".into()
            }
        );
    }

    // ── decideLane ───────────────────────────────────────────────────────────

    #[test]
    fn an_open_card_follows_the_worktrees_state() {
        let s = sessions(&[("a", Idle), ("b", Busy), ("c", Waiting), ("d", Offline)]);
        let c = card(1, TaskStatus::Open, None);
        assert_eq!(decide_lane(&c, "a", true, &s), Decision::Dispatch);
        assert_eq!(decide_lane(&c, "b", true, &s), Decision::Queue);
        assert_eq!(decide_lane(&c, "c", true, &s), Decision::Queue);
        assert_eq!(decide_lane(&c, "d", true, &s), Decision::Invalid);
        // No session at all reads as offline.
        assert_eq!(decide_lane(&c, "e", true, &s), Decision::Invalid);
    }

    #[test]
    fn terminal_cards_are_invalid_everywhere() {
        let s = sessions(&[("a", Idle)]);
        for st in [TaskStatus::Done, TaskStatus::Cancelled] {
            let c = card(1, st, Some("a"));
            assert_eq!(decide_lane(&c, "a", true, &s), Decision::Invalid);
            assert_eq!(decide_lane(&c, OPEN_LANE, false, &s), Decision::Invalid);
        }
    }

    #[test]
    fn the_open_lane_releases_only_an_assigned_card() {
        let s = sessions(&[]);
        assert_eq!(
            decide_lane(&card(1, TaskStatus::Open, Some("a")), OPEN_LANE, false, &s),
            Decision::Release
        );
        // An active card can be released too.
        assert_eq!(
            decide_lane(
                &card(1, TaskStatus::Active, Some("a")),
                OPEN_LANE,
                false,
                &s
            ),
            Decision::Release
        );
        assert_eq!(
            decide_lane(&card(1, TaskStatus::Open, None), OPEN_LANE, false, &s),
            Decision::Invalid
        );
    }

    #[test]
    fn done_is_never_a_target() {
        let c = card(1, TaskStatus::Open, Some("a"));
        assert_eq!(
            decide_lane(&c, DONE_LANE, false, &sessions(&[])),
            Decision::Invalid
        );
    }

    #[test]
    fn a_blocked_card_is_invalid_on_every_worktree() {
        let s = sessions(&[("a", Idle), ("b", Busy)]);
        let c = blocked(card(1, TaskStatus::Open, None));
        assert_eq!(decide_lane(&c, "a", true, &s), Decision::Invalid);
        assert_eq!(decide_lane(&c, "b", true, &s), Decision::Invalid);
    }

    /// The backend reserves an open card to the worktree that already holds it (an
    /// idempotent no-op), so its own lane takes it as any other lane would; another lane
    /// is refused.
    #[test]
    fn an_open_card_reserved_to_this_worktree_is_allowed_there() {
        let c = card(1, TaskStatus::Open, Some("a"));
        let idle = sessions(&[("a", Idle), ("b", Idle)]);
        assert_eq!(decide_lane(&c, "a", true, &idle), Decision::Dispatch);
        let busy = sessions(&[("a", Busy), ("b", Idle)]);
        assert_eq!(decide_lane(&c, "a", true, &busy), Decision::Queue);
        assert_eq!(decide_lane(&c, "b", true, &idle), Decision::Invalid);
    }

    /// Over every status, holder and blocked state, a worktree lane is invalid exactly
    /// when the task store refuses the reservation or the lane is offline, so the board
    /// can't disagree with the backend.
    #[test]
    fn a_worktree_lane_is_invalid_exactly_when_the_store_refuses_or_it_is_offline() {
        let statuses = [
            TaskStatus::Open,
            TaskStatus::Active,
            TaskStatus::Backlog,
            TaskStatus::Done,
            TaskStatus::Cancelled,
        ];
        let s = sessions(&[("a", Idle), ("b", Busy), ("c", Offline)]);
        for status in statuses {
            for assigned in [None, Some("a"), Some("z")] {
                for is_blocked in [false, true] {
                    let mut c = card(1, status, assigned);
                    if is_blocked {
                        c = blocked(c);
                    }
                    for lane in ["a", "b", "c"] {
                        let refused = c.reserve_refusal(lane).is_some() || lane == "c";
                        let d = decide_lane(&c, lane, true, &s);
                        assert_eq!(
                            d == Decision::Invalid,
                            refused,
                            "{status:?} {assigned:?} blocked={is_blocked} on {lane}: {d:?}"
                        );
                    }
                }
            }
        }
    }

    /// The Open lane releases exactly what the store releases: an assigned open or
    /// active card, never a backlog one.
    #[test]
    fn a_backlog_card_is_not_released_and_an_open_one_is() {
        let s = sessions(&[]);
        assert_eq!(
            decide_lane(
                &card(1, TaskStatus::Backlog, Some("a")),
                OPEN_LANE,
                false,
                &s
            ),
            Decision::Invalid
        );
        assert_eq!(
            decide_lane(&card(1, TaskStatus::Open, Some("a")), OPEN_LANE, false, &s),
            Decision::Release
        );
    }

    #[test]
    fn a_card_reserved_on_one_worktree_is_refused_on_another() {
        let s = sessions(&[("a", Busy), ("b", Idle), ("c", Waiting)]);
        let c = card(1, TaskStatus::Open, Some("a"));
        assert_eq!(decide_lane(&c, "b", true, &s), Decision::Invalid);
        assert_eq!(decide_lane(&c, "c", true, &s), Decision::Invalid);
    }

    #[test]
    fn an_active_card_is_refused_on_every_worktree() {
        let s = sessions(&[("a", Busy), ("b", Idle)]);
        let mine = card(1, TaskStatus::Active, Some("a"));
        assert_eq!(decide_lane(&mine, "a", true, &s), Decision::Invalid);
        assert_eq!(decide_lane(&mine, "b", true, &s), Decision::Invalid);
        // Even an active card nobody holds.
        let loose = card(2, TaskStatus::Active, None);
        assert_eq!(decide_lane(&loose, "b", true, &s), Decision::Invalid);
    }

    #[test]
    fn chips_and_dispatch_flags() {
        let all = [
            Decision::Dispatch,
            Decision::Queue,
            Decision::Release,
            Decision::Invalid,
        ];
        let labels: Vec<_> = all.iter().map(|d| d.chip_label()).collect();
        assert_eq!(labels, ["Dispatch ↵", "Queue", "Release", "—"]);
        let applies: Vec<_> = all.iter().map(|d| d.applies_dispatch()).collect();
        assert_eq!(applies, [true, true, false, false]);
    }

    // ── decisionClasses ──────────────────────────────────────────────────────

    #[test]
    fn dispatch_is_solid_accent_and_stronger_under_the_pointer() {
        let off = decision_style(Some(Decision::Dispatch), false);
        let on = decision_style(Some(Decision::Dispatch), true);
        assert_eq!(off.border, DecisionBorder::Accent(0.6));
        assert_eq!(off.fill, DecisionFill::AccentDim);
        assert_eq!(on.border, DecisionBorder::Accent(1.0));
        assert_eq!(on.fill, DecisionFill::AccentStrong);
        assert!(!off.dashed && !on.dashed);
    }

    #[test]
    fn queue_is_dashed_accent() {
        let off = decision_style(Some(Decision::Queue), false);
        let on = decision_style(Some(Decision::Queue), true);
        assert!(off.dashed && on.dashed);
        assert_eq!(off.border, DecisionBorder::Accent(0.35));
        assert_eq!(on.border, DecisionBorder::Accent(0.6));
        assert_eq!(off.fill, DecisionFill::Raised);
    }

    #[test]
    fn release_is_dashed_neutral_and_fills_only_under_the_pointer() {
        let off = decision_style(Some(Decision::Release), false);
        let on = decision_style(Some(Decision::Release), true);
        assert_eq!(off.border, DecisionBorder::Line);
        assert!(off.dashed);
        assert_eq!(off.fill, DecisionFill::None);
        assert_eq!(on.fill, DecisionFill::Raised);
    }

    #[test]
    fn invalid_fades_and_no_drag_is_plain() {
        let inv = decision_style(Some(Decision::Invalid), true);
        assert_eq!(inv.border, DecisionBorder::None);
        assert_eq!(inv.opacity, 0.9);
        let none = decision_style(None, true);
        assert_eq!(none, DecisionStyle::PLAIN);
        assert_eq!(none.opacity, 1.0);
    }

    // ── DispatchMenu ─────────────────────────────────────────────────────────

    fn wts(m: &DispatchMenuModel) -> Vec<&str> {
        m.targets.iter().map(|t| t.worktree.as_str()).collect()
    }

    #[test]
    fn targets_sort_idle_then_busy_waiting_then_offline_with_separators() {
        let s = sessions(&[
            ("main", Waiting),
            ("alpha", Offline),
            ("bravo", Idle),
            ("charlie", Busy),
            ("delta", Idle),
        ]);
        let m = dispatch_menu_targets(
            &card(1, TaskStatus::Open, None),
            &names(&["main", "alpha", "bravo", "charlie", "delta", "echo"]),
            &s,
        );
        assert!(!m.blocked && !m.release);
        // Stable within a state: bravo before delta; alpha before echo (no session).
        assert_eq!(
            wts(&m),
            ["bravo", "delta", "charlie", "main", "alpha", "echo"]
        );
        let seps: Vec<bool> = m.targets.iter().map(|t| t.separator_before).collect();
        assert_eq!(seps, [false, false, true, false, true, false]);
        let verbs: Vec<&str> = m.targets.iter().map(|t| t.verb).collect();
        assert_eq!(
            verbs,
            [
                "→ dispatch",
                "→ dispatch",
                "→ queue",
                "→ queue",
                "offline",
                "offline"
            ]
        );
        let enabled: Vec<bool> = m.targets.iter().map(|t| t.enabled).collect();
        assert_eq!(enabled, [true, true, true, true, false, false]);
        let accent: Vec<bool> = m.targets.iter().map(|t| t.accent).collect();
        assert_eq!(accent, [true, true, false, false, false, false]);
    }

    #[test]
    fn busy_and_waiting_share_a_tier() {
        let s = sessions(&[("a", Waiting), ("b", Busy)]);
        let m = dispatch_menu_targets(&card(1, TaskStatus::Open, None), &names(&["a", "b"]), &s);
        assert_eq!(wts(&m), ["b", "a"]);
        assert!(m.targets.iter().all(|t| t.tier == MenuTier::Engaged));
        assert!(!m.targets[1].separator_before);
    }

    #[test]
    fn a_blocked_card_lists_no_targets() {
        let s = sessions(&[("a", Idle)]);
        let m = dispatch_menu_targets(
            &blocked(card(1, TaskStatus::Open, None)),
            &names(&["a"]),
            &s,
        );
        assert!(m.blocked);
        assert!(m.targets.is_empty());
        assert!(!m.release);
    }

    #[test]
    fn an_assigned_card_skips_its_own_worktree_and_offers_release() {
        let s = sessions(&[("a", Busy), ("b", Idle)]);
        let m = dispatch_menu_targets(
            &card(1, TaskStatus::Open, Some("a")),
            &names(&["a", "b"]),
            &s,
        );
        assert_eq!(wts(&m), ["b"]);
        assert!(m.release);
        // Reserved elsewhere: the backend would refuse the move.
        assert!(!m.targets[0].enabled);
    }

    #[test]
    fn a_blocked_assigned_card_still_offers_release() {
        let m = dispatch_menu_targets(
            &blocked(card(1, TaskStatus::Open, Some("a"))),
            &names(&["a"]),
            &sessions(&[]),
        );
        assert!(m.blocked && m.release);
    }

    #[test]
    fn an_active_card_offers_release_but_no_live_target() {
        let s = sessions(&[("a", Busy), ("b", Idle), ("c", Busy)]);
        let m = dispatch_menu_targets(
            &card(1, TaskStatus::Active, Some("a")),
            &names(&["a", "b", "c"]),
            &s,
        );
        assert_eq!(wts(&m), ["b", "c"]);
        assert!(m.targets.iter().all(|t| !t.enabled));
        assert!(m.release);
    }

    #[test]
    fn a_done_card_offers_nothing_live() {
        let s = sessions(&[("a", Idle)]);
        let m = dispatch_menu_targets(&card(1, TaskStatus::Done, Some("b")), &names(&["a"]), &s);
        assert!(!m.release);
        assert!(m.targets.iter().all(|t| !t.enabled));
    }
}
