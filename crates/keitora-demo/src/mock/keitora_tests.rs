//! The Demo's Surfaces through its handle, [`Demo::keitora`].

use futures::executor::block_on;
use keitora_surfaces::tasks::Priority;
use keitora_surfaces::Keitora;

use keitora_surfaces::{Projects as _, Sessions as _};

use super::*;
use keitora_surfaces::ManualTimer;

fn mock() -> Demo {
    Demo::named("normal", Arc::new(ManualTimer::new())).unwrap()
}

fn last(m: &Demo) -> Action {
    m.action_log().pop().expect("an action was logged").action
}

#[test]
fn a_cloned_handle_shares_one_event_stream() {
    let m = mock();
    let k = m.keitora();
    let clone: Keitora = k.clone();
    let mut first = k.subscribe();
    let mut second = clone.subscribe();
    block_on(clone.sessions.stop_all_sessions()).unwrap();
    let first: Vec<Event> = std::iter::from_fn(|| first.try_recv().ok()).collect();
    let second: Vec<Event> = std::iter::from_fn(|| second.try_recv().ok()).collect();
    assert!(
        first.contains(&Event::SessionsChanged),
        "the original handle's stream heard the clone's call: {first:?}"
    );
    assert_eq!(first, second, "both handles read the one stream");
    // And the clone acted on the same world.
    assert_eq!(last(&m), Action::StopAllSessions);
}

#[test]
fn each_surface_of_the_handle_acts_on_the_demo() {
    let m = mock();
    let k = m.keitora();
    let project = block_on(m.list_projects()).unwrap().remove(0);
    let worktree = project.worktrees[0].clone();

    // Sessions.
    block_on(k.sessions.recovery_resume_now()).unwrap();
    assert_eq!(last(&m), Action::RecoveryResumeNow);
    assert_eq!(
        block_on(k.sessions.sessions_list()).unwrap(),
        block_on(m.sessions_list()).unwrap()
    );

    // Projects.
    let _ = block_on(k.projects.migrate_legacy());
    assert_eq!(last(&m), Action::MigrateLegacy);
    assert_eq!(
        block_on(k.projects.list_projects()).unwrap(),
        block_on(m.list_projects()).unwrap()
    );

    // Tasks.
    let task = block_on(k.tasks.task_new("a title", "", Priority::Normal, vec![])).unwrap();
    assert!(matches!(last(&m), Action::TaskNew { title, .. } if title == "a title"));
    let board = block_on(k.tasks.board_snapshot()).unwrap();
    assert!(board.tasks.iter().any(|t| t.id == task.id));

    // Diff.
    block_on(k.diff.set_diff_base(&project.name, &worktree, None)).unwrap();
    assert_eq!(
        last(&m),
        Action::SetDiffBase {
            key: project.name.clone(),
            worktree: worktree.clone(),
            base: None,
        }
    );

    // Settings.
    block_on(k.settings.deps_recheck()).unwrap();
    assert_eq!(last(&m), Action::DepsRecheck);

    // AgentUpdates.
    block_on(k.agent_updates.agent_update_close()).unwrap();
    assert_eq!(last(&m), Action::AgentUpdateClose);

    // Perf.
    let lease = k.perf.perf_watch();
    assert_eq!(last(&m), Action::PerfWatch);
    drop(lease);
    assert_eq!(last(&m), Action::PerfRelease);

    // Updates: the mock's own simulation.
    let _ = block_on(k.updates.update_check());
    assert_eq!(last(&m), Action::UpdateCheck);
}
