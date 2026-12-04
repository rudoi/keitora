//! The task inspector's rules (`Inspector.tsx` and `taskStyles.ts`): which actions it
//! offers, how a dependency and the status read, and the activity's short timestamps.

use keitora_surfaces::tasks::{DepNode, Priority, Task, TaskStatus, TaskWithDeps};

pub const EMPTY: &str = "Select a task to inspect";
pub const ACTIVITY: &str = "Activity";
pub const CONFIRM_DELETE: &str = "Confirm delete?";

/// Which of the task actions the footer shows (Edit and Delete always show).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Actions {
    /// Open, unblocked, and someone to claim it as.
    pub claim: bool,
    /// Active and the actor's own: Done and Unclaim.
    pub mine: bool,
}

/// The footer's actions for `task`, acting as `actor` (the rail's selected worktree).
pub fn actions(task: &TaskWithDeps, actor: Option<&str>) -> Actions {
    let Some(actor) = actor else {
        return Actions::default();
    };
    Actions {
        claim: task.status == TaskStatus::Open && task.blocked_by.is_empty(),
        mine: task.status == TaskStatus::Active && task.assigned_to.as_deref() == Some(actor),
    }
}

/// How a dependency's marker reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepMarker {
    /// `✓`, finished.
    Done,
    /// `•`, still blocking the task.
    Blocking,
    /// `•`, neither (an indirect dependency that isn't finished).
    Other,
}

impl DepMarker {
    pub fn glyph(self) -> &'static str {
        match self {
            DepMarker::Done => "✓",
            DepMarker::Blocking | DepMarker::Other => "•",
        }
    }
}

/// A dependency row's marker: done, or blocking `task` directly.
pub fn dep_marker(dep: &DepNode, task: &TaskWithDeps) -> DepMarker {
    if dep.status == TaskStatus::Done {
        DepMarker::Done
    } else if task.blocked_by.contains(&dep.id) {
        DepMarker::Blocking
    } else {
        DepMarker::Other
    }
}

/// The Status line: `{status} · @{assignee}` or `{status} · unassigned`.
pub fn status_line(task: &Task) -> String {
    match &task.assigned_to {
        Some(who) => format!("{} · @{who}", task.status.as_str()),
        None => format!("{} · unassigned", task.status.as_str()),
    }
}

/// The priority pill's text (CSS `capitalize`).
pub fn priority_label(p: Priority) -> &'static str {
    match p {
        Priority::Low => "Low",
        Priority::Normal => "Normal",
        Priority::High => "High",
        Priority::Urgent => "Urgent",
    }
}

/// An activity row's time (`shortTime`): `YYYY-MM-DD HH:MM…` reads `MM-DD HH:MM` (UTC, as
/// stored); anything else is shown as it is.
pub fn short_time(ts: &str) -> &str {
    let b = ts.as_bytes();
    let digits = |r: std::ops::Range<usize>| {
        r.into_iter()
            .all(|i| b.get(i).is_some_and(u8::is_ascii_digit))
    };
    let shaped = b.len() >= 16
        && digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && b[10] == b' '
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16);
    if shaped {
        &ts[5..16]
    } else {
        ts
    }
}

/// An activity row's text: its detail, or `@{worktree}` when it has none.
pub fn activity_text(detail: &str, worktree: &str) -> String {
    if detail.is_empty() {
        format!("@{worktree}")
    } else {
        detail.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(status: TaskStatus, assigned: Option<&str>, blocked_by: &[i64]) -> TaskWithDeps {
        let mut t = Task::new(5, "t", status);
        t.assigned_to = assigned.map(str::to_string);
        TaskWithDeps {
            task: t,
            blocked_by: blocked_by.to_vec(),
            blocks: Vec::new(),
        }
    }

    #[test]
    fn claim_needs_an_open_unblocked_task_and_an_actor() {
        let open = task(TaskStatus::Open, None, &[]);
        assert!(actions(&open, Some("alpha")).claim);
        assert!(!actions(&open, None).claim);
        assert!(!actions(&task(TaskStatus::Open, None, &[3]), Some("alpha")).claim);
        assert!(!actions(&task(TaskStatus::Backlog, None, &[]), Some("alpha")).claim);
        // Open and reserved to someone else still offers it (the store refuses).
        assert!(actions(&task(TaskStatus::Open, Some("bravo"), &[]), Some("alpha")).claim);
    }

    #[test]
    fn done_and_unclaim_need_the_actor_s_own_active_task() {
        let mine = task(TaskStatus::Active, Some("alpha"), &[]);
        assert!(actions(&mine, Some("alpha")).mine);
        assert!(!actions(&mine, Some("bravo")).mine);
        assert!(!actions(&mine, None).mine);
        assert!(!actions(&task(TaskStatus::Open, Some("alpha"), &[]), Some("alpha")).mine);
    }

    #[test]
    fn a_dependency_reads_done_blocking_or_other() {
        let t = task(TaskStatus::Open, None, &[3]);
        let dep = |id, status| DepNode {
            id,
            depth: 1,
            title: "d".into(),
            status,
        };
        assert_eq!(dep_marker(&dep(2, TaskStatus::Done), &t), DepMarker::Done);
        assert_eq!(
            dep_marker(&dep(3, TaskStatus::Open), &t),
            DepMarker::Blocking
        );
        assert_eq!(
            dep_marker(&dep(4, TaskStatus::Active), &t),
            DepMarker::Other
        );
        assert_eq!(DepMarker::Done.glyph(), "✓");
        assert_eq!(DepMarker::Blocking.glyph(), "•");
    }

    #[test]
    fn the_status_line_names_the_assignee() {
        assert_eq!(
            status_line(&task(TaskStatus::Active, Some("alpha"), &[]).task),
            "active · @alpha"
        );
        assert_eq!(
            status_line(&task(TaskStatus::Open, None, &[]).task),
            "open · unassigned"
        );
    }

    #[test]
    fn short_time_keeps_month_day_hour_minute() {
        assert_eq!(short_time("2026-11-29 08:05:31"), "11-29 08:05");
        assert_eq!(short_time("2026-11-29 08:05"), "11-29 08:05");
        assert_eq!(short_time("yesterday"), "yesterday");
        assert_eq!(short_time("2026-11-29T08:05:31Z"), "2026-11-29T08:05:31Z");
    }

    #[test]
    fn an_activity_row_falls_back_to_its_worktree() {
        assert_eq!(activity_text("", "alpha"), "@alpha");
        assert_eq!(activity_text("title, priority", "alpha"), "title, priority");
    }

    #[test]
    fn the_priority_pill_is_capitalised() {
        assert_eq!(priority_label(Priority::Urgent), "Urgent");
        assert_eq!(priority_label(Priority::Low), "Low");
    }
}
