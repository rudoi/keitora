//! Which lanes the stage shows as terminal panes (`paneVisibility.ts`'s `isPaneVisible`, plus
//! the GPUI shell's pane cap): the board shows none, Focus the selected lane, and the grid
//! every available lane of the active project, live up to the cap.

use crate::rail::attention::ShellView;

/// The lane a terminal pane is shown for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageLane {
    /// `project/worktree`: the terminal source's lane key.
    pub key: String,
    pub project: String,
    pub worktree: String,
    /// The session was terminated (the pane shows Launch / Launch fresh).
    pub terminated: bool,
}

/// What the stage shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StagePlan {
    /// Lanes shown as live panes, in cell order.
    pub live: Vec<StageLane>,
    /// Lanes the grid has no pane for, past the cap, in order.
    pub capped: Vec<StageLane>,
}

/// The stage's plan for `view`. `lanes` are the active project's available lanes in order
/// (a missing worktree has no lane); `selected` is the selected worktree's name.
///
/// In the grid the selected lane is always live, then the others in order until `cap` lanes
/// are; the live lanes keep their order, so a pane's cell doesn't move when the selection
/// does.
pub fn plan(view: ShellView, selected: Option<&str>, lanes: &[StageLane], cap: usize) -> StagePlan {
    let is_selected = |l: &StageLane| selected == Some(l.worktree.as_str());
    match view {
        ShellView::Board => StagePlan::default(),
        ShellView::Focus => StagePlan {
            live: lanes
                .iter()
                .filter(|l| is_selected(l))
                .take(1)
                .cloned()
                .collect(),
            capped: Vec::new(),
        },
        ShellView::Grid => {
            let mut room = cap.saturating_sub(usize::from(lanes.iter().any(is_selected)));
            let mut out = StagePlan::default();
            for l in lanes {
                if is_selected(l) && cap > 0 {
                    out.live.push(l.clone());
                } else if room > 0 && !is_selected(l) {
                    room -= 1;
                    out.live.push(l.clone());
                } else {
                    out.capped.push(l.clone());
                }
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane(wt: &str) -> StageLane {
        StageLane {
            key: format!("proj/{wt}"),
            project: "proj".into(),
            worktree: wt.into(),
            terminated: false,
        }
    }

    fn lanes(names: &[&str]) -> Vec<StageLane> {
        names.iter().map(|n| lane(n)).collect()
    }

    fn names(ls: &[StageLane]) -> Vec<&str> {
        ls.iter().map(|l| l.worktree.as_str()).collect()
    }

    const FOUR: &[&str] = &["main", "alpha", "bravo", "charlie"];

    #[test]
    fn the_board_shows_no_lane() {
        let p = plan(ShellView::Board, Some("alpha"), &lanes(FOUR), 4);
        assert_eq!(p, StagePlan::default());
    }

    #[test]
    fn focus_shows_only_the_selected_lane() {
        let p = plan(ShellView::Focus, Some("bravo"), &lanes(FOUR), 4);
        assert_eq!(names(&p.live), ["bravo"]);
        assert!(p.capped.is_empty());
    }

    #[test]
    fn focus_without_an_available_selection_shows_nothing() {
        for sel in [None, Some("delta")] {
            let p = plan(ShellView::Focus, sel, &lanes(FOUR), 4);
            assert_eq!(p, StagePlan::default(), "{sel:?}");
        }
    }

    #[test]
    fn the_grid_shows_every_lane_in_order_under_the_cap() {
        let mut ls = lanes(FOUR);
        ls[3].terminated = true;
        let p = plan(ShellView::Grid, Some("bravo"), &ls, 4);
        assert_eq!(names(&p.live), FOUR);
        assert!(p.live[3].terminated, "a terminated lane keeps its cell");
        assert!(p.capped.is_empty());
    }

    #[test]
    fn past_the_cap_the_selected_lane_stays_live_and_the_rest_wait_in_order() {
        let ls = lanes(&["main", "alpha", "bravo", "charlie", "delta", "echo"]);
        let p = plan(ShellView::Grid, Some("echo"), &ls, 4);
        assert_eq!(names(&p.live), ["main", "alpha", "bravo", "echo"]);
        assert_eq!(names(&p.capped), ["charlie", "delta"]);
        let p = plan(ShellView::Grid, Some("alpha"), &ls, 4);
        assert_eq!(names(&p.live), ["main", "alpha", "bravo", "charlie"]);
        assert_eq!(names(&p.capped), ["delta", "echo"]);
    }

    #[test]
    fn the_grid_without_a_selection_fills_the_cap_in_order() {
        let ls = lanes(&["main", "alpha", "bravo", "charlie", "delta"]);
        for sel in [None, Some("zulu")] {
            let p = plan(ShellView::Grid, sel, &ls, 4);
            assert_eq!(names(&p.live), FOUR, "{sel:?}");
            assert_eq!(names(&p.capped), ["delta"], "{sel:?}");
        }
    }

    #[test]
    fn a_tiny_cap_still_keeps_the_selected_lane_first() {
        let ls = lanes(FOUR);
        let p = plan(ShellView::Grid, Some("charlie"), &ls, 1);
        assert_eq!(names(&p.live), ["charlie"]);
        assert_eq!(names(&p.capped), ["main", "alpha", "bravo"]);
        let p = plan(ShellView::Grid, Some("charlie"), &ls, 0);
        assert!(p.live.is_empty());
        assert_eq!(names(&p.capped), FOUR);
    }

    #[test]
    fn an_empty_project_shows_nothing() {
        for view in [ShellView::Focus, ShellView::Grid] {
            assert_eq!(plan(view, Some("main"), &[], 4), StagePlan::default());
        }
    }
}
