//! Fixed row heights for the rail and the pure height of a project group card, so each
//! group view can be drawn cached at a known height. Sizes come from `App.css`
//! (`.rail` `--head-*`, `.rail-group*`, `.lane*`); text rows use their CSS line height
//! (`font-size × line-height`, or about 1.2 × font-size for `normal`).

use crate::rail::activity::show_build_bar;
use crate::rail::drive_badge::drive_tag;
use crate::rail::group_view::header_view;
use crate::rail::groups::{GroupModel, LaneModel, SummaryStats};
use keitora_surfaces::types::WorktreeStatus;

/// Row sizes in px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RailMetrics {
    /// `.rail-group` border, each side.
    pub card_border: f32,
    /// `.rail-group-head` border (transparent), each side.
    pub head_border: f32,
    /// `--head-pad-t`.
    pub head_pad_t: f32,
    /// `--head-row`: the title row and the monogram tile.
    pub head_row: f32,
    /// `--head-gap`: between the header's rows.
    pub head_gap: f32,
    /// `--head-sub`: the subtitle row.
    pub head_sub: f32,
    /// `--head-pad-b`.
    pub head_pad_b: f32,
    /// The collapsed header's dot strip row.
    pub dots_row: f32,
    /// The dot strip's extra top margin (on top of `head_gap`).
    pub dots_margin_t: f32,
    /// `.rail-group-lanes` vertical padding.
    pub lanes_pad_t: f32,
    pub lanes_pad_b: f32,
    /// `.rail-group-empty` ("Loading…" / "No worktrees"): padding plus one line.
    pub empty_row: f32,
    /// `.lane` border, each side.
    pub lane_border: f32,
    /// `.lane` vertical padding, each side.
    pub lane_pad_y: f32,
    /// `.lane` gap between its rows.
    pub lane_gap: f32,
    /// `.lane-row` bottom margin.
    pub lane_margin_b: f32,
    /// The name row (22px action buttons).
    pub lane_head_row: f32,
    /// The drive tag / stage chip row (9.5px text plus chip padding and border).
    pub lane_meta_row: f32,
    /// The task title (11.5px × 1.35).
    pub lane_task_row: f32,
    /// The branch (9.5px × 1.3).
    pub lane_branch_row: f32,
    /// The build bar: 1 margin + 12 label row + 3 + 5 track + 3 + 12 detail row.
    pub lane_build_row: f32,
    /// `.rail-group + .rail-group` margin (between cards; not part of a card).
    pub group_gap: f32,
}

impl Default for RailMetrics {
    fn default() -> Self {
        RailMetrics {
            card_border: 1.0,
            head_border: 1.0,
            head_pad_t: 9.0,
            head_row: 22.0,
            head_gap: 4.0,
            head_sub: 13.0,
            head_pad_b: 10.0,
            dots_row: 10.0,
            dots_margin_t: 2.0,
            lanes_pad_t: 6.0,
            lanes_pad_b: 3.0,
            empty_row: 24.0,
            lane_border: 1.0,
            lane_pad_y: 10.0,
            lane_gap: 5.0,
            lane_margin_b: 7.0,
            lane_head_row: 22.0,
            lane_meta_row: 16.0,
            lane_task_row: 11.5 * 1.35,
            lane_branch_row: 9.5 * 1.3,
            lane_build_row: 36.0,
            group_gap: 10.0,
        }
    }
}

/// Which optional rows a lane shows, in order under its name row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct LaneRows {
    /// The drive tag and/or the stage chip.
    pub meta: bool,
    pub task: bool,
    pub branch: bool,
    pub build: bool,
}

/// The rows `Lane.tsx` renders for `lane`.
pub fn lane_rows(lane: &LaneModel) -> LaneRows {
    let ok = lane.status == WorktreeStatus::Available;
    let act = lane.activity.as_ref();
    let tag = drive_tag(lane.drive.as_ref(), lane.session_state).is_some();
    let stage = ok && act.is_some_and(|a| a.workflow.is_some());
    LaneRows {
        meta: tag || stage,
        task: lane.task.is_some(),
        branch: ok && act.is_some_and(|a| a.branch.is_some()),
        build: ok && show_build_bar(act),
    }
}

/// A lane card's height (without its bottom margin).
pub fn lane_height(lane: &LaneModel, m: &RailMetrics) -> f32 {
    let rows = lane_rows(lane);
    let mut h = 2.0 * (m.lane_border + m.lane_pad_y) + m.lane_head_row;
    for (shown, row) in [
        (rows.meta, m.lane_meta_row),
        (rows.task, m.lane_task_row),
        (rows.branch, m.lane_branch_row),
        (rows.build, m.lane_build_row),
    ] {
        if shown {
            h += m.lane_gap + row;
        }
    }
    h
}

/// A group header's height: its rows, plus the dot strip while collapsed with dots.
pub fn header_height(stats: &SummaryStats, expanded: bool, m: &RailMetrics) -> f32 {
    let mut h =
        2.0 * m.head_border + m.head_pad_t + m.head_row + m.head_gap + m.head_sub + m.head_pad_b;
    if header_view(stats, expanded).show_dots {
        h += m.head_gap + m.dots_margin_t + m.dots_row;
    }
    h
}

/// A project group card's height: border, header, and while expanded its lanes (or the
/// empty / loading line).
pub fn group_height(group: &GroupModel, expanded: bool, m: &RailMetrics) -> f32 {
    let mut h = 2.0 * m.card_border + header_height(&group.summary_stats, expanded, m);
    if expanded {
        h += m.lanes_pad_t + m.lanes_pad_b;
        if group.lanes.is_empty() {
            h += m.empty_row;
        } else {
            h += group
                .lanes
                .iter()
                .map(|l| lane_height(l, m) + m.lane_margin_b)
                .sum::<f32>();
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::lane_state::DotState;
    use crate::rail::drive_badge::LaneDrive;
    use keitora_surfaces::types::{
        BuildProgress, BuildState, CliKind, ProjectSummary, SessionState, TaskRef, WorkflowState,
        WorktreeActivity,
    };

    fn lane(name: &str) -> LaneModel {
        LaneModel {
            name: name.into(),
            path: format!("D:/repos/proj/{name}"),
            cli: CliKind::Claude,
            status: WorktreeStatus::Available,
            terminated: false,
            session_state: None,
            attn: None,
            task: None,
            activity: None,
            last_heartbeat: None,
            building: false,
            working: false,
            block_state: DotState::Idle,
            stale: false,
            drive: None,
        }
    }

    fn stats(dots: usize) -> SummaryStats {
        SummaryStats {
            live: 0,
            waiting: 0,
            busy: 0,
            building: 0,
            dots: vec![DotState::Idle; dots],
            focused_dot: None,
            overflow: 0,
            last_activity: None,
            active: false,
            driven: 0,
        }
    }

    fn group(lanes: Vec<LaneModel>) -> GroupModel {
        GroupModel {
            key: "proj".into(),
            resolved_name: "proj".into(),
            summary: ProjectSummary {
                name: "proj".into(),
                resolved_name: "proj".into(),
                root: "D:/repos/proj".into(),
                active: false,
                db_path: "D:/repos/proj/tasks.db".into(),
                worktrees: Vec::new(),
                backend: "sqlite".into(),
            },
            is_active: false,
            loading: false,
            summary_stats: stats(lanes.len()),
            lanes,
        }
    }

    fn workflow() -> WorkflowState {
        WorkflowState {
            stage: "implementing".into(),
            stage_ordinal: None,
            stage_total: 9,
            stage_detail: None,
            work_number: None,
            branch: None,
            branch_mismatch: false,
            done: None,
            total: None,
            pr_url: None,
            complexity: None,
            file_mtime: 0,
            stale: false,
            unreadable: false,
        }
    }

    fn build() -> BuildProgress {
        BuildProgress {
            adapter: "ubt".into(),
            label: "UBT".into(),
            done: 1,
            total: 4,
            phase: None,
            state: BuildState::Failed,
            started_at: 0,
            eta_secs: None,
            percent: 25,
            message: None,
        }
    }

    fn full_lane() -> LaneModel {
        LaneModel {
            task: Some(TaskRef {
                id: 3,
                title: "Do it".into(),
            }),
            activity: Some(WorktreeActivity {
                workflow: Some(workflow()),
                branch: Some("feature".into()),
                build: Some(build()),
                ..WorktreeActivity::new("proj", "alpha")
            }),
            ..lane("alpha")
        }
    }

    const M: RailMetrics = RailMetrics {
        card_border: 1.0,
        head_border: 1.0,
        head_pad_t: 9.0,
        head_row: 22.0,
        head_gap: 4.0,
        head_sub: 13.0,
        head_pad_b: 10.0,
        dots_row: 10.0,
        dots_margin_t: 2.0,
        lanes_pad_t: 6.0,
        lanes_pad_b: 3.0,
        empty_row: 24.0,
        lane_border: 1.0,
        lane_pad_y: 10.0,
        lane_gap: 5.0,
        lane_margin_b: 7.0,
        lane_head_row: 22.0,
        lane_meta_row: 16.0,
        lane_task_row: 15.5,
        lane_branch_row: 12.5,
        lane_build_row: 36.0,
        group_gap: 10.0,
    };

    #[test]
    fn defaults_follow_the_css_sizes() {
        let d = RailMetrics::default();
        // The rail's scroll padding: the open header's rows plus its 2px border.
        let open_head = d.head_pad_t + d.head_row + d.head_gap + d.head_sub + d.head_pad_b;
        assert_eq!(open_head + 2.0 * d.head_border, 60.0);
        assert!((d.lane_task_row - 15.525).abs() < 1e-4);
        assert!((d.lane_branch_row - 12.35).abs() < 1e-4);
    }

    #[test]
    fn a_collapsed_group_is_its_header_with_or_without_dots() {
        // 2 (card) + 60 (header).
        assert_eq!(group_height(&group(Vec::new()), false, &M), 62.0);
        // The dot strip adds gap 4 + margin 2 + row 10.
        assert_eq!(group_height(&group(vec![lane("a")]), false, &M), 78.0);
    }

    #[test]
    fn an_open_group_drops_the_dots_and_adds_its_lanes() {
        // 62 + lanes padding 9 + one bare lane (2 + 20 + 22 = 44) + margin 7.
        assert_eq!(
            group_height(&group(vec![lane("a")]), true, &M),
            62.0 + 9.0 + 44.0 + 7.0
        );
        assert_eq!(
            group_height(&group(vec![lane("a"), lane("b")]), true, &M),
            62.0 + 9.0 + 2.0 * 51.0
        );
    }

    #[test]
    fn an_open_empty_or_loading_group_shows_one_line() {
        assert_eq!(
            group_height(&group(Vec::new()), true, &M),
            62.0 + 9.0 + 24.0
        );
        let loading = GroupModel {
            loading: true,
            ..group(Vec::new())
        };
        assert_eq!(group_height(&loading, true, &M), 95.0);
    }

    #[test]
    fn a_lane_adds_a_gap_and_a_row_for_each_optional_row() {
        assert_eq!(lane_height(&lane("a"), &M), 44.0);
        assert_eq!(
            lane_rows(&full_lane()),
            LaneRows {
                meta: true,
                task: true,
                branch: true,
                build: true,
            }
        );
        assert_eq!(
            lane_height(&full_lane(), &M),
            44.0 + (5.0 + 16.0) + (5.0 + 15.5) + (5.0 + 12.5) + (5.0 + 36.0)
        );
    }

    #[test]
    fn an_unavailable_lane_shows_no_activity_rows_but_keeps_its_task() {
        let missing = LaneModel {
            status: WorktreeStatus::Missing,
            ..full_lane()
        };
        assert_eq!(
            lane_rows(&missing),
            LaneRows {
                task: true,
                ..LaneRows::default()
            }
        );
    }

    #[test]
    fn a_drive_tag_alone_shows_the_meta_row() {
        let driven = LaneModel {
            session_state: Some(SessionState::Idle),
            drive: Some(LaneDrive {
                driven_by: Some("bravo".into()),
                drives: Vec::new(),
                pending_prompts: 0,
                paused: false,
                brokered: false,
                escalated_reason: None,
            }),
            ..lane("a")
        };
        assert!(lane_rows(&driven).meta);
        assert_eq!(lane_height(&driven, &M), 44.0 + 21.0);
    }

    #[test]
    fn header_height_follows_the_dot_strip() {
        assert_eq!(header_height(&stats(0), false, &M), 60.0);
        assert_eq!(header_height(&stats(3), false, &M), 76.0);
        assert_eq!(header_height(&stats(3), true, &M), 60.0);
    }
}
