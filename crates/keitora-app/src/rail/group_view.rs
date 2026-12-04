//! View derivations for a rail project group's header (`src/lib/railGroupView.ts`): what
//! the collapsed summary shows, its accessible label, the sticky "stuck" test and the
//! Ctrl+N jump badges of the active group's lanes.

use crate::rail::groups::{LaneModel, SummaryStats};
use keitora_surfaces::format::{format_ago, parse_utc};
use keitora_surfaces::types::WorktreeStatus;

/// The header's work dot: a running build wins over a busy agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkDot {
    Working,
    Busy,
}

/// What a group header shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderView {
    /// The per-worktree dot strip; collapsed groups only.
    pub show_dots: bool,
    /// Some worktree needs input: the ring dot after the name and the waiting edge.
    pub waiting: bool,
    /// The work dot; `None` hides it.
    pub work: Option<WorkDot>,
    /// The live-session count as shown; empty at 0 so the slot keeps its width.
    pub count: String,
    /// Lanes driven by another worktree; the header shows `N driven` when non-zero.
    pub driven: u32,
}

pub fn header_view(stats: &SummaryStats, open: bool) -> HeaderView {
    HeaderView {
        show_dots: !open && !stats.dots.is_empty(),
        waiting: stats.waiting > 0,
        work: if stats.building > 0 {
            Some(WorkDot::Working)
        } else if stats.busy > 0 {
            Some(WorkDot::Busy)
        } else {
            None
        },
        count: if stats.live > 0 {
            stats.live.to_string()
        } else {
            String::new()
        },
        driven: stats.driven,
    }
}

/// The header subtitle's last activity: `active` while a lane is working, else the time
/// since the latest heartbeat; `None` if there is none.
pub fn last_activity_label(stats: &SummaryStats, now_ms: i64) -> Option<String> {
    if stats.active {
        return Some("active".to_string());
    }
    format_ago(stats.last_activity.as_deref(), now_ms)
}

/// `last_activity_label`, and the time (epoch ms, exclusive) until which that label holds
/// for the same `stats`: the next minute boundary after the last heartbeat (`format_ago`
/// counts whole minutes), or never for `active` and for no heartbeat at all. The store
/// keeps a group's label until then instead of re-deriving it on every update.
pub fn last_activity_label_until(stats: &SummaryStats, now_ms: i64) -> (Option<String>, i64) {
    let label = last_activity_label(stats, now_ms);
    if stats.active {
        return (label, i64::MAX);
    }
    let until = match parse_utc(stats.last_activity.as_deref()) {
        None => i64::MAX,
        Some(t) => {
            let m = (now_ms - t).div_euclid(60_000).max(0);
            t.saturating_add((m + 1).saturating_mul(60_000))
        }
    };
    (label, until)
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The group toggle's accessible name: the project, then the summary's signals.
pub fn group_aria_label(key: &str, stats: &SummaryStats) -> String {
    let mut parts = vec![key.to_string()];
    if stats.waiting > 0 {
        parts.push(plural(stats.waiting, "needs input", "need input"));
    }
    if stats.building > 0 {
        parts.push(format!("{} building", stats.building));
    }
    if stats.busy > 0 {
        parts.push(format!("{} busy", stats.busy));
    }
    if stats.driven > 0 {
        parts.push(format!("{} driven", stats.driven));
    }
    if stats.live > 0 {
        parts.push(plural(stats.live, "live session", "live sessions"));
    }
    parts.join(", ")
}

/// Whether a group's sentinel has scrolled out above the rail's top edge (the sticky
/// header is pinned): the earlier DOM's test; the rail asks [`header_pins`].
#[cfg(test)]
pub fn sentinel_above(is_intersecting: bool, sentinel_top: f32, root_top: Option<f32>) -> bool {
    !is_intersecting && root_top.is_some_and(|r| sentinel_top < r)
}

/// One group card in the rail's list, for its sticky header.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PinCard {
    /// Where the header sits unpinned, in list px (the card's top plus its border).
    pub head_top: f32,
    /// How far the header can move down inside its card: the card's inner height less
    /// the header's.
    pub room: f32,
    pub open: bool,
}

/// How far each header is pushed down to stay at the top of the list's view
/// (`.rail-group-head { position: sticky; top: 0 }` inside its card): an open group whose
/// header has scrolled above `view_top` pins there, pushed back up as its card's bottom
/// passes so it never leaves the card. A collapsed group never pins (`stuck = open &&
/// pinned`). `None`: not pinned.
pub fn header_pins(cards: &[PinCard], view_top: f32) -> Vec<Option<f32>> {
    cards
        .iter()
        .map(|c| {
            (c.open && view_top > c.head_top).then(|| (view_top - c.head_top).min(c.room.max(0.0)))
        })
        .collect()
}

/// The list's scrolled distance `view_top`, held to what the list can scroll: `0` to its
/// content less its view. GPUI's wheel adds its delta unclamped and clamps only at the next
/// layout, so the pins (worked out before it) would otherwise see a frame past the end.
pub fn clamp_view_top(view_top: f32, content_h: f32, view_h: f32) -> f32 {
    view_top.clamp(0.0, (content_h - view_h).max(0.0))
}

/// Where the list's view should start to show the span `top..bottom` (list px), with
/// `scroll-padding-top` `pad_top` kept clear above it for the pinned header
/// (`scrollIntoView({ block: "nearest" })`): a span above the view (or under the header)
/// scrolls up to it, one below scrolls down until its bottom shows, and one already in view
/// stays. `None`: no scroll.
pub fn reveal_target(
    top: f32,
    bottom: f32,
    view_top: f32,
    view_h: f32,
    pad_top: f32,
) -> Option<f32> {
    if top < view_top + pad_top {
        Some((top - pad_top).max(0.0))
    } else if bottom > view_top + view_h {
        // A span taller than the view shows its top.
        Some((bottom - view_h).min(top - pad_top).max(0.0))
    } else {
        None
    }
}

/// The 1-based jump number of each available lane, in order.
pub fn lane_hint_badges(lanes: &[LaneModel]) -> Vec<(String, usize)> {
    lanes
        .iter()
        .filter(|l| l.status == WorktreeStatus::Available)
        .enumerate()
        .map(|(i, l)| (l.name.clone(), i + 1))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::lane_state::DotState;
    use keitora_surfaces::types::CliKind;

    fn stats() -> SummaryStats {
        SummaryStats {
            live: 0,
            waiting: 0,
            busy: 0,
            building: 0,
            dots: Vec::new(),
            focused_dot: None,
            overflow: 0,
            last_activity: None,
            active: false,
            driven: 0,
        }
    }

    fn lane(name: &str, status: WorktreeStatus) -> LaneModel {
        LaneModel {
            name: name.into(),
            path: format!("/w/{name}"),
            cli: CliKind::Claude,
            status,
            terminated: false,
            session_state: None,
            attn: None,
            task: None,
            activity: None,
            last_heartbeat: None,
            building: false,
            working: false,
            block_state: if status == WorktreeStatus::Available {
                DotState::Idle
            } else {
                DotState::Offline
            },
            stale: false,
            drive: None,
        }
    }

    #[test]
    fn carries_the_driven_count_into_the_header_view() {
        assert_eq!(header_view(&stats(), true).driven, 0);
        assert_eq!(
            header_view(
                &SummaryStats {
                    driven: 2,
                    ..stats()
                },
                false
            )
            .driven,
            2
        );
    }

    #[test]
    fn names_the_driven_lanes_in_the_accessible_label() {
        let s = SummaryStats {
            busy: 1,
            driven: 2,
            live: 3,
            ..stats()
        };
        assert_eq!(
            group_aria_label("my-game", &s),
            "my-game, 1 busy, 2 driven, 3 live sessions"
        );
        assert_eq!(
            group_aria_label(
                "my-game",
                &SummaryStats {
                    driven: 0,
                    ..stats()
                }
            ),
            "my-game"
        );
    }

    #[test]
    fn shows_the_dot_strip_only_while_collapsed_with_dots() {
        let s = SummaryStats {
            dots: vec![DotState::Idle, DotState::Busy],
            ..stats()
        };
        assert!(header_view(&s, false).show_dots);
        assert!(!header_view(&s, true).show_dots);
        assert!(!header_view(&stats(), false).show_dots);
    }

    #[test]
    fn flags_waiting_whenever_a_lane_needs_input() {
        assert!(
            header_view(
                &SummaryStats {
                    waiting: 1,
                    ..stats()
                },
                false
            )
            .waiting
        );
        assert!(
            header_view(
                &SummaryStats {
                    waiting: 2,
                    ..stats()
                },
                true
            )
            .waiting
        );
        assert!(!header_view(&stats(), false).waiting);
    }

    #[test]
    fn prefers_the_building_work_dot_over_busy() {
        let s = SummaryStats {
            building: 1,
            busy: 3,
            ..stats()
        };
        assert_eq!(header_view(&s, false).work, Some(WorkDot::Working));
        assert_eq!(
            header_view(&SummaryStats { busy: 1, ..stats() }, false).work,
            Some(WorkDot::Busy)
        );
        assert_eq!(header_view(&stats(), false).work, None);
    }

    #[test]
    fn renders_the_live_count_blank_at_zero() {
        assert_eq!(
            header_view(&SummaryStats { live: 7, ..stats() }, false).count,
            "7"
        );
        assert_eq!(header_view(&stats(), true).count, "");
    }

    #[test]
    fn ages_the_latest_heartbeat_or_says_active() {
        let now = keitora_surfaces::format::parse_utc(Some("2026-10-16T12:00:00Z")).unwrap();
        let s = SummaryStats {
            last_activity: Some("2026-10-16 11:58:00".into()),
            ..stats()
        };
        assert_eq!(last_activity_label(&s, now).as_deref(), Some("2m"));
        assert_eq!(
            last_activity_label(&SummaryStats { active: true, ..s }, now).as_deref(),
            Some("active")
        );
        assert_eq!(last_activity_label(&stats(), now), None);
    }

    #[test]
    fn the_activity_label_holds_until_the_next_minute_boundary() {
        let t = keitora_surfaces::format::parse_utc(Some("2026-10-16T11:58:00Z")).unwrap();
        let s = SummaryStats {
            last_activity: Some("2026-10-16 11:58:00".into()),
            ..stats()
        };
        // 2m30s after: "2m" until 3m after.
        let (label, until) = last_activity_label_until(&s, t + 150_000);
        assert_eq!((label.as_deref(), until), (Some("2m"), t + 180_000));
        // The label really is the same up to then, and changes there.
        assert_eq!(last_activity_label(&s, until - 1).as_deref(), Some("2m"));
        assert_eq!(last_activity_label(&s, until).as_deref(), Some("3m"));
        // Under a minute (or in the future): "now" until the first minute.
        assert_eq!(last_activity_label_until(&s, t - 5_000).1, t + 60_000);
        // `active` and no heartbeat never expire on their own.
        let active = SummaryStats { active: true, ..s };
        assert_eq!(last_activity_label_until(&active, t).1, i64::MAX);
        assert_eq!(last_activity_label_until(&stats(), t), (None, i64::MAX));
    }

    #[test]
    fn label_is_just_the_project_when_nothing_is_going_on() {
        assert_eq!(group_aria_label("my-game", &stats()), "my-game");
    }

    #[test]
    fn label_lists_the_summary_signals_in_order() {
        let s = SummaryStats {
            waiting: 2,
            building: 1,
            busy: 1,
            live: 7,
            ..stats()
        };
        assert_eq!(
            group_aria_label("my-game", &s),
            "my-game, 2 need input, 1 building, 1 busy, 7 live sessions"
        );
    }

    #[test]
    fn label_uses_the_singular_forms() {
        let s = SummaryStats {
            waiting: 1,
            live: 1,
            ..stats()
        };
        assert_eq!(
            group_aria_label("tools", &s),
            "tools, 1 needs input, 1 live session"
        );
    }

    #[test]
    fn stuck_when_the_sentinel_left_through_the_top() {
        assert!(sentinel_above(false, -20.0, Some(100.0)));
    }

    #[test]
    fn not_stuck_while_the_sentinel_is_visible() {
        assert!(!sentinel_above(true, 120.0, Some(100.0)));
    }

    #[test]
    fn not_stuck_when_the_sentinel_left_through_the_bottom() {
        assert!(!sentinel_above(false, 900.0, Some(100.0)));
    }

    #[test]
    fn not_stuck_without_a_root_rect() {
        assert!(!sentinel_above(false, -20.0, None));
    }

    #[test]
    fn numbers_available_lanes_in_order_skipping_the_rest() {
        let badges = lane_hint_badges(&[
            lane("a", WorktreeStatus::Available),
            lane("gone", WorktreeStatus::Missing),
            lane("b", WorktreeStatus::Available),
            lane("c", WorktreeStatus::Available),
        ]);
        assert_eq!(
            badges,
            [
                ("a".to_string(), 1),
                ("b".to_string(), 2),
                ("c".to_string(), 3)
            ]
        );
    }

    // ── header_pins ──────────────────────────────────────────────────────────

    fn card(head_top: f32, room: f32, open: bool) -> PinCard {
        PinCard {
            head_top,
            room,
            open,
        }
    }

    #[test]
    fn a_header_scrolled_past_pins_at_the_view_top() {
        let pins = header_pins(&[card(100.0, 300.0, true)], 150.0);
        assert_eq!(pins, [Some(50.0)]);
    }

    #[test]
    fn a_header_still_in_view_stays_put() {
        assert_eq!(header_pins(&[card(100.0, 300.0, true)], 100.0), [None]);
        assert_eq!(header_pins(&[card(100.0, 300.0, true)], 40.0), [None]);
    }

    #[test]
    fn the_card_bottom_pushes_the_pinned_header_back_up() {
        // 300 px of room: past it, the header rides the card's bottom up.
        assert_eq!(
            header_pins(&[card(100.0, 300.0, true)], 600.0),
            [Some(300.0)]
        );
        assert_eq!(header_pins(&[card(100.0, -5.0, true)], 600.0), [Some(0.0)]);
    }

    #[test]
    fn a_collapsed_group_never_pins() {
        assert_eq!(header_pins(&[card(100.0, 0.0, false)], 150.0), [None]);
    }

    #[test]
    fn only_the_group_under_the_view_top_pins() {
        let cards = [
            card(0.0, 200.0, true),
            card(230.0, 200.0, true),
            card(460.0, 200.0, false),
        ];
        // The first card has scrolled fully past: its header rides at its bottom.
        assert_eq!(header_pins(&cards, 300.0), [Some(200.0), Some(70.0), None]);
        assert_eq!(header_pins(&cards, 0.0), [None, None, None]);
    }

    // ── clamp_view_top ───────────────────────────────────────────────────────

    #[test]
    fn the_view_top_is_held_inside_the_scrollable_range() {
        assert_eq!(clamp_view_top(120.0, 1000.0, 400.0), 120.0);
        assert_eq!(clamp_view_top(0.0, 1000.0, 400.0), 0.0);
        assert_eq!(clamp_view_top(600.0, 1000.0, 400.0), 600.0);
        // Past either end: back to the end.
        assert_eq!(clamp_view_top(-30.0, 1000.0, 400.0), 0.0);
        assert_eq!(clamp_view_top(750.0, 1000.0, 400.0), 600.0);
        // Content shorter than the view never scrolls.
        assert_eq!(clamp_view_top(50.0, 300.0, 400.0), 0.0);
    }

    // ── reveal_target ────────────────────────────────────────────────────────

    #[test]
    fn a_lane_in_view_stays_put() {
        assert_eq!(reveal_target(300.0, 360.0, 200.0, 400.0, 68.0), None);
    }

    #[test]
    fn a_lane_below_the_view_scrolls_until_its_bottom_shows() {
        assert_eq!(reveal_target(700.0, 760.0, 200.0, 400.0, 68.0), Some(360.0));
    }

    #[test]
    fn a_lane_above_or_under_the_pinned_header_scrolls_up_past_the_header() {
        assert_eq!(reveal_target(100.0, 160.0, 200.0, 400.0, 68.0), Some(32.0));
        // Under the pinned header (inside the padding) counts as hidden.
        assert_eq!(reveal_target(230.0, 290.0, 200.0, 400.0, 68.0), Some(162.0));
        // Never above the list's top.
        assert_eq!(reveal_target(20.0, 80.0, 200.0, 400.0, 68.0), Some(0.0));
    }

    #[test]
    fn a_lane_taller_than_the_view_shows_its_top() {
        assert_eq!(
            reveal_target(700.0, 1300.0, 200.0, 400.0, 68.0),
            Some(632.0)
        );
    }
}
