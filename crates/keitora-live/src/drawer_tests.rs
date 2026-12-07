use keitora_surfaces::{Events as _, Projects as _, Settings as _};
use std::path::{Path, PathBuf};

use futures::executor::block_on;
use keitora_surfaces::diff::DiffBase;
use keitora_surfaces::providers::ByCli;
use keitora_surfaces::settings::{ProjectSettingsSave, UserSettingsSave};
use keitora_surfaces::CliKind;
use keitora_surfaces::{BackendError, Event};
use keitora_tasks::UserConfig;

use keitora_surfaces::contract::World;
use keitora_test_home::TestHome;

use crate::real::tests::test_backend;
use crate::real::Live;
use crate::setup::tests::{on_home_backend, test_home};

fn registry(th: &TestHome) -> UserConfig {
    UserConfig::load_from(&th.registry()).unwrap()
}

fn raw(th: &TestHome) -> String {
    std::fs::read_to_string(th.registry()).unwrap()
}

/// The drawer's project form, as it last read it.
fn form(b: &Live) -> ProjectSettingsSave {
    block_on(b.get_settings()).unwrap().project.to_save()
}

fn events(rx: &mut keitora_surfaces::EventReceiver) -> Vec<Event> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

// ---- reads -----------------------------------------------------------------------------

#[test]
fn a_test_home_reads_its_active_project_by_its_registry_key() {
    let (_tmp, sb) = test_home();
    let b = on_home_backend(&sb);
    let reg = UserConfig::load_from(&sb.registry()).unwrap();
    let key = reg.active.clone().unwrap();
    let s = block_on(b.get_settings()).unwrap();
    assert_eq!(s.project.name, key);
    assert_eq!(s.user.active.as_deref(), Some(key.as_str()));
    assert!(
        s.project.has_committed_file,
        "a sandbox project has its file"
    );
    assert!(s.user.projects.iter().any(|p| p.name == key && p.active));
    assert!(s.user.available.claude, "claude is always available");
}

#[test]
fn the_snapshot_names_the_project_by_its_key_not_its_file_s_name() {
    let root = Path::new("/x/proj");
    let mut config = keitora_tasks::ProjectConfig::scaffold(root);
    config.project.name = "named-in-file".into();
    config.tasks.archive_days = 9;
    config.claude.path = Some("/usr/bin/claude".into());
    config.project.diff_base = Some(keitora_tasks::DiffBase::Upstream);
    let mut user = UserConfig::default();
    user.codex.autonomy = Some(true);
    user.default_cli = Some(keitora_tasks::CliKind::Codex);
    let available = [(keitora_tasks::CliKind::Claude, true)]
        .into_iter()
        .collect();
    let s = super::snapshot("registry-key", &config, &user, &available).unwrap();
    assert_eq!(s.project.name, "registry-key");
    assert_eq!(s.project.archive_days, 9);
    assert_eq!(
        s.project.providers.claude.path.as_deref(),
        Some("/usr/bin/claude")
    );
    assert_eq!(s.project.diff_base, Some(DiffBase::Upstream));
    assert!(s.user.providers.codex.autonomy);
    assert_eq!(s.user.default_cli, CliKind::Codex);
    assert!(s.user.available.claude && !s.user.available.codex);
}

// ---- writes ----------------------------------------------------------------------------

#[test]
fn a_project_save_reads_back_and_tells_the_rail_and_the_diff_view() {
    let (_th, b) = test_backend(&World::standard(), None);
    let mut rx = b.subscribe();
    let mut f = form(&b);
    f.archive_days = 7;
    f.providers.claude.dispatch_steps = vec!["/clear".into()];
    f.diff_base = Some(DiffBase::Upstream);
    block_on(b.save_project_settings(f)).unwrap();
    let p = block_on(b.get_settings()).unwrap().project;
    assert_eq!(p.archive_days, 7);
    assert_eq!(
        p.providers.claude.dispatch_steps,
        vec!["/clear".to_string()]
    );
    assert_eq!(p.diff_base, Some(DiffBase::Upstream));
    let told = events(&mut rx);
    assert!(
        told.iter()
            .any(|e| matches!(e, Event::ProjectChanged(Some(_)))),
        "{told:?}"
    );
    assert!(
        told.contains(&Event::DiffBaseChanged {
            key: p.name.clone()
        }),
        "{told:?}"
    );
    // The same form again changes no base: no diff event.
    let mut rx = b.subscribe();
    block_on(b.save_project_settings(form(&b))).unwrap();
    let told = events(&mut rx);
    assert!(
        !told
            .iter()
            .any(|e| matches!(e, Event::DiffBaseChanged { .. })),
        "{told:?}"
    );
}

#[test]
fn a_save_below_a_day_floor_is_refused_with_nothing_written() {
    let (th, b) = test_backend(&World::standard(), None);
    let before = raw(&th);
    let mut f = form(&b);
    f.archive_days = 0;
    assert!(matches!(
        block_on(b.save_project_settings(f)),
        Err(BackendError::Invalid(_))
    ));
    assert_eq!(raw(&th), before);
}

#[test]
fn a_user_save_and_skip_permissions_reach_the_registry() {
    let (th, b) = test_backend(&World::standard(), None);
    let mut rx = b.subscribe();
    let claude = th.bin().join("claude.exe");
    let save = UserSettingsSave {
        providers: ByCli::from_fn(|cli| {
            (cli == CliKind::Claude).then(|| claude.to_string_lossy().into_owned())
        }),
        default_cli: CliKind::Codex,
    };
    block_on(b.save_user_settings(save)).unwrap();
    assert!(events(&mut rx)
        .iter()
        .any(|e| matches!(e, Event::ProjectChanged(_))));
    block_on(b.set_skip_permissions(CliKind::Codex, true)).unwrap();
    let reg = registry(&th);
    assert_eq!(reg.claude.path.as_deref(), Some(&*claude.to_string_lossy()));
    assert_eq!(reg.default_cli, Some(keitora_tasks::CliKind::Codex));
    assert_eq!(reg.codex.autonomy, Some(true));
    let u = block_on(b.get_settings()).unwrap().user;
    assert_eq!(u.default_cli, CliKind::Codex);
    assert!(u.providers.codex.autonomy);
}

#[test]
fn a_commit_rewrites_its_file_and_keeps_its_comments() {
    let (th, b) = test_backend(&World::standard(), None);
    let root = block_on(b.get_settings()).unwrap().project.root;
    let file = Path::new(&root).join("keitora.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("# kept\n{text}")).unwrap();
    let mut f = form(&b);
    f.archive_days = 5;
    block_on(b.save_project_settings(f)).unwrap();
    block_on(b.commit_settings_to_project()).unwrap();
    let after = std::fs::read_to_string(&file).unwrap();
    assert!(after.starts_with("# kept\n"), "{after}");
    let back = keitora_tasks::ProjectConfig::load(Path::new(&root), &th.path_roots()).unwrap();
    assert_eq!(back.tasks.archive_days, 5, "the effective value, committed");
}

/// A save changes the shown project's settings, the registry's `active` one, and tells the
/// rail of that project.
#[test]
fn a_save_changes_the_shown_projects_settings_and_tells_the_rail() {
    let (th, b) = test_backend(&World::standard(), None);
    let reg = registry(&th);
    let shown = reg.active.clone().unwrap();
    let other = reg
        .projects
        .keys()
        .find(|k| **k != shown)
        .cloned()
        .expect("the standard world has two projects");
    block_on(b.set_active_project(&other)).unwrap();
    let mut rx = b.subscribe();
    let mut f = form(&b);
    assert_eq!(block_on(b.get_settings()).unwrap().project.name, other);
    f.log_retention_days = 11;
    block_on(b.save_project_settings(f)).unwrap();
    let reg = registry(&th);
    assert_eq!(reg.active.as_deref(), Some(other.as_str()));
    assert_eq!(reg.projects[&other].log_retention_days, Some(11));
    let named: Vec<String> = events(&mut rx)
        .into_iter()
        .filter_map(|e| match e {
            Event::ProjectChanged(Some(p)) => Some(p.name),
            _ => None,
        })
        .collect();
    assert_eq!(named, vec![other]);
}

#[test]
fn a_registry_this_build_would_lose_a_key_of_is_never_written() {
    let (th, b) = test_backend(&World::standard(), None);
    let path = th.registry();
    let text = format!("future_setting = true\n{}", raw(&th));
    std::fs::write(&path, &text).unwrap();
    let e = block_on(b.set_skip_permissions(CliKind::Claude, true)).unwrap_err();
    assert!(
        matches!(e, BackendError::Unavailable(ref m) if m.contains("future_setting")),
        "{e:?}"
    );
    assert_eq!(raw(&th), text);
}

#[test]
fn a_commit_creates_a_shareable_file_for_a_project_without_one() {
    let _env = keitora_tasks::test_env::EnvOverride::isolated();
    let (th, b) = test_backend(&World::standard(), None);
    let root = block_on(b.get_settings()).unwrap().project.root;
    let file = Path::new(&root).join("keitora.toml");
    std::fs::remove_file(&file).unwrap();
    block_on(b.commit_settings_to_project()).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("~/.keitora/"),
        "the scaffold's own task DB: {text}"
    );
    assert!(
        keitora_tasks::ProjectConfig::load(Path::new(&root), &th.path_roots()).is_ok(),
        "{text}"
    );
}

#[test]
fn a_provider_path_that_can_t_be_written_still_tells_the_rail_of_the_saved_registry() {
    let (th, b) = test_backend(&World::standard(), None);
    let root = block_on(b.get_settings()).unwrap().project.root;
    let file = Path::new(&root).join("keitora.toml");
    // The file is written atomically (a temp file renamed over it), falling back to an
    // in-place write: Windows refuses to replace a read-only file, while Unix needs its
    // folder read-only too, or the temp file and the rename go through.
    let mut locked = vec![file.clone()];
    if cfg!(unix) {
        locked.push(PathBuf::from(&root));
    }
    let set_readonly = |readonly: bool| {
        for p in &locked {
            let mut perms = std::fs::metadata(p).unwrap().permissions();
            #[allow(clippy::permissions_set_readonly_false)] // the test's own temp files
            perms.set_readonly(readonly);
            std::fs::set_permissions(p, perms).unwrap();
        }
    };
    set_readonly(true);
    let mut rx = b.subscribe();
    let mut f = form(&b);
    f.diff_base = Some(DiffBase::Upstream);
    f.providers.codex.path = Some(th.bin().join("codex.exe").to_string_lossy().into());
    let r = block_on(b.save_project_settings(f));
    set_readonly(false);
    assert!(r.is_err(), "the file write's failure is the answer");
    let told = events(&mut rx);
    assert!(
        told.iter().any(|e| matches!(e, Event::ProjectChanged(_))),
        "{told:?}"
    );
    assert!(
        told.iter()
            .any(|e| matches!(e, Event::DiffBaseChanged { .. })),
        "{told:?}"
    );
}

#[test]
fn a_committed_provider_path_is_read_trimmed() {
    let (th, b) = test_backend(&World::standard(), None);
    let codex = th.bin().join("codex.exe");
    let mut f = form(&b);
    f.providers.codex.path = Some(format!("  {}  ", codex.display()));
    block_on(b.save_project_settings(f)).unwrap();
    let p = block_on(b.get_settings()).unwrap().project;
    assert_eq!(
        p.providers.codex.path.as_deref(),
        Some(&*codex.to_string_lossy())
    );
}
