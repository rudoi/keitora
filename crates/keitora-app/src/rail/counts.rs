//! Per-project live session counts from daemon session hints (`src/lib/sessionCounts.ts`).

use std::collections::HashMap;

use keitora_surfaces::types::SessionHint;

/// The number of hints per project name.
pub fn counts_by_project(sessions: &[SessionHint]) -> HashMap<String, u32> {
    let mut m = HashMap::new();
    for s in sessions {
        *m.entry(s.project.clone()).or_insert(0) += 1;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(project: &str, worktree: &str) -> SessionHint {
        SessionHint {
            project: project.into(),
            worktree: worktree.into(),
            gen: 1,
        }
    }

    #[test]
    fn empty_for_an_empty_list() {
        assert!(counts_by_project(&[]).is_empty());
    }

    #[test]
    fn groups_sessions_from_the_same_project() {
        let r = counts_by_project(&[session("alpha", "main"), session("alpha", "bravo")]);
        assert_eq!(r.len(), 1);
        assert_eq!(r["alpha"], 2);
    }

    #[test]
    fn counts_independently_when_two_projects_share_a_worktree_name() {
        let r = counts_by_project(&[
            session("alpha", "main"),
            session("beta", "main"),
            session("beta", "bravo"),
        ]);
        assert_eq!(r.len(), 2);
        assert_eq!(r["alpha"], 1);
        assert_eq!(r["beta"], 2);
    }

    #[test]
    fn handles_a_single_session() {
        let r = counts_by_project(&[session("only", "main")]);
        assert_eq!(r.len(), 1);
        assert_eq!(r["only"], 1);
    }
}
