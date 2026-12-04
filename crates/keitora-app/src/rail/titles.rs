//! The rail's hover tooltips, word for word as React's `title`s (`src/components/rail/Lane.tsx`,
//! `ProjectGroup.tsx`).

use crate::rail::drive_badge::{drive_kind, DriveKind};
use crate::rail::groups::LaneModel;
use keitora_surfaces::types::{AttentionKind, WorkflowState, WorktreeStatus};

/// A terminated lane's status block, and its name's suffix.
pub const TERMINATED_LABEL: &str = "Terminated";
/// A waiting session, on the rail (the group's ring, a lane's name).
pub const WAITING_LABEL: &str = "needs input";

/// A worktree that isn't usable, as the rail says it.
pub fn status_label(s: WorktreeStatus) -> &'static str {
    match s {
        WorktreeStatus::Available => "",
        WorktreeStatus::Missing => "path not found",
        WorktreeStatus::NotDir => "not a directory",
        WorktreeStatus::NotGit => "not a git worktree",
    }
}

/// A lane name's tooltip (`nameTitle`): why it is as it is, or its path.
pub fn lane_name_title(lane: &LaneModel) -> String {
    let deciding_by = (drive_kind(lane.drive.as_ref(), lane.session_state)
        == Some(DriveKind::Deciding))
    .then(|| lane.drive.as_ref().and_then(|d| d.driven_by.as_deref()))
    .flatten();
    if lane.terminated {
        format!("{} — {TERMINATED_LABEL}", lane.name)
    } else if let Some(by) = deciding_by {
        format!("{} — {by} deciding", lane.name)
    } else if let Some(state) = lane.session_state {
        let said = if lane.attn == Some(AttentionKind::Waiting) {
            WAITING_LABEL
        } else {
            state.as_str()
        };
        format!("{} — {said}", lane.name)
    } else if lane.status == WorktreeStatus::Available {
        lane.path.clone()
    } else {
        format!("{} — {}", lane.name, status_label(lane.status))
    }
}

/// The workflow stage chip's tooltip: an unreadable state file says so, else its detail.
pub fn stage_title(w: &WorkflowState) -> Option<String> {
    if w.unreadable {
        Some("state file unreadable — showing last good value".into())
    } else {
        w.stage_detail.clone()
    }
}

/// A work dot's tooltip, a lane's or a group's.
pub fn work_title(building: bool) -> &'static str {
    if building {
        "building"
    } else {
        "agent busy"
    }
}

/// The toast after a switch to project `key` (`switchProject.ts`).
pub fn switched_to(key: &str) -> String {
    format!("Switched to {key}.")
}

/// The group's driven count's tooltip.
pub fn driven_title(n: u32) -> String {
    format!(
        "{n} worktree{} driven by another worktree",
        if n == 1 { "" } else { "s" }
    )
}

/// The group's live count's tooltip; none without a count. Its plural follows the live
/// sessions, as React's does.
pub fn live_count_title(count: &str, live: u32) -> Option<String> {
    (!count.is_empty()).then(|| format!("{count} live session{}", if live == 1 { "" } else { "s" }))
}

/// The group's last-activity tooltip.
pub fn ago_title(ago: &str) -> &'static str {
    if ago == "active" {
        "working now"
    } else {
        "last activity"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rail::drive_badge::LaneDrive;
    use keitora_surfaces::types::SessionState;

    fn lane() -> LaneModel {
        LaneModel {
            name: "alpha".into(),
            path: "D:/repos/proj/alpha".into(),
            cli: keitora_surfaces::CliKind::Claude,
            status: WorktreeStatus::Available,
            terminated: false,
            session_state: None,
            attn: None,
            task: None,
            activity: None,
            last_heartbeat: None,
            building: false,
            working: false,
            block_state: crate::board::lane_state::DotState::Idle,
            stale: false,
            drive: None,
        }
    }

    #[test]
    fn a_lane_name_says_why_or_where() {
        assert_eq!(lane_name_title(&lane()), "D:/repos/proj/alpha");
        let gone = LaneModel {
            status: WorktreeStatus::NotGit,
            ..lane()
        };
        assert_eq!(lane_name_title(&gone), "alpha — not a git worktree");
        let busy = LaneModel {
            session_state: Some(SessionState::Busy),
            ..lane()
        };
        assert_eq!(lane_name_title(&busy), "alpha — busy");
        let waiting = LaneModel {
            session_state: Some(SessionState::Waiting),
            attn: Some(AttentionKind::Waiting),
            ..lane()
        };
        assert_eq!(lane_name_title(&waiting), "alpha — needs input");
        let terminated = LaneModel {
            terminated: true,
            ..busy.clone()
        };
        assert_eq!(lane_name_title(&terminated), "alpha — Terminated");
        let deciding = LaneModel {
            session_state: Some(SessionState::Waiting),
            drive: Some(LaneDrive {
                driven_by: Some("main".into()),
                drives: Vec::new(),
                pending_prompts: 1,
                paused: false,
                brokered: true,
                escalated_reason: None,
            }),
            ..lane()
        };
        assert_eq!(lane_name_title(&deciding), "alpha — main deciding");
    }

    #[test]
    fn the_group_titles_match_react() {
        assert_eq!(driven_title(1), "1 worktree driven by another worktree");
        assert_eq!(driven_title(2), "2 worktrees driven by another worktree");
        assert_eq!(live_count_title("", 0), None);
        assert_eq!(live_count_title("3", 3).as_deref(), Some("3 live sessions"));
        assert_eq!(live_count_title("1", 1).as_deref(), Some("1 live session"));
        assert_eq!(ago_title("active"), "working now");
        assert_eq!(ago_title("5m"), "last activity");
        assert_eq!(
            (work_title(true), work_title(false)),
            ("building", "agent busy")
        );
    }

    #[test]
    fn the_stage_chip_says_when_its_file_is_unreadable() {
        let w: WorkflowState = serde_json::from_value(serde_json::json!({
            "stage": "review",
            "stageTotal": 5,
            "stageDetail": "waiting on review",
            "branchMismatch": false,
            "fileMtime": 0,
            "stale": false,
            "unreadable": false,
        }))
        .unwrap();
        assert_eq!(stage_title(&w).as_deref(), Some("waiting on review"));
        let bad = WorkflowState {
            unreadable: true,
            ..w
        };
        assert_eq!(
            stage_title(&bad).as_deref(),
            Some("state file unreadable — showing last good value")
        );
    }
}
