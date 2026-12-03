//! The task store's refusals as pure functions, so the store and the Demo refuse the same
//! things in the same words. Each returns the message only; the caller picks the error
//! kind (the SQL store a `Conflict`, the seam an `Invalid`).

/// Task `id`'s blockers, or `None` when nothing blocks it: `task #3 is blocked by: #1, #2`.
pub fn blocked_refusal(id: i64, blocked_by: &[i64]) -> Option<String> {
    if blocked_by.is_empty() {
        return None;
    }
    let list = blocked_by
        .iter()
        .map(|b| format!("#{b}"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!("task #{id} is blocked by: {list}"))
}

/// Why `actor` may not claim task `id` (in `status`, held by `assigned_to`, blocked by
/// `blocked_by`), in the store's order: held by someone else, blocked, finished.
pub fn claim_refusal(
    id: i64,
    status: &str,
    assigned_to: Option<&str>,
    blocked_by: &[i64],
    actor: &str,
) -> Option<String> {
    if let Some(owner) = assigned_to.filter(|o| *o != actor) {
        return Some(format!("task #{id} is already assigned to @{owner}"));
    }
    if let Some(why) = blocked_refusal(id, blocked_by) {
        return Some(why);
    }
    if status == "done" || status == "cancelled" {
        return Some(format!("task #{id} is already {status}"));
    }
    None
}

/// Why task `id` may not be reserved to `worktree` (a dispatch's assign), in the store's
/// order: held by another worktree, blocked, not `open`.
pub fn reserve_refusal(
    id: i64,
    status: &str,
    assigned_to: Option<&str>,
    blocked_by: &[i64],
    worktree: &str,
) -> Option<String> {
    if let Some(owner) = assigned_to.filter(|o| *o != worktree) {
        return Some(format!("task #{id} is already assigned to @{owner}"));
    }
    if let Some(why) = blocked_refusal(id, blocked_by) {
        return Some(why);
    }
    if status != "open" {
        return Some(format!("task #{id} is not open (it is {status})"));
    }
    None
}

/// Why task `id` in `status` may not be released: a done, cancelled or backlog task has
/// nothing to give back.
pub fn release_refusal(id: i64, status: &str) -> Option<String> {
    matches!(status, "done" | "cancelled" | "backlog")
        .then(|| format!("task #{id} cannot be released (it is {status})"))
}

/// Why `actor` may not mark task `id` done: only its owner may. (An already-done task is
/// no refusal; the caller answers it before asking.)
pub fn done_refusal(id: i64, assigned_to: Option<&str>, actor: &str) -> Option<String> {
    (assigned_to != Some(actor)).then(|| {
        let owner = assigned_to.unwrap_or("nobody");
        format!("task #{id} is not assigned to @{actor} (assigned to @{owner})")
    })
}

/// Why `actor` may not unclaim task `id`: only its owner may.
pub fn unclaim_refusal(id: i64, assigned_to: Option<&str>, actor: &str) -> Option<String> {
    (assigned_to != Some(actor)).then(|| format!("task #{id} is not assigned to @{actor}"))
}

/// The refusal of an update that changes nothing.
pub const NOTHING_TO_UPDATE: &str = "nothing to update";

/// Why an update is refused: an empty patch.
pub fn update_refusal(patch_is_empty: bool) -> Option<String> {
    patch_is_empty.then(|| NOTHING_TO_UPDATE.to_string())
}

/// Why task `id` may not be deleted: other tasks (`dependents`) still depend on it.
pub fn delete_refusal(id: i64, dependents: &[i64]) -> Option<String> {
    (!dependents.is_empty()).then(|| format!("task {id} is depended on by {dependents:?}"))
}

/// Why a dispatch left the task queued on `worktree` instead of sending it: the lane is
/// busy (or has no session to take it), or the user terminated it.
pub fn queued_reason(worktree: &str, terminated: bool) -> String {
    if terminated {
        format!("{worktree} is terminated — reserved")
    } else {
        format!("{worktree} busy — reserved")
    }
}

/// The refusal for a dispatch to `worktree` when the project configures `configured`:
/// a name outside a non-empty list is unknown; an empty list restricts nothing.
pub fn unknown_worktree_refusal(worktree: &str, configured: &[String]) -> Option<String> {
    (!configured.is_empty() && !configured.iter().any(|w| w == worktree)).then(|| {
        format!(
            "unknown worktree `{worktree}`; expected one of: {}",
            configured.join(", ")
        )
    })
}

/// The refusal of a drive of `driven` while `owner` drives it (a take-over needs force).
pub fn already_driven_refusal(driven: &str, owner: &str) -> String {
    format!("@{driven} is already driven by @{owner} (use --force to take over)")
}

/// A new worktree's name, or why it is refused: blank, a path separator, `..`, a leading `.`,
/// or a name the project already has. Does not trim.
pub fn validate_worktree_name(name: &str, existing: &[String]) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("worktree name must not be empty".to_string());
    }
    if name.contains('/') || name.contains('\\') || name.contains("..") || name.starts_with('.') {
        return Err(format!(
            "invalid worktree name {name:?}: must not contain '/', '\\', '..', or start with '.'"
        ));
    }
    if existing.iter().any(|w| w == name) {
        return Err(format!("worktree {name:?} is already configured"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken() -> Vec<String> {
        vec!["main".to_string()]
    }

    #[test]
    fn a_claim_by_another_actor_names_the_owner() {
        assert_eq!(
            claim_refusal(4, "active", Some("alpha"), &[], "bravo").as_deref(),
            Some("task #4 is already assigned to @alpha")
        );
        // The owner comes first, before a blocker.
        assert_eq!(
            claim_refusal(4, "open", Some("alpha"), &[1], "bravo").as_deref(),
            Some("task #4 is already assigned to @alpha")
        );
        // The owner's own claim, or a free task, goes ahead.
        assert_eq!(
            claim_refusal(4, "active", Some("alpha"), &[], "alpha"),
            None
        );
        assert_eq!(claim_refusal(4, "open", None, &[], "alpha"), None);
        for finished in ["done", "cancelled"] {
            assert_eq!(
                claim_refusal(4, finished, None, &[], "alpha"),
                Some(format!("task #4 is already {finished}"))
            );
        }
    }

    #[test]
    fn a_blocked_task_lists_its_blockers() {
        assert_eq!(blocked_refusal(21, &[]), None);
        assert_eq!(
            blocked_refusal(21, &[18]).as_deref(),
            Some("task #21 is blocked by: #18")
        );
        assert_eq!(
            claim_refusal(21, "open", None, &[3, 4], "alpha").as_deref(),
            Some("task #21 is blocked by: #3, #4")
        );
    }

    #[test]
    fn a_reserve_refuses_a_task_that_is_not_open() {
        for status in ["active", "backlog", "done", "cancelled"] {
            assert_eq!(
                reserve_refusal(7, status, None, &[], "alpha"),
                Some(format!("task #7 is not open (it is {status})"))
            );
        }
        assert_eq!(reserve_refusal(7, "open", None, &[], "alpha"), None);
        // Already reserved to the same worktree is no refusal.
        assert_eq!(
            reserve_refusal(7, "open", Some("alpha"), &[], "alpha"),
            None
        );
        assert_eq!(
            reserve_refusal(7, "open", Some("bravo"), &[], "alpha").as_deref(),
            Some("task #7 is already assigned to @bravo")
        );
        assert_eq!(
            reserve_refusal(7, "active", None, &[2], "alpha").as_deref(),
            Some("task #7 is blocked by: #2")
        );
    }

    #[test]
    fn a_release_refuses_done_cancelled_and_backlog() {
        for status in ["done", "cancelled", "backlog"] {
            assert_eq!(
                release_refusal(9, status),
                Some(format!("task #9 cannot be released (it is {status})"))
            );
        }
        for status in ["open", "active"] {
            assert_eq!(release_refusal(9, status), None, "{status}");
        }
    }

    #[test]
    fn a_done_by_a_non_owner_names_the_owner() {
        assert_eq!(
            done_refusal(5, Some("alpha"), "bravo").as_deref(),
            Some("task #5 is not assigned to @bravo (assigned to @alpha)")
        );
        assert_eq!(
            done_refusal(5, None, "bravo").as_deref(),
            Some("task #5 is not assigned to @bravo (assigned to @nobody)")
        );
        assert_eq!(done_refusal(5, Some("bravo"), "bravo"), None);
    }

    #[test]
    fn an_unclaim_by_a_non_owner_is_refused() {
        assert_eq!(
            unclaim_refusal(5, Some("alpha"), "bravo").as_deref(),
            Some("task #5 is not assigned to @bravo")
        );
        assert_eq!(
            unclaim_refusal(5, None, "bravo").as_deref(),
            Some("task #5 is not assigned to @bravo")
        );
        assert_eq!(unclaim_refusal(5, Some("bravo"), "bravo"), None);
    }

    #[test]
    fn an_empty_patch_is_refused() {
        assert_eq!(update_refusal(true).as_deref(), Some(NOTHING_TO_UPDATE));
        assert_eq!(NOTHING_TO_UPDATE, "nothing to update");
        assert_eq!(update_refusal(false), None);
    }

    #[test]
    fn a_depended_on_task_lists_its_dependents() {
        assert_eq!(
            delete_refusal(2, &[5, 6]).as_deref(),
            Some("task 2 is depended on by [5, 6]")
        );
        assert_eq!(delete_refusal(2, &[]), None);
    }

    #[test]
    fn a_busy_and_a_terminated_lane_read_differently() {
        assert_eq!(queued_reason("alpha", false), "alpha busy — reserved");
        assert_eq!(
            queued_reason("alpha", true),
            "alpha is terminated — reserved"
        );
    }

    #[test]
    fn an_unknown_worktree_lists_the_configured_ones() {
        let configured = ["main".to_string(), "alpha".to_string()];
        assert_eq!(unknown_worktree_refusal("alpha", &configured), None);
        assert_eq!(
            unknown_worktree_refusal("bravo", &configured).as_deref(),
            Some("unknown worktree `bravo`; expected one of: main, alpha")
        );
        // An empty list restricts nothing.
        assert_eq!(unknown_worktree_refusal("bravo", &[]), None);
    }

    #[test]
    fn a_drive_conflict_names_the_current_driver() {
        assert_eq!(
            already_driven_refusal("bravo", "alpha"),
            "@bravo is already driven by @alpha (use --force to take over)"
        );
    }

    #[test]
    fn a_blank_name_is_refused() {
        for blank in ["", "   ", "\t"] {
            assert_eq!(
                validate_worktree_name(blank, &taken()),
                Err("worktree name must not be empty".into()),
                "{blank:?}"
            );
        }
    }

    #[test]
    fn a_separator_or_dotted_name_is_refused() {
        for bad in ["a/b", "a\\b", "x..y", ".hidden"] {
            assert_eq!(
                validate_worktree_name(bad, &taken()),
                Err(format!(
                    "invalid worktree name {bad:?}: must not contain '/', '\\', '..', or start with '.'"
                )),
                "{bad}"
            );
        }
    }

    #[test]
    fn an_existing_name_is_refused() {
        assert_eq!(
            validate_worktree_name("main", &taken()),
            Err("worktree \"main\" is already configured".into())
        );
    }

    #[test]
    fn a_clean_name_is_accepted() {
        assert_eq!(validate_worktree_name("feature-2", &taken()), Ok(()));
        // Not trimmed: a padded name is checked as given and is not the taken one.
        assert_eq!(validate_worktree_name(" main ", &taken()), Ok(()));
    }
}
