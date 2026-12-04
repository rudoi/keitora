//! The Projects contract: the registry, its order and active entry, the worktrees and
//! the project setup dialogs, and every read of every Surface.

use super::*;

/// The projects list in display order, named by registry key, with resolved names and
/// the active one flagged.
pub fn lists_projects_in_order(make: Make) {
    let world = World::standard();
    let s = make(&world);
    let list = block_on(s.keitora.projects.list_projects()).unwrap();
    let got: Vec<(&str, &str, bool)> = list
        .iter()
        .map(|p| (p.name.as_str(), p.resolved_name.as_str(), p.active))
        .collect();
    let want: Vec<(&str, &str, bool)> = world
        .projects
        .iter()
        .map(|p| {
            let active = world.active.as_deref() == Some(p.key.as_str());
            (p.key.as_str(), p.resolved_name.as_str(), active)
        })
        .collect();
    assert_eq!(got, want);
    for p in &list {
        let names: Vec<&str> = world
            .project(&p.name)
            .worktrees
            .iter()
            .map(|w| w.name.as_str())
            .collect();
        assert_eq!(p.worktrees, names, "{}'s worktree names", p.name);
    }
}

/// `current_project` is the active entry, named by its registry key.
pub fn current_project_is_the_active_entry(make: Make) {
    let s = make(&World::standard());
    let cur = block_on(s.keitora.projects.current_project())
        .unwrap()
        .unwrap();
    assert_eq!(
        (cur.name.as_str(), cur.resolved_name.as_str()),
        ("proj", "proj-core")
    );
    assert!(cur.active);
}

/// The active project's worktrees, tagged with its resolved name, as the world has them.
pub fn worktrees_follow_the_world(make: Make) {
    let world = World::standard();
    let s = make(&world);
    let w = block_on(s.keitora.projects.worktrees()).unwrap();
    assert_eq!(w.project.as_deref(), Some("proj-core"));
    let got: Vec<(&str, WorktreeStatus, CliKind, bool)> = w
        .worktrees
        .iter()
        .map(|w| (w.name.as_str(), w.status, w.cli, w.terminated))
        .collect();
    let want: Vec<(&str, WorktreeStatus, CliKind, bool)> = world
        .project("proj")
        .worktrees
        .iter()
        .map(|w| (w.name.as_str(), w.status, CliKind::Claude, false))
        .collect();
    assert_eq!(got, want);
}

/// Every project's overview in display order: key, resolved name and worktrees.
pub fn overview_follows_the_world(make: Make) {
    let world = World::standard();
    let s = make(&world);
    let all = block_on(s.keitora.projects.projects_overview()).unwrap();
    let got: Vec<OverviewRow> = all
        .into_iter()
        .map(|o| {
            let wts = o
                .worktrees
                .into_iter()
                .map(|w| (w.name, w.status))
                .collect();
            (o.key, o.resolved_name, wts)
        })
        .collect();
    let want: Vec<OverviewRow> = world
        .projects
        .iter()
        .map(|p| {
            let wts = p
                .worktrees
                .iter()
                .map(|w| (w.name.clone(), w.status))
                .collect();
            (p.key.clone(), p.resolved_name.clone(), wts)
        })
        .collect();
    assert_eq!(got, want);
}

/// Switching projects changes `current_project` and tells the rail: the new summary,
/// then a worktree re-read (other events may come between or after).
pub fn set_active_switches_and_tells(make: Make) {
    let s = make(&World::standard());
    let mut rx = s.keitora.subscribe();
    block_on(s.keitora.projects.set_active_project("other-proj")).unwrap();
    assert_eq!(current_key(&s.keitora).as_deref(), Some("other-proj"));
    let w = block_on(s.keitora.projects.worktrees()).unwrap();
    assert_eq!(w.project.as_deref(), Some("other-proj"));
    let ev = drain(&mut rx);
    let changed = find(
        &ev,
        0,
        |e| matches!(e, Event::ProjectChanged(Some(p)) if p.name == "other-proj" && p.active),
    )
    .unwrap_or_else(|| panic!("no ProjectChanged for the new project: {ev:?}"));
    assert!(
        find(&ev, changed, |e| *e == Event::WorktreesChanged).is_some(),
        "no WorktreesChanged after the switch: {ev:?}"
    );
}

/// Switching to a key that isn't registered is `NotFound` and changes nothing.
pub fn set_active_refuses_an_unknown_key(make: Make) {
    let s = make(&World::standard());
    let mut rx = s.keitora.subscribe();
    let err = block_on(s.keitora.projects.set_active_project("gone")).unwrap_err();
    assert!(matches!(err, BackendError::NotFound(_)), "{err:?}");
    assert_eq!(current_key(&s.keitora).as_deref(), Some("proj"));
    assert_eq!(drain_told(&mut rx), []);
}

/// A new display order (a permutation) persists and is announced with the order.
pub fn reorder_persists_a_permutation(make: Make) {
    let world = World::standard();
    let s = make(&world);
    let mut rx = s.keitora.subscribe();
    let order: Vec<String> = ["shared-tools", "proj", "other-proj"]
        .map(String::from)
        .to_vec();
    block_on(s.keitora.projects.reorder_projects(&order)).unwrap();
    assert_eq!(keys(&s.keitora), order);
    let ev = drain(&mut rx);
    assert!(
        ev.contains(&Event::ProjectsReordered(order.clone())),
        "no ProjectsReordered: {ev:?}"
    );
}

/// An order that isn't a permutation of the projects is `Invalid` and changes nothing.
pub fn reorder_refuses_a_non_permutation(make: Make) {
    let world = World::standard();
    let s = make(&world);
    let mut rx = s.keitora.subscribe();
    for bad in [
        vec!["proj", "other-proj"],
        vec!["proj", "other-proj", "shared-tools", "gone"],
        vec!["proj", "proj", "other-proj"],
    ] {
        let order: Vec<String> = bad.into_iter().map(String::from).collect();
        let err = block_on(s.keitora.projects.reorder_projects(&order)).unwrap_err();
        let want = crate::rules::reorder_refusal(&order, &world.keys()).unwrap();
        assert_eq!(err, BackendError::Invalid(want), "{order:?}");
    }
    assert_eq!(keys(&s.keitora), world.keys());
    assert_eq!(drain_told(&mut rx), []);
}

/// Removing a project that isn't active drops it and announces the new list.
pub fn remove_drops_a_project(make: Make) {
    let s = make(&World::standard());
    let mut rx = s.keitora.subscribe();
    block_on(s.keitora.projects.remove_project("shared-tools")).unwrap();
    assert_eq!(keys(&s.keitora), ["proj", "other-proj"]);
    assert_eq!(current_key(&s.keitora).as_deref(), Some("proj"));
    let ev = drain(&mut rx);
    assert!(
        ev.contains(&Event::ProjectsReordered(vec![
            "proj".into(),
            "other-proj".into()
        ])),
        "{ev:?}"
    );
    assert!(
        !ev.iter().any(|e| matches!(e, Event::ProjectChanged(_))),
        "{ev:?}"
    );
}

/// Removing the active project leaves none active, and says so.
pub fn remove_of_the_active_project_clears_it(make: Make) {
    let s = make(&World::standard());
    let mut rx = s.keitora.subscribe();
    block_on(s.keitora.projects.remove_project("proj")).unwrap();
    assert_eq!(keys(&s.keitora), ["other-proj", "shared-tools"]);
    assert_eq!(current_key(&s.keitora), None);
    let w = block_on(s.keitora.projects.worktrees()).unwrap();
    assert_eq!((w.project, w.worktrees.len()), (None, 0));
    let ev = drain(&mut rx);
    assert!(ev.contains(&Event::ProjectChanged(None)), "{ev:?}");
    assert!(ev.contains(&Event::WorktreesChanged), "{ev:?}");
    assert!(ev.contains(&Event::SessionsChanged), "{ev:?}");
    assert!(
        ev.contains(&Event::ProjectsReordered(vec![
            "other-proj".into(),
            "shared-tools".into()
        ])),
        "{ev:?}"
    );
}

/// Removing a key that isn't registered is `NotFound`.
pub fn remove_refuses_an_unknown_key(make: Make) {
    let s = make(&World::standard());
    let err = block_on(s.keitora.projects.remove_project("gone")).unwrap_err();
    assert!(matches!(err, BackendError::NotFound(_)), "{err:?}");
    assert_eq!(keys(&s.keitora).len(), 3);
}

/// With no active project (or an active key naming no project), nothing is flagged,
/// there's no current project, and the worktree list is empty and untagged.
pub fn no_active_project(make: Make) {
    for active in [None, Some("gone")] {
        let s = make(&World::standard().with_active(active));
        let list = block_on(s.keitora.projects.list_projects()).unwrap();
        assert!(list.iter().all(|p| !p.active), "{active:?}");
        assert_eq!(current_key(&s.keitora), None, "{active:?}");
        let w = block_on(s.keitora.projects.worktrees()).unwrap();
        assert_eq!((w.project, w.worktrees.len()), (None, 0), "{active:?}");
        assert_eq!(
            block_on(s.keitora.projects.projects_overview())
                .unwrap()
                .len(),
            3
        );
    }
}

/// Every other read resolves: an answer, or `Unavailable` for a surface the backend
/// doesn't serve yet. Never another error, never a hang.
pub fn every_read_resolves(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    ok_or_unavailable("sessions_list", block_on(b.sessions.sessions_list()));
    ok_or_unavailable(
        "worktree_activity",
        block_on(b.sessions.worktree_activity()),
    );
    ok_or_unavailable("daemon_status", block_on(b.sessions.daemon_status()));
    ok_or_unavailable("daemon_stats", block_on(b.sessions.daemon_stats()));
    ok_or_unavailable("daemon_recovery", block_on(b.sessions.daemon_recovery()));
    ok_or_unavailable(
        "daemon_list_sessions",
        block_on(b.sessions.daemon_list_sessions()),
    );
    ok_or_unavailable("health_list", block_on(b.settings.health_list()));
    ok_or_unavailable("drives_list", block_on(b.sessions.drives_list("proj-core")));
    ok_or_unavailable("deps_status", block_on(b.settings.deps_status()));
    ok_or_unavailable("deps_doctor", block_on(b.settings.deps_doctor()));
    ok_or_unavailable("deps_details", block_on(b.settings.deps_details()));
    ok_or_unavailable(
        "agent_updates_status",
        block_on(b.agent_updates.agent_updates_status()),
    );
    ok_or_unavailable(
        "available_providers",
        block_on(b.settings.available_providers()),
    );
    ok_or_unavailable("active_tasks", block_on(b.tasks.active_tasks()));
    ok_or_unavailable("board_snapshot", block_on(b.tasks.board_snapshot()));
    // The diff surface, keyed on the registry key.
    let (key, wt) = ("proj", "alpha");
    ok_or_unavailable("diff_summary", block_on(b.diff.diff_summary(key, wt, true)));
    ok_or_unavailable(
        "diff_committed",
        block_on(b.diff.diff_committed(key, wt, true)),
    );
    ok_or_unavailable("diff_revision", block_on(b.diff.diff_revision(key, wt)));
    ok_or_unavailable("diff_base", block_on(b.diff.diff_base(key, wt)));
    let query = crate::diff::FileDiffQuery {
        path: "src/lib.rs".into(),
        old_path: None,
        ignore_ws: true,
        untracked: false,
    };
    ok_or_unavailable("file_diff", block_on(b.diff.file_diff(key, wt, &query)));
    // A watch guard is taken and released synchronously, whatever the backend.
    drop(b.diff.diff_watch(key, wt));
    // The add-project and worktree dialogs' reads.
    ok_or_unavailable("detect_legacy", block_on(b.projects.detect_legacy()));
    let root = block_on(b.projects.current_project())
        .unwrap()
        .unwrap()
        .root;
    ok_or_unavailable(
        "discover_worktrees",
        block_on(b.projects.discover_worktrees(&root)),
    );
    // The inspector's read: the standard world has no task store.
    ok_or_unavailable("task_get", block_on(b.tasks.task_get(1)));
    // The settings drawer's read.
    ok_or_unavailable("get_settings", block_on(b.settings.get_settings()));
}

/// The add-project and worktree dialogs' actions resolve on a fresh world, `Ok` or
/// `Unavailable` (a backend that doesn't serve them yet).
pub fn every_project_setup_action_resolves(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let cur = block_on(b.projects.current_project()).unwrap().unwrap();
    let entries: Vec<crate::WorktreeEntry> = block_on(b.projects.worktrees())
        .unwrap()
        .worktrees
        .into_iter()
        .map(|w| crate::WorktreeEntry {
            name: w.name,
            path: w.path,
        })
        .collect();
    // Re-onboarding the active project's own root just keeps it active.
    ok_or_unavailable(
        "onboard_project",
        block_on(b.projects.onboard_project(&cur.root)),
    );
    ok_or_unavailable("migrate_legacy", block_on(b.projects.migrate_legacy()));
    ok_or_unavailable(
        "set_worktrees",
        block_on(b.projects.set_worktrees(&cur.name, entries)),
    );
    ok_or_unavailable(
        "create_worktree",
        block_on(b.projects.create_worktree(&cur.name, "delta")),
    );
}

/// One `#[test]` per projects contract, over the subjects `$make` (`fn(&World) -> Subject`)
/// builds.
#[macro_export]
macro_rules! projects_contract {
    ($make:expr) => {
        mod projects_contract {
            #[allow(unused_imports)]
            use super::*;
            use $crate::contract as c;

            fn make(world: &c::World) -> c::Subject {
                ($make)(world)
            }

            #[test]
            fn lists_projects_in_order() {
                c::projects::lists_projects_in_order(&make);
            }
            #[test]
            fn current_project_is_the_active_entry() {
                c::projects::current_project_is_the_active_entry(&make);
            }
            #[test]
            fn worktrees_follow_the_world() {
                c::projects::worktrees_follow_the_world(&make);
            }
            #[test]
            fn overview_follows_the_world() {
                c::projects::overview_follows_the_world(&make);
            }
            #[test]
            fn set_active_switches_and_tells() {
                c::projects::set_active_switches_and_tells(&make);
            }
            #[test]
            fn set_active_refuses_an_unknown_key() {
                c::projects::set_active_refuses_an_unknown_key(&make);
            }
            #[test]
            fn reorder_persists_a_permutation() {
                c::projects::reorder_persists_a_permutation(&make);
            }
            #[test]
            fn reorder_refuses_a_non_permutation() {
                c::projects::reorder_refuses_a_non_permutation(&make);
            }
            #[test]
            fn remove_drops_a_project() {
                c::projects::remove_drops_a_project(&make);
            }
            #[test]
            fn remove_of_the_active_project_clears_it() {
                c::projects::remove_of_the_active_project_clears_it(&make);
            }
            #[test]
            fn remove_refuses_an_unknown_key() {
                c::projects::remove_refuses_an_unknown_key(&make);
            }
            #[test]
            fn no_active_project() {
                c::projects::no_active_project(&make);
            }
            #[test]
            fn every_read_resolves() {
                c::projects::every_read_resolves(&make);
            }
            #[test]
            fn every_project_setup_action_resolves() {
                c::projects::every_project_setup_action_resolves(&make);
            }
        }
    };
}
