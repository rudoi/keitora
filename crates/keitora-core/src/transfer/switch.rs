//! The pure rules of switching a worktree's agent: which switches are refused, and
//! what a switch persists. A switch carries no conversation over.

use keitora_tasks::{CliKind, FieldIntent, ProviderIds};

use super::{is_transfer_pair, ResumeRecord};

/// Refusals that need no I/O, checked in order: the same provider, a transfer
/// pair (those use Transfer), then an unavailable target.
pub fn check_switch(
    current: CliKind,
    target: CliKind,
    target_available: bool,
) -> Result<(), String> {
    if target == current {
        return Err(format!(
            "this worktree already runs {}",
            current.spec().title
        ));
    }
    if is_transfer_pair(current, target) {
        return Err(format!(
            "switching between {} and {} isn't supported; use Transfer",
            current.spec().title,
            target.spec().title
        ));
    }
    if !target_available {
        return Err(format!("{} isn't installed", target.spec().title));
    }
    Ok(())
}

/// What a switch persists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchPlan {
    pub cli: CliKind,
    pub ids: ProviderIds,
    pub resume: ResumeRecord,
}

/// The persist plan for a switch to `target`: the target's stored id is
/// cleared (so a stale id from an earlier switch is never resumed), the
/// source's id is kept, and the resume-store row is cleared.
pub fn switch_plan(target: CliKind) -> SwitchPlan {
    SwitchPlan {
        cli: target,
        ids: ProviderIds::keep().with(target, FieldIntent::Clear),
        resume: ResumeRecord::Cleared,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_switch_refuses_same_cli() {
        assert_eq!(
            check_switch(CliKind::Claude, CliKind::Claude, true),
            Err("this worktree already runs Claude".to_string())
        );
    }

    #[test]
    fn check_switch_refuses_transfer_pairs() {
        assert_eq!(
            check_switch(CliKind::Claude, CliKind::Codex, true),
            Err("switching between Claude and Codex isn't supported; use Transfer".to_string())
        );
        assert_eq!(
            check_switch(CliKind::Codex, CliKind::Claude, true),
            Err("switching between Codex and Claude isn't supported; use Transfer".to_string())
        );
    }

    #[test]
    fn check_switch_refuses_unavailable_target() {
        assert_eq!(
            check_switch(CliKind::Claude, CliKind::Antigravity, false),
            Err("Antigravity isn't installed".to_string())
        );
    }

    #[test]
    fn check_switch_allows_the_four_switch_pairs() {
        for (from, to) in [
            (CliKind::Claude, CliKind::Antigravity),
            (CliKind::Codex, CliKind::Antigravity),
            (CliKind::Antigravity, CliKind::Claude),
            (CliKind::Antigravity, CliKind::Codex),
        ] {
            assert_eq!(check_switch(from, to, true), Ok(()), "{from:?} -> {to:?}");
        }
    }

    #[test]
    fn check_switch_checks_same_before_pair_before_availability() {
        assert_eq!(
            check_switch(CliKind::Claude, CliKind::Claude, false),
            Err("this worktree already runs Claude".to_string())
        );
        assert_eq!(
            check_switch(CliKind::Codex, CliKind::Claude, false),
            Err("switching between Codex and Claude isn't supported; use Transfer".to_string())
        );
    }

    #[test]
    fn switch_plan_clears_target_id_and_keeps_source() {
        let plan = switch_plan(CliKind::Antigravity);
        assert_eq!(plan.cli, CliKind::Antigravity);
        assert_eq!(plan.ids.antigravity, FieldIntent::Clear);
        assert_eq!(plan.ids.claude, FieldIntent::Keep);
        assert_eq!(plan.ids.codex, FieldIntent::Keep);
        assert_eq!(plan.resume, ResumeRecord::Cleared);

        let plan = switch_plan(CliKind::Claude);
        assert_eq!(plan.cli, CliKind::Claude);
        assert_eq!(plan.ids.claude, FieldIntent::Clear);
        assert_eq!(plan.ids.codex, FieldIntent::Keep);
        assert_eq!(plan.ids.antigravity, FieldIntent::Keep);
    }
}
