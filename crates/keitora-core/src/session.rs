//! A session's identity and the arithmetic its process stats share.

use std::fmt;

/// Canonical identity of a PTY session, `"project/worktree"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionKey {
    pub project: String,
    pub worktree: String,
}

impl SessionKey {
    /// Project half of the key reserved for Keitora's own utility pane.
    /// No project resolves to it (see [`keitora_tasks::unreserved_project_name`]).
    pub const RESERVED_PROJECT: &'static str = keitora_tasks::RESERVED_PROJECT_NAME;
    /// Worktree half of the key reserved for Keitora's own utility pane.
    pub const RESERVED_WORKTREE: &'static str = "agent-update";

    /// The reserved key of the pane that runs an agent CLI update.
    pub fn agent_update() -> Self {
        SessionKey {
            project: Self::RESERVED_PROJECT.to_string(),
            worktree: Self::RESERVED_WORKTREE.to_string(),
        }
    }

    /// Whether this is one of Keitora's reserved utility keys: any worktree of the
    /// reserved project, which no real project can be named. Reserved panes are kept
    /// out of recovery, session listings and the live set.
    pub fn is_reserved(&self) -> bool {
        self.project == Self::RESERVED_PROJECT
    }
}

impl fmt::Display for SessionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.project, self.worktree)
    }
}

/// Normalize a per-process CPU reading (sysinfo reports percent-of-one-core, which can
/// exceed 100 on multi-core work) to whole-machine percent by dividing across the logical
/// core count. `cores == 0` is treated as 1 (never divide by zero); the result is clamped
/// to `[0, 100]`, and a reading that isn't a number counts as 0.
pub(crate) fn normalize_cpu(per_core_percent: f32, cores: usize) -> f32 {
    let cores = cores.max(1) as f32;
    finite_or_zero(per_core_percent / cores).clamp(0.0, 100.0)
}

/// `v`, or 0 when it isn't a finite number (a CPU sampler can report NaN, which no wire
/// format carries).
pub fn finite_or_zero(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_key_display_is_project_slash_worktree() {
        let k = SessionKey {
            project: "proj".into(),
            worktree: "alpha".into(),
        };
        assert_eq!(k.to_string(), "proj/alpha");
    }

    #[test]
    fn the_agent_update_key_is_reserved() {
        assert!(SessionKey::agent_update().is_reserved());
    }

    #[test]
    fn normalize_cpu_divides_by_cores_and_clamps() {
        // 200% of one core across 4 cores = 50% of the machine.
        assert_eq!(normalize_cpu(200.0, 4), 50.0);
        // 0 cores is treated as 1 (never divide by zero).
        assert_eq!(normalize_cpu(30.0, 0), 30.0);
        // Over-100 (all cores pegged, rounding) clamps to 100.
        assert_eq!(normalize_cpu(800.0, 4), 100.0);
        // Idle stays 0.
        assert_eq!(normalize_cpu(0.0, 8), 0.0);
        // A reading that isn't a number counts as idle.
        assert_eq!(normalize_cpu(f32::NAN, 4), 0.0);
        assert_eq!(normalize_cpu(f32::INFINITY, 4), 0.0);
    }
}
