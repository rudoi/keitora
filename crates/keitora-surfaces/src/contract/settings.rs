//! The Settings contract: the drawer's forms and the dependency setup.

use super::*;

/// The settings snapshot names the active project and lists the registry in display
/// order, the active entry flagged; or `Unavailable` on a backend that doesn't serve it.
pub fn settings_follow_the_world(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let snap = match block_on(b.settings.get_settings()) {
        Ok(snap) => snap,
        Err(e) => return ok_or_unavailable::<()>("get_settings", Err(e)),
    };
    let cur = current_key(b).expect("the standard world has an active project");
    assert_eq!(snap.project.name, cur);
    assert_eq!(snap.user.active.as_deref(), Some(cur.as_str()));
    let listed: Vec<(String, bool)> = snap
        .user
        .projects
        .iter()
        .map(|p| (p.name.clone(), p.active))
        .collect();
    let want: Vec<(String, bool)> = keys(b)
        .into_iter()
        .map(|k| {
            let active = k == cur;
            (k, active)
        })
        .collect();
    assert_eq!(listed, want);
    let worktrees: Vec<String> = block_on(b.projects.worktrees())
        .unwrap()
        .worktrees
        .into_iter()
        .map(|w| w.name)
        .collect();
    assert_eq!(snap.project.worktrees, worktrees);
    assert!(snap.project.archive_days >= 1 && snap.project.log_retention_days >= 1);
}

/// Every settings write resolves on a fresh world, `Ok` or `Unavailable` (a backend that
/// doesn't serve them yet); a project save that resolves `Ok` is read back.
pub fn every_settings_write_resolves(make: Make) {
    use crate::providers::ByCli;
    use crate::settings::{ProjectProviderSave, ProjectSettingsSave, UserSettingsSave};
    let s = make(&World::standard());
    let b = &s.keitora;
    let project = ProjectSettingsSave {
        archive_days: 12,
        log_retention_days: 34,
        worktrees_dir: None,
        providers: ByCli::from_fn(|_| ProjectProviderSave::default()),
        diff_base: None,
    };
    let saved = block_on(b.settings.save_project_settings(project));
    ok_or_unavailable("save_project_settings", saved.clone());
    if saved.is_ok() {
        let snap = block_on(b.settings.get_settings()).unwrap();
        assert_eq!(
            (snap.project.archive_days, snap.project.log_retention_days),
            (12, 34)
        );
    }
    let user = UserSettingsSave {
        providers: ByCli::default(),
        default_cli: CliKind::Claude,
    };
    ok_or_unavailable(
        "save_user_settings",
        block_on(b.settings.save_user_settings(user)),
    );
    ok_or_unavailable(
        "set_skip_permissions",
        block_on(b.settings.set_skip_permissions(CliKind::Codex, true)),
    );
    ok_or_unavailable(
        "commit_settings_to_project",
        block_on(b.settings.commit_settings_to_project()),
    );
    ok_or_unavailable(
        "reveal_daemon_log",
        block_on(b.sessions.reveal_daemon_log()),
    );
}

/// The project form saves and reads back, and the rail is told; a day count under one is
/// refused.
pub fn the_project_form_saves_and_reads_back(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let mut rx = b.subscribe();
    let mut f = project_form(b);
    f.archive_days += 1;
    f.providers.codex.dispatch_steps = vec!["/review".into()];
    let want = f.archive_days;
    block_on(b.settings.save_project_settings(f)).unwrap();
    let p = block_on(b.settings.get_settings()).unwrap().project;
    assert_eq!(p.archive_days, want);
    assert_eq!(
        p.providers.codex.dispatch_steps,
        vec!["/review".to_string()]
    );
    assert!(drain(&mut rx)
        .iter()
        .any(|e| matches!(e, Event::ProjectChanged(_))));
    let mut f = project_form(b);
    f.archive_days = 0;
    invalid(
        "a zero archive",
        block_on(b.settings.save_project_settings(f)),
    );
}

/// The user form's default CLI and the skip-permissions switch read back.
pub fn the_user_form_and_skip_permissions_read_back(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let save = UserSettingsSave {
        providers: ByCli::default(),
        default_cli: CliKind::Codex,
    };
    block_on(b.settings.save_user_settings(save)).unwrap();
    block_on(b.settings.set_skip_permissions(CliKind::Codex, true)).unwrap();
    let u = block_on(b.settings.get_settings()).unwrap().user;
    assert_eq!(u.default_cli, CliKind::Codex);
    assert!(u.providers.codex.autonomy);
    assert!(!u.providers.antigravity.autonomy, "only that provider");
}

/// The deps section's reads answer: the snapshot, a doctor row for herdr, git and each
/// provider in that order, and a details report naming herdr.
pub fn the_deps_reads_answer(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    block_on(b.settings.deps_status()).unwrap();
    let tools: Vec<String> = block_on(b.settings.deps_doctor())
        .unwrap()
        .into_iter()
        .map(|r| r.tool)
        .collect();
    let mut want = vec!["herdr".to_string(), "git".to_string()];
    want.extend(CLI_KINDS.iter().map(|c| c.as_str().to_string()));
    assert_eq!(tools, want);
    let details = block_on(b.settings.deps_details()).unwrap();
    assert!(details.contains("herdr"), "{details}");
}

/// Claude is always available: its launch falls back to the bare `claude`.
pub fn claude_is_always_available(make: Make) {
    let s = make(&World::standard());
    assert!(*block_on(s.keitora.settings.available_providers())
        .unwrap()
        .get(CliKind::Claude));
}

/// A pin is saved, shown and told; clearing it does the same.
pub fn a_pin_is_saved_and_cleared(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let herdr = (s.herdr_fixture)();
    let mut rx = b.subscribe();
    let snap = block_on(b.settings.deps_set_herdr_bin(Some(herdr.clone()))).unwrap();
    assert_eq!(snap.pinned_bin.as_deref(), Some(herdr.as_str()));
    assert_eq!((s.saved)().herdr_bin.as_deref(), Some(herdr.as_str()));
    assert!(drain(&mut rx)
        .iter()
        .any(|e| matches!(e, Event::DepsStatus(d) if d.pinned_bin.as_deref() == Some(&herdr))));
    let snap = block_on(b.settings.deps_set_herdr_bin(None)).unwrap();
    assert_eq!(snap.pinned_bin, None);
    assert_eq!((s.saved)().herdr_bin, None);
}

/// A blank pin is refused, and nothing is saved.
pub fn a_blank_pin_is_refused(make: Make) {
    let s = make(&World::standard());
    invalid(
        "blank pin",
        block_on(s.keitora.settings.deps_set_herdr_bin(Some(String::new()))),
    );
    assert_eq!((s.saved)().herdr_bin, None);
}

/// An install runs to done: it reports progress and ends with a status whose run is done.
pub fn an_install_runs_to_done_and_tells(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let mut rx = b.subscribe();
    block_on(b.settings.deps_install(Some(DepsTier::Direct), false)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let run = loop {
        let run = block_on(b.settings.deps_status()).unwrap().run;
        if !matches!(run, DepsRunState::Running { .. }) {
            break run;
        }
        assert!(Instant::now() < deadline, "the install never finished");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        matches!(
            run,
            DepsRunState::Done {
                restart_pending: false,
                ..
            }
        ),
        "{run:?}"
    );
    // The run reads done as its last status leaves; wait for that status to arrive.
    let done =
        |e: &Event| matches!(e, Event::DepsStatus(d) if matches!(d.run, DepsRunState::Done { .. }));
    let mut events = drain(&mut rx);
    while !events.iter().any(done) {
        assert!(
            Instant::now() < deadline,
            "no done status was told: {events:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
        events.extend(drain(&mut rx));
    }
    assert!(events.iter().any(|e| matches!(e, Event::DepsProgress(_))));
}

/// The manual tier has nothing to install.
pub fn the_manual_tier_is_refused(make: Make) {
    let s = make(&World::standard());
    invalid(
        "manual install",
        block_on(
            s.keitora
                .settings
                .deps_install(Some(DepsTier::Manual), false),
        ),
    );
}

/// "Restart to finish" with no upgrade waiting on a restart is refused.
pub fn restart_to_finish_with_nothing_waiting_is_refused(make: Make) {
    let s = make(&World::standard());
    assert!(block_on(s.keitora.settings.deps_restart_to_finish()).is_err());
}

/// One `#[test]` per settings contract, over the subjects `$make` (`fn(&World) -> Subject`)
/// builds.
///
/// `fakes:` marks the cases that drive the world's fakes (an import, the update pane, the
/// drives a CLI binds, an installer): `#[cfg(any())]` leaves them out for a world built
/// without them.
#[macro_export]
macro_rules! settings_contract {
    ($make:expr $(, fakes: #[$fakes:meta])?) => {
        mod settings_contract {
            #[allow(unused_imports)]
            use super::*;
            use $crate::contract as c;

            fn make(world: &c::World) -> c::Subject {
                ($make)(world)
            }

            #[test]
            fn settings_follow_the_world() {
                c::settings::settings_follow_the_world(&make);
            }
            #[test]
            fn every_settings_write_resolves() {
                c::settings::every_settings_write_resolves(&make);
            }
            #[test]
            $(#[$fakes])?
            fn the_project_form_saves_and_reads_back() {
                c::settings::the_project_form_saves_and_reads_back(&make);
            }
            #[test]
            $(#[$fakes])?
            fn the_user_form_and_skip_permissions_read_back() {
                c::settings::the_user_form_and_skip_permissions_read_back(&make);
            }
            #[test]
            $(#[$fakes])?
            fn the_deps_reads_answer() {
                c::settings::the_deps_reads_answer(&make);
            }
            #[test]
            $(#[$fakes])?
            fn claude_is_always_available() {
                c::settings::claude_is_always_available(&make);
            }
            #[test]
            $(#[$fakes])?
            fn a_pin_is_saved_and_cleared() {
                c::settings::a_pin_is_saved_and_cleared(&make);
            }
            #[test]
            $(#[$fakes])?
            fn a_blank_pin_is_refused() {
                c::settings::a_blank_pin_is_refused(&make);
            }
            #[test]
            $(#[$fakes])?
            fn an_install_runs_to_done_and_tells() {
                c::settings::an_install_runs_to_done_and_tells(&make);
            }
            #[test]
            $(#[$fakes])?
            fn the_manual_tier_is_refused() {
                c::settings::the_manual_tier_is_refused(&make);
            }
            #[test]
            $(#[$fakes])?
            fn restart_to_finish_with_nothing_waiting_is_refused() {
                c::settings::restart_to_finish_with_nothing_waiting_is_refused(&make);
            }
        }
    };
}
