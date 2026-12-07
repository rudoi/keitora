//! The mock's settings calls: the snapshot follows the active project, saves apply and are
//! recorded, the events they emit, and Settings' Stop daemon.

use futures::executor::block_on;
use keitora_surfaces::diff::DiffBase;
use keitora_surfaces::settings::{ProjectSettingsSave, UserSettingsSave};

use keitora_surfaces::{
    AgentUpdates as _, EventReceiver, Events as _, Projects as _, Sessions as _, Settings as _,
};

use super::*;
use keitora_surfaces::ManualTimer;

fn mock(name: &str) -> Demo {
    Demo::named(name, Arc::new(ManualTimer::new())).unwrap()
}

fn drain(rx: &mut EventReceiver) -> Vec<Event> {
    let mut out = Vec::new();
    while let Ok(e) = rx.try_recv() {
        out.push(e);
    }
    out
}

fn last_action(m: &Demo) -> Option<Action> {
    m.action_log().last().map(|l| l.action.clone())
}

/// The project form as the snapshot seeds it, with `edit` applied.
fn project_save(m: &Demo, edit: impl FnOnce(&mut ProjectSettingsSave)) -> ProjectSettingsSave {
    let mut save = block_on(m.get_settings()).unwrap().project.to_save();
    edit(&mut save);
    save
}

#[test]
fn the_snapshot_serves_the_active_project_and_the_registry() {
    let m = mock("normal");
    let s = block_on(m.get_settings()).unwrap();
    assert_eq!(s.project.name, "my-game");
    assert!(s.project.has_committed_file);
    assert_eq!(s.project.worktrees, ["main", "alpha", "bravo", "charlie"]);
    assert_eq!(
        s.project.providers.claude.dispatch_steps,
        ["/clear", "/workflow #{task_number}"]
    );
    assert_eq!(s.project.diff_base, None);
    assert_eq!(s.user.active.as_deref(), Some("my-game"));
    let projects: Vec<(&str, bool)> = s
        .user
        .projects
        .iter()
        .map(|p| (p.name.as_str(), p.active))
        .collect();
    assert_eq!(
        projects,
        [
            ("my-game", true),
            ("shared-tools", false),
            ("proj", false),
            ("other-proj", false)
        ]
    );
    assert_eq!(s.user.available, block_on(m.available_providers()).unwrap());
    assert_eq!(s.user.default_cli, CliKind::Claude);
    assert_eq!(s.user.agent_update_check_hours, 6);
}

#[test]
fn the_snapshot_follows_a_project_switch() {
    let m = mock("normal");
    block_on(m.set_active_project("proj")).unwrap();
    let s = block_on(m.get_settings()).unwrap();
    assert_eq!(s.project.name, "proj");
    assert!(!s.project.has_committed_file);
    assert!(s.project.providers.claude.dispatch_steps.is_empty());
    assert_eq!(s.user.active.as_deref(), Some("proj"));
}

#[test]
fn the_snapshot_is_not_found_without_an_active_project() {
    let world = keitora_surfaces::World::standard().with_active(None);
    let m = Demo::new(
        crate::Scenario::from_world(&world),
        Arc::new(ManualTimer::new()),
    );
    let err = block_on(m.get_settings()).unwrap_err();
    assert!(matches!(err, BackendError::NotFound(_)), "{err:?}");
}

/// A test can hold the reads (delivered in order on release) and fail the next one; every
/// read is counted.
#[test]
fn settings_reads_can_be_held_and_failed() {
    let m = mock("normal");
    m.fail_next_settings_read();
    let err = block_on(m.get_settings()).unwrap_err();
    assert!(matches!(err, BackendError::Failed(_)), "{err:?}");
    assert!(block_on(m.get_settings()).is_ok(), "one failure per arm");
    m.hold_settings_reads();
    let mut held = m.get_settings();
    let waker = futures::task::noop_waker();
    let mut ctx = std::task::Context::from_waker(&waker);
    assert!(held.as_mut().poll(&mut ctx).is_pending());
    m.release_settings_reads();
    assert!(block_on(held).is_ok());
    assert_eq!(m.settings_reads(), 3);
}

#[test]
fn a_project_save_applies_records_and_tells_the_project_changed() {
    let m = mock("normal");
    let mut rx = m.subscribe();
    let save = project_save(&m, |s| {
        s.archive_days = 7;
        s.worktrees_dir = Some("D:/scratch/wt".into());
        s.providers.codex.path = Some("/p/codex".into());
    });
    block_on(m.save_project_settings(save.clone())).unwrap();
    assert_eq!(last_action(&m), Some(Action::SaveProjectSettings { save }));
    let p = block_on(m.get_settings()).unwrap().project;
    assert_eq!(p.archive_days, 7);
    assert_eq!(p.worktrees_dir.as_deref(), Some("D:/scratch/wt"));
    assert_eq!(p.providers.codex.path.as_deref(), Some("/p/codex"));
    let ev = drain(&mut rx);
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::ProjectChanged(Some(p)) if p.name == "my-game")));
    assert!(!ev
        .iter()
        .any(|e| matches!(e, Event::DiffBaseChanged { .. })));
}

#[test]
fn a_project_save_that_moves_the_diff_base_tells_the_diff_view() {
    let m = mock("normal");
    let mut rx = m.subscribe();
    let base = DiffBase::ForkPoint {
        parent: "develop".into(),
    };
    block_on(m.save_project_settings(project_save(&m, |s| s.diff_base = Some(base.clone()))))
        .unwrap();
    assert_eq!(
        block_on(m.get_settings()).unwrap().project.diff_base,
        Some(base.clone())
    );
    let ev = drain(&mut rx);
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(e, Event::DiffBaseChanged { key } if key == "my-game"))
            .count(),
        1
    );
    // Saving the same base again moves nothing.
    block_on(m.save_project_settings(project_save(&m, |_| {}))).unwrap();
    assert!(!drain(&mut rx)
        .iter()
        .any(|e| matches!(e, Event::DiffBaseChanged { .. })));
}

#[test]
fn a_project_save_refuses_days_under_one_and_changes_nothing() {
    let m = mock("normal");
    let mut rx = m.subscribe();
    let err = block_on(m.save_project_settings(project_save(&m, |s| s.log_retention_days = 0)))
        .unwrap_err();
    assert!(matches!(err, BackendError::Invalid(_)), "{err:?}");
    assert_eq!(
        block_on(m.get_settings())
            .unwrap()
            .project
            .log_retention_days,
        90
    );
    assert!(drain(&mut rx).is_empty());
}

#[test]
fn an_injected_failure_leaves_the_project_settings() {
    let m = mock("normal");
    m.fail_next(ActionKind::SaveProjectSettings);
    assert!(block_on(m.save_project_settings(project_save(&m, |s| s.archive_days = 2))).is_err());
    assert_eq!(block_on(m.get_settings()).unwrap().project.archive_days, 30);
}

#[test]
fn a_user_save_applies_and_keeps_autonomy() {
    let m = mock("normal");
    block_on(m.set_skip_permissions(CliKind::Codex, true)).unwrap();
    assert_eq!(
        last_action(&m),
        Some(Action::SetSkipPermissions {
            cli: CliKind::Codex,
            enabled: true
        })
    );
    let mut rx = m.subscribe();
    let save = UserSettingsSave {
        providers: ByCli {
            claude: None,
            codex: Some("/u/codex".into()),
            antigravity: None,
        },
        default_cli: CliKind::Codex,
    };
    block_on(m.save_user_settings(save.clone())).unwrap();
    assert_eq!(last_action(&m), Some(Action::SaveUserSettings { save }));
    let u = block_on(m.get_settings()).unwrap().user;
    assert_eq!(u.providers.codex.path.as_deref(), Some("/u/codex"));
    assert!(u.providers.codex.autonomy);
    assert_eq!(u.default_cli, CliKind::Codex);
    assert!(drain(&mut rx)
        .iter()
        .any(|e| matches!(e, Event::ProjectChanged(_))));
}

#[test]
fn set_skip_permissions_persists_without_an_event() {
    let m = mock("normal");
    let mut rx = m.subscribe();
    block_on(m.set_skip_permissions(CliKind::Claude, true)).unwrap();
    assert!(
        block_on(m.get_settings())
            .unwrap()
            .user
            .providers
            .claude
            .autonomy
    );
    assert!(drain(&mut rx).is_empty());
}

#[test]
fn commit_writes_the_project_file_and_tells() {
    let m = mock("normal");
    block_on(m.set_active_project("proj")).unwrap();
    let mut rx = m.subscribe();
    block_on(m.commit_settings_to_project()).unwrap();
    assert_eq!(last_action(&m), Some(Action::CommitSettingsToProject));
    assert!(
        block_on(m.get_settings())
            .unwrap()
            .project
            .has_committed_file
    );
    assert!(drain(&mut rx)
        .iter()
        .any(|e| matches!(e, Event::ProjectChanged(Some(p)) if p.name == "proj")));
}

#[test]
fn settings_are_per_project() {
    let m = mock("normal");
    block_on(m.save_project_settings(project_save(&m, |s| s.archive_days = 3))).unwrap();
    block_on(m.set_active_project("proj")).unwrap();
    assert_eq!(block_on(m.get_settings()).unwrap().project.archive_days, 30);
    block_on(m.set_active_project("my-game")).unwrap();
    assert_eq!(block_on(m.get_settings()).unwrap().project.archive_days, 3);
}

#[test]
fn reveal_daemon_log_is_recorded() {
    let m = mock("normal");
    block_on(m.reveal_daemon_log()).unwrap();
    assert_eq!(last_action(&m), Some(Action::RevealDaemonLog));
}

#[test]
fn the_snapshot_reads_the_agent_check_interval_as_last_set() {
    let m = mock("normal");
    block_on(m.set_agent_update_check_hours(12)).unwrap();
    assert_eq!(
        block_on(m.get_settings())
            .unwrap()
            .user
            .agent_update_check_hours,
        12
    );
}
