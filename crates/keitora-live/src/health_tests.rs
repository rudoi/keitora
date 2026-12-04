//! The app's health monitor: the repair gate and its wording, the monitor over a
//! Test home (a finding reported, repaired, cleared and written to the Test home's status
//! file) and over live-shaped temp homes (findings reported, refused repairs leaving
//! their files as they were). No herdr, no real home: every home is a temp Test home,
//! its registry standing in for the user's on the live-shaped ones.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::executor::block_on;
use keitora_core::health::{
    CompletionNote, Finding, HookEvidence, Remedy, Severity, TurnKind, AGENT_START_REFUSED,
    CODEX_PROJECT_UNTRUSTED, COMPLETION_WITHOUT_STOP, HERDR_LINK, HERDR_UNKNOWN, HOOKS_MISSING,
    HOOKS_VS_HERDR, PIPELINE_STALLED, TURN_START_NOT_OBSERVED, UNCONFIGURED_SESSIONS,
};
use keitora_core::hooks::facts::{ClaudeSettings, LaunchRecord};
use keitora_core::session::SessionKey;
use keitora_core::status::model::KeyMemory;
use keitora_core::status::turns::TurnMemory;
use keitora_surfaces::contract::World;
use keitora_surfaces::HealthFinding;
use keitora_surfaces::{Events as _, Settings as _};
use keitora_tasks::UserConfig;
use serde_json::json;

use super::*;
use crate::opener::RecordingOpener;
use crate::real::{Home, Live, LiveDirs};
use keitora_test_home::TestHome;

// ── The gate ────────────────────────────────────────────────────────────────

fn hooks(project: &str) -> Remedy {
    Remedy::ReinstallHooks {
        project: project.into(),
        worktree: "alpha".into(),
    }
}

fn agy(project: &str) -> Remedy {
    Remedy::SyncAgyHooks {
        project: project.into(),
        worktree: "alpha".into(),
    }
}

fn pass(project: &str) -> Remedy {
    Remedy::RequestPass {
        project: project.into(),
    }
}

#[test]
fn hooks_are_filled_only_in_the_shown_project() {
    let shown = Some("proj");
    assert_eq!(decide(&hooks("proj"), shown, false), Ok(()));
    assert_eq!(decide(&agy("proj"), shown, false), Ok(()));
    for r in [hooks("other-proj"), agy("other-proj")] {
        assert_eq!(
            decide(&r, shown, false),
            Err(crate::hooks::FILL_NOT_SHOWN),
            "{r:?}"
        );
    }
    // Nothing shown: no project's hooks.
    assert_eq!(
        decide(&hooks("proj"), None, false),
        Err(crate::hooks::FILL_NOT_SHOWN)
    );
}

#[test]
fn a_pass_is_always_requested() {
    assert_eq!(decide(&pass("proj"), Some("proj"), false), Ok(()));
    assert_eq!(decide(&pass("other-proj"), None, false), Ok(()));
}

#[test]
fn the_cli_refresh_runs_only_in_a_build_owning_the_copy() {
    let r = Remedy::RefreshCli;
    assert_eq!(decide(&r, None, true), Ok(()));
    assert_eq!(decide(&r, Some("proj"), false), Err(NOT_REPAIRED_CLI));
    // Owning the copy lets nothing else through.
    assert_eq!(
        decide(&hooks("other-proj"), Some("proj"), true),
        Err(crate::hooks::FILL_NOT_SHOWN)
    );
}

fn finding(remedy: Option<Remedy>) -> Finding {
    let mut f = Finding::new(
        "proj",
        "alpha",
        HOOKS_MISSING,
        Severity::Warn,
        "@alpha: Claude's Keitora hooks are not installed".into(),
    );
    f.detail = json!({ "last_hook_error": null });
    f.remedy = remedy;
    f
}

#[test]
fn a_refused_repair_is_dropped_and_said_in_the_finding() {
    let out = gate(
        vec![finding(Some(hooks("other-proj")))],
        Some("proj"),
        false,
    );
    let f = &out[0];
    assert_eq!(f.remedy, None);
    assert_eq!(
        f.message,
        "@alpha: Claude's Keitora hooks are not installed (not repaired: Keitora fills hooks \
         only in the project it shows)"
    );
    assert_eq!(
        f.detail,
        json!({
            "last_hook_error": null,
            "unrepaired": crate::hooks::FILL_NOT_SHOWN,
        })
    );
}

#[test]
fn an_allowed_repair_and_a_report_only_finding_pass_unchanged() {
    let allowed = finding(Some(hooks("proj")));
    let report = finding(None);
    let out = gate(vec![report.clone()], Some("proj"), false);
    assert_eq!(out, vec![report]);
    let out = gate(vec![allowed.clone()], Some("proj"), false);
    assert_eq!(out, vec![allowed]);
}

#[test]
fn the_wording_names_what_was_left() {
    assert_eq!(not_repaired("m", "why"), "m (not repaired: why)");
    assert_eq!(
        NOT_REPAIRED_CLI,
        "this build doesn't own the keitora on PATH"
    );
    assert!(crate::hooks::FILL_NOT_SHOWN.starts_with("Keitora "));
}

// ── The monitor ─────────────────────────────────────────────────────────────

/// Evaluations only when asked for, facts re-read on every one, no live lookups.
fn parts() -> HealthParts {
    HealthParts::for_tests()
}

/// The standard Test home, its registry naming a runnable `keitora` inside it (so a hook
/// fill has a binary to embed).
fn test_home() -> (tempfile::TempDir, TestHome) {
    let tmp = tempfile::tempdir().unwrap();
    let sb = TestHome::create(&tmp.path().join("sb"), &World::standard()).unwrap();
    let bin = sb
        .bin()
        .join(format!("keitora{}", std::env::consts::EXE_SUFFIX));
    std::fs::create_dir_all(sb.bin()).unwrap();
    keitora_core::hooks::claude::write_executable(&bin, "#!/bin/sh\n");
    let mut user = UserConfig::load_from(&sb.registry()).unwrap();
    user.cli.path = Some(bin.to_string_lossy().into_owned());
    #[allow(clippy::disallowed_methods)] // a test's own sandbox registry
    user.save_to(&sb.registry()).unwrap();
    (tmp, sb)
}

fn list(b: &Live) -> Vec<HealthFinding> {
    block_on(b.health_list()).unwrap()
}

fn find<'a>(all: &'a [HealthFinding], project: &str, wt: &str, check: &str) -> &'a HealthFinding {
    all.iter()
        .find(|f| f.project == project && f.worktree == wt && f.check_id == check)
        .unwrap_or_else(|| panic!("no {check} for {project}/{wt}: {all:#?}"))
}

/// Every worktree folder of `project` (by resolved name) on `b`'s registry.
fn worktree_dirs(b: &Live, project: &str) -> Vec<(String, PathBuf)> {
    let state = b.state();
    let user = state.load().unwrap();
    let pc = state
        .configs_by_key(&user)
        .into_iter()
        .map(|(_, pc)| pc)
        .find(|pc| pc.project.name == project)
        .unwrap();
    keitora_tasks::Config::from_project(pc)
        .resolved_worktrees_with(&user)
        .unwrap()
        .into_iter()
        .filter(|w| w.path.is_dir())
        .map(|w| (w.name, w.path))
        .collect()
}

fn claude_file(dir: &Path) -> PathBuf {
    dir.join(".claude").join("settings.local.json")
}

#[test]
fn a_test_home_reports_missing_hooks_repairs_them_and_clears() {
    let (_tmp, sb) = test_home();
    let b = Live::with_health(
        Home::new(&sb.run_settings().unwrap()).unwrap(),
        Arc::new(RecordingOpener::default()),
        parts(),
    );
    let alpha = worktree_dirs(&b, "proj-core")
        .into_iter()
        .find(|(n, _)| n == "alpha")
        .unwrap()
        .1;
    // The baseline tick evaluated first, telling no one (the window reads the list): the
    // finding was inserted and its repair ran.
    let mut rx = b.subscribe();
    b.evaluate_health_now();
    let all = list(&b);
    let f = find(&all, "proj-core", "alpha", HOOKS_MISSING);
    assert_eq!(f.remedy, "reinstalled hooks");
    assert!(f.remedy_at.is_some());
    assert!(!f.message.contains("not repaired"), "{}", f.message);
    assert!(claude_file(&alpha).is_file(), "the repair filled the hooks");
    while let Ok(ev) = rx.try_recv() {
        assert!(
            !matches!(ev, keitora_surfaces::Event::HealthChanged(_)),
            "an unchanged list is not announced: {ev:?}"
        );
    }
    // Missing from two evaluations in a row (the one above, then this one): cleared, kept
    // under recently cleared, and the window is told.
    let mut rx = b.subscribe();
    b.evaluate_health_now();
    let all = list(&b);
    let f = find(&all, "proj-core", "alpha", HOOKS_MISSING);
    assert!(f.cleared_at.is_some(), "{f:#?}");
    let mut told = None;
    while let Ok(ev) = rx.try_recv() {
        if let keitora_surfaces::Event::HealthChanged(list) = ev {
            told = Some(list);
        }
    }
    assert_eq!(told.as_ref(), Some(&all), "HealthChanged carries the list");
    b.quiesce();
}

#[test]
fn findings_reach_the_window_with_the_desktop_wording() {
    let (_tmp, sb) = test_home();
    let b = Live::with_health(
        Home::new(&sb.run_settings().unwrap()).unwrap(),
        Arc::new(RecordingOpener::default()),
        parts(),
    );
    b.evaluate_health_now();
    let all = list(&b);
    let f = find(&all, "proj-core", "alpha", HOOKS_MISSING);
    assert_eq!(f.severity, keitora_surfaces::Severity::Warn);
    assert!(
        f.message
            .starts_with("@alpha: Claude's Keitora hooks are not installed"),
        "{}",
        f.message
    );
    assert!(f.first_seen > 0 && f.last_seen >= f.first_seen);
    assert_eq!(f.occurrences, 1);
    b.quiesce();
}

/// Every file under `dir` with its bytes.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.insert(p.clone(), std::fs::read(&p).unwrap());
            }
        }
    }
    out
}

/// The paths whose bytes differ between two snapshots (added, removed or changed). A
/// task DB's `-wal` and `-shm` files don't count: SQLite creates them beside a WAL-mode DB
/// for any reader, a read-only one included; the DB file itself is compared.
fn changed(a: &BTreeMap<PathBuf, Vec<u8>>, b: &BTreeMap<PathBuf, Vec<u8>>) -> Vec<PathBuf> {
    let sidecar = |p: &Path| {
        let s = p.to_string_lossy();
        s.ends_with(".db-wal") || s.ends_with(".db-shm")
    };
    let mut keys: Vec<&PathBuf> = a.keys().chain(b.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|k| !sidecar(k))
        .filter(|k| a.get(*k) != b.get(*k))
        .cloned()
        .collect()
}

/// `proj` drives its `alpha`, with a request filed two minutes ago that nothing served.
fn stalled_request(sb: &TestHome) -> i64 {
    sb.bind_drive("proj", "proj", "alpha", 0).unwrap();
    let id = sb
        .file_request("proj", "read", "alpha", "proj", &json!({ "lines": 50 }))
        .unwrap();
    rusqlite::Connection::open(sb.task_db("proj"))
        .unwrap()
        .execute(
            "UPDATE drive_requests SET created_at = datetime('now', '-2 minutes') WHERE id = ?1",
            [id],
        )
        .unwrap();
    id
}

/// Keitora on real projects over `sb`'s registry (standing in for the user's).
fn on_real_projects(sb: &TestHome, tmp: &tempfile::TempDir) -> Live {
    on_real_projects_with(sb, tmp, parts())
}

/// [`on_real_projects`] with the monitor's `parts`.
fn on_real_projects_with(sb: &TestHome, tmp: &tempfile::TempDir, parts: HealthParts) -> Live {
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let home = Home::on_dirs(
        sb.registry(),
        LiveDirs::default(),
        &data,
        crate::real::HostEnv::for_tests(),
    )
    .unwrap();
    assert!(home.real_projects());
    Live::with_health(home, Arc::new(RecordingOpener::default()), parts)
}

#[test]
fn a_health_request_pass_runs_on_the_home() {
    let (tmp, sb) = test_home();
    let id = stalled_request(&sb);
    let before = snapshot(sb.root());
    let b = on_real_projects(&sb, &tmp);
    b.evaluate_health_now();
    let all = list(&b);
    // The stalled request: reported, and a pass requested on the home (which serves
    // nothing here: the home has no path to the user's status.db, so it fails closed).
    let stalled = find(&all, "proj-core", "", PIPELINE_STALLED);
    assert_eq!(stalled.remedy, "requested a pass");
    assert!(
        stalled.message.contains(&format!("request {id} pending"))
            && !stalled.message.contains("not repaired"),
        "{}",
        stalled.message
    );
    assert!(
        stalled.detail.get("unrepaired").is_none(),
        "{:?}",
        stalled.detail
    );
    // Another project's missing hooks: reported, not filled.
    for project in ["other-proj", "shared-tools"] {
        for (wt, _) in worktree_dirs(&b, project) {
            let f = find(&all, project, &wt, HOOKS_MISSING);
            assert_eq!(f.remedy, "");
            assert!(
                f.message
                    .ends_with(&format!("(not repaired: {})", crate::hooks::FILL_NOT_SHOWN)),
                "{}",
                f.message
            );
        }
    }
    b.quiesce();
    // The only files that changed are the shown project's hook files, which the hook
    // writer's own policy fills on real projects.
    let shown: Vec<PathBuf> = worktree_dirs(&b, "proj-core")
        .into_iter()
        .map(|(_, p)| p)
        .collect();
    let moved = changed(&before, &snapshot(sb.root()));
    for p in &moved {
        let canon = |q: &Path| dunce(q);
        assert!(
            shown.iter().any(|wt| {
                canon(p).starts_with(canon(&wt.join(".claude")))
                    || canon(p).starts_with(canon(&wt.join(".codex")))
            }),
            "changed outside the shown project's hook files: {p:?} (all: {moved:?})"
        );
    }
}

#[test]
fn real_projects_fill_the_shown_projects_hooks_as_the_hook_writer_does() {
    let (tmp, sb) = test_home();
    let b = on_real_projects(&sb, &tmp);
    b.evaluate_health_now();
    let all = list(&b);
    for (wt, dir) in worktree_dirs(&b, "proj-core") {
        let f = find(&all, "proj-core", &wt, HOOKS_MISSING);
        assert_eq!(f.remedy, "reinstalled hooks", "{wt}");
        assert!(claude_file(&dir).is_file(), "{wt} filled");
    }
    b.quiesce();
}

/// `p` canonicalized (when it exists) without the extended-length prefix.
fn dunce(p: &Path) -> PathBuf {
    let c = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    PathBuf::from(keitora_tasks::strip_extended_prefix_str(
        &c.to_string_lossy(),
    ))
}

// ── The managed CLI copy ────────────────────────────────────────────────────

/// A managed folder under `tmp` holding an older copy that PATH resolves, a shipped CLI
/// beside a stand-in app, and `--version` read from the bytes (plain test files, no
/// process). The probe runs inline.
fn cli_parts(tmp: &Path) -> (CliParts, PathBuf, PathBuf) {
    let dir = tmp.join("local").join("Keitora").join("bin");
    let bundled = tmp.join("app").join("keitora-cli.exe");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
    std::fs::write(&bundled, b"cli 0.6.0").unwrap();
    let managed = dir.join(crate::managed_cli::MANAGED_NAME);
    std::fs::write(&managed, b"cli 0.5.2").unwrap();
    // Older than the shipped CLI, by its stats too.
    std::fs::OpenOptions::new()
        .write(true)
        .open(&managed)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
        .unwrap();
    let on_path = managed.clone();
    let parts = CliParts {
        dir,
        bundled: bundled.clone(),
        on_path: Arc::new(move || Some(on_path.clone())),
        version: Arc::new(|p: &Path| {
            let bytes = std::fs::read(p).ok()?;
            String::from_utf8(bytes)
                .ok()?
                .strip_prefix("cli ")
                .map(str::to_string)
        }),
        spawn: |job| job(),
        every: Duration::from_secs(3600),
    };
    (parts, managed, bundled)
}

#[test]
fn real_projects_refresh_an_older_managed_copy_and_the_skew_clears() {
    use keitora_core::health::VERSION_SKEW;
    let (tmp, sb) = test_home();
    let (cli, managed, bundled) = cli_parts(tmp.path());
    let b = on_real_projects_with(
        &sb,
        &tmp,
        HealthParts {
            cli: Some(cli),
            ..parts()
        },
    );
    // The baseline evaluation saw the older copy and refreshed it.
    b.evaluate_health_now();
    let all = list(&b);
    let f = find(&all, "", "", VERSION_SKEW);
    assert_eq!(f.remedy, "refreshed the managed CLI");
    assert!(f.remedy_at.is_some());
    assert!(!f.message.contains("not repaired"), "{}", f.message);
    assert_eq!(
        std::fs::read(&managed).unwrap(),
        std::fs::read(&bundled).unwrap()
    );
    // Probed again after the refresh: gone from two evaluations in a row, so cleared.
    b.evaluate_health_now();
    let all = list(&b);
    assert!(
        find(&all, "", "", VERSION_SKEW).cleared_at.is_some(),
        "{all:#?}"
    );
    b.quiesce();
}

// ── Launch records ──────────────────────────────────────────────────────────

/// A live Codex launch's record at `at_ms`, with the hook-trust bypass when `bypass`,
/// refused with `refused`.
fn codex_launch(at_ms: i64, bypass: bool, refused: Option<&str>) -> LaunchRecord {
    LaunchRecord {
        at_ms,
        cli: keitora_tasks::CliKind::Codex,
        trust_bypass: bypass,
        env_names: vec![keitora_core::hooks::claude::PANE_MARKER_ENV.into()],
        claude_settings: ClaudeSettings::NotApplicable,
        hook_version: keitora_core::hooks::claude::HOOK_VERSION,
        start_refused: refused.map(str::to_string),
    }
}

/// The standard Test home with every worktree on Codex, read by a backend with no monitor
/// of its own, and a monitor over it re-reading facts every `facts_every` (a repair of
/// the shown project's hooks too).
fn codex_monitor(facts_every: Duration) -> (tempfile::TempDir, TestHome, Live, HealthMonitor) {
    let (tmp, sb) = test_home();
    let mut user = UserConfig::load_from(&sb.registry()).unwrap();
    user.default_cli = Some(keitora_tasks::CliKind::Codex);
    #[allow(clippy::disallowed_methods)] // a test's own sandbox registry
    user.save_to(&sb.registry()).unwrap();
    let b = Live::with_settings(
        Home::new(&sb.run_settings().unwrap()).unwrap(),
        Arc::new(RecordingOpener::default()),
        crate::real::tests::settings::parts(Arc::default()),
    );
    let m = HealthMonitor::new(
        HealthParts {
            facts_every,
            facts_after_repair: facts_every,
            ..parts()
        },
        None,
    );
    (tmp, sb, b, m)
}

/// `proj-core`/`alpha`'s session key.
fn alpha_key() -> SessionKey {
    SessionKey {
        project: "proj-core".into(),
        worktree: "alpha".into(),
    }
}

/// Evaluate `m` over `b` with `alpha`'s last launch `rec` (no other lane has one).
fn evaluate_with(m: &mut HealthMonitor, b: &Live, rec: Option<&LaunchRecord>) {
    evaluate_at(m, b, rec, None, keitora_tasks::now_ms());
}

fn alpha_finding(m: &HealthMonitor, check: &str) -> Option<HealthFinding> {
    lock(&m.list())
        .iter()
        .find(|f| f.project == "proj-core" && f.worktree == "alpha" && f.check_id == check)
        .cloned()
}

#[test]
fn a_live_launchs_record_reaches_the_hook_facts_as_the_desktop_app_reads_them() {
    let (_tmp, _sb, b, mut m) = codex_monitor(Duration::ZERO);
    // No launch yet: Codex's untrusted project warns; nothing about a launch.
    evaluate_with(&mut m, &b, None);
    let untrusted = alpha_finding(&m, CODEX_PROJECT_UNTRUSTED).expect("a Codex worktree");
    assert_eq!(untrusted.severity, keitora_surfaces::Severity::Warn);
    let launch_parts = ["without the hook trust bypass", "older hooks"];
    if let Some(f) = alpha_finding(&m, HOOKS_MISSING) {
        assert!(
            launch_parts.iter().all(|p| !f.message.contains(p)),
            "{}",
            f.message
        );
    }
    assert!(alpha_finding(&m, AGENT_START_REFUSED).is_none());
    // A launch with the bypass on the current hooks: the untrusted project is only
    // information, and the hooks raise nothing about the launch.
    let now = keitora_tasks::now_ms();
    evaluate_with(&mut m, &b, Some(&codex_launch(now, true, None)));
    let untrusted = alpha_finding(&m, CODEX_PROJECT_UNTRUSTED).unwrap();
    assert_eq!(untrusted.severity, keitora_surfaces::Severity::Info);
    if let Some(f) = alpha_finding(&m, HOOKS_MISSING).filter(|f| f.cleared_at.is_none()) {
        assert!(
            launch_parts.iter().all(|p| !f.message.contains(p)),
            "{}",
            f.message
        );
    }
    // One without it: the hooks won't run, and the finding says so.
    evaluate_with(&mut m, &b, Some(&codex_launch(now + 1, false, None)));
    let f = alpha_finding(&m, HOOKS_MISSING).expect("hooks_missing");
    assert!(
        f.message
            .contains("the last launch ran without the hook trust bypass"),
        "{}",
        f.message
    );
    assert_eq!(
        alpha_finding(&m, CODEX_PROJECT_UNTRUSTED).unwrap().severity,
        keitora_surfaces::Severity::Warn
    );
    // A refused one: agent_start_refused, in core's words.
    evaluate_with(
        &mut m,
        &b,
        Some(&codex_launch(now + 2, true, Some("never_ran"))),
    );
    let f = alpha_finding(&m, AGENT_START_REFUSED).expect("agent_start_refused");
    assert_eq!(
        f.message,
        "@alpha: herdr could not start its codex agent (never_ran); open its pane to see why"
    );
    assert_eq!(f.severity, keitora_surfaces::Severity::Warn);
    // A later launch that came up: missing once, then cleared.
    evaluate_with(&mut m, &b, Some(&codex_launch(now + 3, true, None)));
    evaluate_with(&mut m, &b, Some(&codex_launch(now + 3, true, None)));
    let f = alpha_finding(&m, AGENT_START_REFUSED).unwrap();
    assert!(f.cleared_at.is_some(), "{f:#?}");
}

#[test]
fn a_new_launch_re_reads_the_cached_facts_before_their_period() {
    let (_tmp, sb, b, mut m) = codex_monitor(Duration::from_secs(3600));
    evaluate_with(&mut m, &b, None);
    assert!(alpha_finding(&m, CODEX_PROJECT_UNTRUSTED).is_some());
    // Codex now trusts the whole Test home; the cached facts don't know yet.
    let config = b
        .state()
        .home()
        .tools()
        .codex_home()
        .unwrap()
        .join("config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(
        &config,
        format!(
            "[projects.'{}']\ntrust_level = \"trusted\"\n",
            sb.root().display()
        ),
    )
    .unwrap();
    // Two evaluations would clear it, were the facts read again.
    evaluate_with(&mut m, &b, None);
    evaluate_with(&mut m, &b, None);
    let f = alpha_finding(&m, CODEX_PROJECT_UNTRUSTED).unwrap();
    assert!(f.cleared_at.is_none(), "still the cached facts: {f:#?}");
    // A launch: its facts are read again, and the finding goes after two evaluations.
    let rec = codex_launch(keitora_tasks::now_ms(), true, None);
    evaluate_with(&mut m, &b, Some(&rec));
    evaluate_with(&mut m, &b, Some(&rec));
    let f = alpha_finding(&m, CODEX_PROJECT_UNTRUSTED).unwrap();
    assert!(f.cleared_at.is_some(), "re-read on the new launch: {f:#?}");
}

// ── Turn checks ─────────────────────────────────────────────────────────────

/// The standard Test home with every worktree on `cli`, read by a backend with no monitor of
/// its own, and a monitor over it.
fn turn_monitor(cli: keitora_tasks::CliKind) -> (tempfile::TempDir, TestHome, Live, HealthMonitor) {
    let (tmp, sb) = test_home();
    let mut user = UserConfig::load_from(&sb.registry()).unwrap();
    user.default_cli = Some(cli);
    #[allow(clippy::disallowed_methods)] // a test's own sandbox registry
    user.save_to(&sb.registry()).unwrap();
    let b = Live::with_settings(
        Home::new(&sb.run_settings().unwrap()).unwrap(),
        Arc::new(RecordingOpener::default()),
        crate::real::tests::settings::parts(Arc::default()),
    );
    let m = HealthMonitor::new(parts(), None);
    (tmp, sb, b, m)
}

/// Evaluate `m` over `b` with `turns` as the poll's turn tracker (no launches).
fn evaluate_turns(m: &mut HealthMonitor, b: &Live, turns: Option<&TurnEngine>) {
    evaluate_at(m, b, None, turns, keitora_tasks::now_ms());
}

/// A recorded completion: `signal` (`herdr`/`hook`), its reply from `reply_source`, the
/// transcript's miss when it had none.
fn note(signal: &'static str, reply_source: &'static str) -> CompletionNote {
    CompletionNote {
        kind: TurnKind::Driver,
        signal,
        reply_source,
        transcript_miss: (reply_source == "none").then_some("no_provider_support"),
        at_ms: 1,
    }
}

fn memory(recent: &[CompletionNote], no_activity: Option<(i64, i64)>) -> TurnMemory {
    let mut t = TurnMemory::default();
    t.recent = recent.iter().cloned().collect();
    t.no_activity = no_activity;
    t
}

/// A tracker remembering `alpha`'s recent turns and its no-activity stall.
fn remembering(recent: &[CompletionNote], no_activity: Option<(i64, i64)>) -> TurnEngine {
    let engine = TurnEngine::new();
    engine.remember_turns(alpha_key(), memory(recent, no_activity));
    engine
}

/// What core's check says for `alpha` (on `cli`) with these turns.
fn core_completion(cli: keitora_tasks::CliKind, recent: &[CompletionNote]) -> Option<Finding> {
    let mut w = WorktreeInputs::new("alpha", cli);
    w.turns = Some(TurnHealth {
        recent: recent.to_vec(),
        no_activity: None,
    });
    let p = ProjectInputs {
        name: "proj-core".into(),
        ..ProjectInputs::default()
    };
    keitora_core::health::completion_without_stop(&p, &w)
}

#[test]
fn turns_finishing_without_the_stop_hook_are_reported_in_cores_words_and_severity() {
    use keitora_tasks::CliKind;
    let (_tmp, _sb, b, mut m) = turn_monitor(CliKind::Claude);
    // Two of the last five finished on herdr's word alone, the latest with no reply
    // anywhere: a warning.
    let recent = [
        note("hook", "hook"),
        note("herdr", "none"),
        note("hook", "hook"),
        note("herdr", "none"),
    ];
    let core = core_completion(CliKind::Claude, &recent).expect("core's finding");
    assert_eq!(core.severity, Severity::Warn);
    let engine = remembering(&recent, None);
    evaluate_turns(&mut m, &b, Some(&engine));
    let f = alpha_finding(&m, COMPLETION_WITHOUT_STOP).expect("completion_without_stop");
    assert_eq!(f.message, core.message);
    assert_eq!(
        f.message,
        "@alpha: 2 of the last 4 turns finished with no Stop hook; reply text came from \
         nowhere (use keitora read)"
    );
    assert_eq!(f.severity, keitora_surfaces::Severity::Warn);
    assert_eq!(
        f.detail["transcript_misses"],
        json!(["no_provider_support", "no_provider_support"]),
        "the miss passes through: {f:#?}"
    );
    // The latest's reply found in the transcript: down to information, as in core.
    let mut with_reply = recent.to_vec();
    with_reply.push(note("herdr", "transcript"));
    let core = core_completion(CliKind::Claude, &with_reply).unwrap();
    assert_eq!(core.severity, Severity::Info);
    engine.remember_turns(alpha_key(), memory(&with_reply, None));
    evaluate_turns(&mut m, &b, Some(&engine));
    let f = alpha_finding(&m, COMPLETION_WITHOUT_STOP).unwrap();
    assert_eq!(
        (f.message.as_str(), f.severity),
        (core.message.as_str(), keitora_surfaces::Severity::Info)
    );
    // Three hook replies in a row: cleared on the first evaluation.
    let mut healed = with_reply.clone();
    healed.extend([
        note("hook", "hook"),
        note("hook", "hook"),
        note("hook", "hook"),
    ]);
    assert!(core_completion(CliKind::Claude, &healed).is_none());
    engine.remember_turns(alpha_key(), memory(&healed, None));
    evaluate_turns(&mut m, &b, Some(&engine));
    let f = alpha_finding(&m, COMPLETION_WITHOUT_STOP).unwrap();
    assert!(f.cleared_at.is_some(), "{f:#?}");
}

#[test]
fn an_agy_lane_never_reports_turns_without_the_stop_hook() {
    let (_tmp, _sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Antigravity);
    let recent = [
        note("herdr", "none"),
        note("herdr", "none"),
        note("herdr", "none"),
    ];
    let engine = remembering(&recent, None);
    evaluate_turns(&mut m, &b, Some(&engine));
    assert!(alpha_finding(&m, COMPLETION_WITHOUT_STOP).is_none());
}

#[test]
fn a_send_with_no_activity_is_reported_and_a_completion_clears_it_at_once() {
    let (_tmp, _sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    let at = keitora_tasks::now_ms() - 1000;
    let engine = remembering(&[], Some((7, at)));
    evaluate_turns(&mut m, &b, Some(&engine));
    let f = alpha_finding(&m, TURN_START_NOT_OBSERVED).expect("turn_start_not_observed");
    // The tracker hosts no lane there, so no pane id: no `herdr agent explain` hint.
    assert_eq!(
        f.message,
        format!(
            "@alpha: a send showed no herdr activity for {} s; herdr may not recognise this UI",
            keitora_tasks::DRIVE_STALL_NO_ACTIVITY_S
        )
    );
    assert_eq!(f.severity, keitora_surfaces::Severity::Warn);
    assert_eq!(f.detail, json!({ "delivery_id": 7, "at": at }));
    // A completion is recorded: the stall is gone, and so is the finding.
    let mut t = memory(&[], Some((7, at)));
    t.push_note(note("hook", "hook"));
    engine.remember_turns(alpha_key(), t);
    evaluate_turns(&mut m, &b, Some(&engine));
    let f = alpha_finding(&m, TURN_START_NOT_OBSERVED).unwrap();
    assert!(f.cleared_at.is_some(), "{f:#?}");
}

#[test]
fn without_a_turn_tracker_the_turn_checks_stay_silent() {
    let (_tmp, _sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    // Facts that would fire both, were a tracker handed over.
    let _engine = remembering(
        &[note("herdr", "none"), note("herdr", "none")],
        Some((7, keitora_tasks::now_ms())),
    );
    evaluate_turns(&mut m, &b, None);
    assert!(alpha_finding(&m, COMPLETION_WITHOUT_STOP).is_none());
    assert!(alpha_finding(&m, TURN_START_NOT_OBSERVED).is_none());
    // A Test home runs real projects as the user's home does: the app tracks turns into the
    // Test home's own status file, never the user's.
    let (_tmp, sb) = test_home();
    let home = Home::new(&sb.run_settings().unwrap()).unwrap();
    let target = home.status_target();
    let b = Live::with_health(home, Arc::new(RecordingOpener::default()), parts());
    let target = target.expect("the home's status file").db;
    assert!(target.starts_with(sb.root()), "{}", target.display());
    assert!(b.tracks_turns());
}

// ── View checks ─────────────────────────────────────────────────────────────

/// Evaluate `m` over `b` at wall `now_ms`, `alpha`'s last launch `rec`, with `turns` as the
/// poll's turn tracker.
fn evaluate_at(
    m: &mut HealthMonitor,
    b: &Live,
    rec: Option<&LaunchRecord>,
    turns: Option<&TurnEngine>,
    now_ms: i64,
) {
    evaluate_fed(m, b, rec, turns, None, now_ms);
}

/// [`evaluate_at`] with `link` as the status file's last published herdr link.
fn evaluate_fed(
    m: &mut HealthMonitor,
    b: &Live,
    rec: Option<&LaunchRecord>,
    turns: Option<&TurnEngine>,
    link: Option<crate::status::LinkFacts>,
    now_ms: i64,
) {
    let launches = |k: &SessionKey| (*k == alpha_key()).then(|| rec.cloned()).flatten();
    let feeds = Feeds {
        launches: &launches,
        turns,
        link,
    };
    m.evaluate(b.state(), Instant::now(), now_ms, feeds);
}

/// `alpha`'s lane as a pass leaves it: herdr's `status` for a Claude agent present since
/// `present_since_ms` (absent when `None`) in pane `p1`, running session `s1`, unknown since
/// `unknown_since_ms`.
fn lane(status: &str, present_since_ms: Option<i64>, unknown_since_ms: Option<i64>) -> KeyMemory {
    use keitora_core::status::model::{Presence, View};
    KeyMemory {
        view: View {
            state: "idle",
            agent: match present_since_ms {
                Some(_) => Presence::Present,
                None => Presence::Absent,
            },
            agent_kind: Some("claude".into()),
            herdr_status: Some(status.into()),
            settled: true,
            stale: false,
            interactive_ready: None,
            pane_id: Some("p1".into()),
            terminal_id: Some("t1".into()),
            agent_session: Some("s1".into()),
            state_change_seq: Some(1),
            completion_seq: None,
            brokered: false,
            escalated_reason: None,
            last_change_at_ms: 0,
        },
        idle_first: None,
        herdr_changed: (Instant::now(), 0),
        last_scs: None,
        unknown_since: None,
        unknown_since_ms,
        present_since_ms,
        generation: keitora_core::server::Generation(0),
    }
}

/// A tracker whose last pass, read at `read_ms`, left `alpha`'s lane as `memory`.
fn hosting(memory: KeyMemory, read_ms: i64) -> TurnEngine {
    let engine = TurnEngine::new();
    engine.remember_lane(alpha_key(), memory);
    engine.remember_read(Ok(read_ms));
    engine
}

/// A hook row of `worktree` in the Test home's `proj-core` DB, written now by `session`.
fn hook_row(sb: &TestHome, worktree: &str, state: &str, session: Option<&str>) {
    #[allow(clippy::disallowed_methods)] // the test sandbox's own store
    let store = keitora_tasks::LocalStore::open(&sb.task_db("proj").to_string_lossy()).unwrap();
    store
        .session_upsert_with_id(worktree, state, None, None, session)
        .unwrap();
}

/// What core's `hooks_vs_herdr` says at `now_ms` for `alpha` as `engine` holds it, with its
/// hook row `hook`.
fn core_hooks_vs_herdr(engine: &TurnEngine, hook: Option<HookEvidence>, now_ms: i64) -> Finding {
    let mut w = WorktreeInputs::new("alpha", keitora_tasks::CliKind::Claude);
    w.view = crate::status::lane_row(&engine.published(), &alpha_key(), true);
    w.key = engine.key_health().into_iter().next().map(|(_, k)| k);
    w.hook = hook;
    let p = ProjectInputs {
        name: "proj-core".into(),
        ..ProjectInputs::default()
    };
    keitora_core::health::hooks_vs_herdr(&p, &w, now_ms).expect("core's finding")
}

#[test]
fn a_present_agent_whose_hooks_stay_silent_is_reported_in_cores_words() {
    let (_tmp, sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    let now = keitora_tasks::now_ms();
    // Present 31 s, its hook row offline.
    hook_row(&sb, "alpha", "offline", Some("s1"));
    let engine = hosting(lane("idle", Some(now - 31_000), None), now);
    evaluate_at(&mut m, &b, None, Some(&engine), now);
    let f = alpha_finding(&m, HOOKS_VS_HERDR).expect("hooks_vs_herdr");
    assert!(
        f.message.starts_with(
            "@alpha: herdr sees a claude agent (idle) but its hooks have not reported since \
             the agent appeared (last hook write "
        ) && f
            .message
            .ends_with(", state offline). Keitora is using herdr's view."),
        "{}",
        f.message
    );
    assert_eq!(f.severity, keitora_surfaces::Severity::Warn);
    // A fresh write by the running session: gone after two evaluations.
    hook_row(&sb, "alpha", "idle", Some("s1"));
    evaluate_at(&mut m, &b, None, Some(&engine), now);
    evaluate_at(&mut m, &b, None, Some(&engine), now);
    let f = alpha_finding(&m, HOOKS_VS_HERDR).unwrap();
    assert!(f.cleared_at.is_some(), "{f:#?}");
    // Present for less than 30 s: not yet.
    let (_tmp, sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    hook_row(&sb, "alpha", "offline", Some("s1"));
    let young = hosting(lane("idle", Some(now - 29_000), None), now);
    evaluate_at(&mut m, &b, None, Some(&young), now);
    assert!(alpha_finding(&m, HOOKS_VS_HERDR).is_none());
    // An offline row, a row of another session, and one written long before the agent
    // came up each raise it, in core's words for that row.
    for (state, session, at) in [
        ("offline", "s1", now),
        ("idle", "s0", now),
        ("idle", "s1", now + 600_000),
    ] {
        let (_tmp, sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
        hook_row(&sb, "alpha", state, Some(session));
        let engine = hosting(lane("idle", Some(at - 31_000), None), at);
        evaluate_at(&mut m, &b, None, Some(&engine), at);
        let f = alpha_finding(&m, HOOKS_VS_HERDR)
            .unwrap_or_else(|| panic!("{state} by {session} at {at}"));
        let hook = HookEvidence {
            state: state.into(),
            written_ms: f.detail["hook_written_at"].as_i64(),
            brokered: false,
            escalated_reason: None,
            session_id: Some(session.into()),
        };
        assert_eq!(
            f.message,
            core_hooks_vs_herdr(&engine, Some(hook), at).message
        );
    }
}

#[test]
fn an_agent_herdr_reports_unknown_past_30_s_is_reported_and_a_status_change_clears_it_at_once() {
    let (_tmp, sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    // Its hooks report, so only the unknown status is wrong.
    hook_row(&sb, "alpha", "idle", Some("s1"));
    let now = keitora_tasks::now_ms();
    let engine = hosting(lane("unknown", Some(now - 60_000), Some(now - 45_000)), now);
    evaluate_at(&mut m, &b, None, Some(&engine), now);
    let f = alpha_finding(&m, HERDR_UNKNOWN).expect("herdr_unknown");
    assert_eq!(
        f.message,
        "@alpha: herdr reports the agent status as unknown for 45s; Keitora keeps the last \
         known state"
    );
    assert_eq!(f.severity, keitora_surfaces::Severity::Warn);
    assert!(alpha_finding(&m, HOOKS_VS_HERDR).is_none());
    // herdr reads it again: cleared on the next evaluation.
    engine.remember_lane(alpha_key(), lane("idle", Some(now - 60_000), None));
    evaluate_at(&mut m, &b, None, Some(&engine), now);
    let f = alpha_finding(&m, HERDR_UNKNOWN).unwrap();
    assert!(f.cleared_at.is_some(), "{f:#?}");
    // Unknown for 30 s only: nothing.
    let (_tmp, sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    hook_row(&sb, "alpha", "idle", Some("s1"));
    let short = hosting(lane("unknown", Some(now - 60_000), Some(now - 30_000)), now);
    evaluate_at(&mut m, &b, None, Some(&short), now);
    assert!(alpha_finding(&m, HERDR_UNKNOWN).is_none());
}

/// A lane that raises both view checks over a fresh view at `now` (its hook row offline):
/// present a minute, herdr's status unknown for 45 s.
fn both_checks(now: i64) -> KeyMemory {
    lane("unknown", Some(now - 60_000), Some(now - 45_000))
}

/// Evaluate a fresh monitor at `now` with `engine`, and assert neither view check fires.
fn view_checks_silent(name: &str, engine: &TurnEngine, now: i64) {
    let (_tmp, sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    hook_row(&sb, "alpha", "offline", Some("s1"));
    evaluate_at(&mut m, &b, None, Some(engine), now);
    for check in [HOOKS_VS_HERDR, HERDR_UNKNOWN] {
        assert!(alpha_finding(&m, check).is_none(), "{name}: {check}");
    }
}

#[test]
fn a_stale_view_silences_the_view_checks() {
    let now = keitora_tasks::now_ms();
    // The baseline: both fire over a fresh view.
    let (_tmp, sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    hook_row(&sb, "alpha", "offline", Some("s1"));
    evaluate_at(&mut m, &b, None, Some(&hosting(both_checks(now), now)), now);
    assert!(alpha_finding(&m, HOOKS_VS_HERDR).is_some());
    assert!(alpha_finding(&m, HERDR_UNKNOWN).is_some());
    // The engine's own stale view.
    let mut stale = both_checks(now);
    stale.view.stale = true;
    view_checks_silent("a stale view", &hosting(stale, now), now);
    // A turn the app doesn't judge (its project's evidence unread on the pass).
    let unjudged = hosting(both_checks(now), now);
    unjudged.remember_no_evidence(alpha_key());
    view_checks_silent("unjudged", &unjudged, now);
    // A failed read, one older than the views may be, and none yet.
    let failed = hosting(both_checks(now), now);
    failed.remember_read(Err("the server isn't answering".into()));
    view_checks_silent("a failed read", &failed, now);
    view_checks_silent("an old read", &hosting(both_checks(now), now - 11_000), now);
    let unread = TurnEngine::new();
    unread.remember_lane(alpha_key(), both_checks(now));
    view_checks_silent("no read", &unread, now);
    // No lane there at all.
    let empty = TurnEngine::new();
    empty.remember_read(Ok(now));
    view_checks_silent("no lane", &empty, now);
}

#[test]
fn a_refused_start_clears_once_the_agent_is_present_since_the_launch() {
    let (_tmp, sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    hook_row(&sb, "alpha", "idle", Some("s1"));
    let now = keitora_tasks::now_ms();
    let refused = LaunchRecord {
        cli: keitora_tasks::CliKind::Claude,
        ..codex_launch(now - 10_000, true, Some("never_ran"))
    };
    // Present since before the launch: still refused.
    let engine = hosting(lane("idle", Some(now - 20_000), None), now);
    evaluate_at(&mut m, &b, Some(&refused), Some(&engine), now);
    let f = alpha_finding(&m, AGENT_START_REFUSED).expect("agent_start_refused");
    assert_eq!(
        f.message,
        "@alpha: herdr could not start its claude agent (never_ran); open its pane to see why"
    );
    // Present since after it: the agent came up after all, cleared after two evaluations.
    engine.remember_lane(alpha_key(), lane("idle", Some(now - 5_000), None));
    evaluate_at(&mut m, &b, Some(&refused), Some(&engine), now);
    evaluate_at(&mut m, &b, Some(&refused), Some(&engine), now);
    let f = alpha_finding(&m, AGENT_START_REFUSED).unwrap();
    assert!(f.cleared_at.is_some(), "{f:#?}");
}

#[test]
fn a_send_with_no_activity_names_the_lanes_pane() {
    let (_tmp, _sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    let now = keitora_tasks::now_ms();
    let engine = hosting(lane("idle", Some(now - 60_000), None), now);
    engine.remember_turns(alpha_key(), memory(&[], Some((7, now - 1000))));
    evaluate_at(&mut m, &b, None, Some(&engine), now);
    let f = alpha_finding(&m, TURN_START_NOT_OBSERVED).expect("turn_start_not_observed");
    assert!(
        f.message
            .ends_with("herdr may not recognise this UI (try: herdr agent explain p1)"),
        "{}",
        f.message
    );
}

#[test]
fn hook_rows_of_unconfigured_worktrees_are_read_from_the_project_db() {
    let (_tmp, sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    hook_row(&sb, "alpha", "idle", None);
    hook_row(&sb, "gone-wt", "idle", None);
    evaluate_at(&mut m, &b, None, None, keitora_tasks::now_ms());
    let f = lock(&m.list())
        .iter()
        .find(|f| f.project == "proj-core" && f.check_id == UNCONFIGURED_SESSIONS)
        .cloned()
        .expect("unconfigured_sessions");
    assert_eq!(f.detail["worktrees"], json!(["gone-wt"]));
}

// ── The herdr link ──────────────────────────────────────────────────────────

/// The status file's link: `link` since `since_ms`, its last snapshot at `snapshot`.
fn linked(
    link: keitora_core::status::HerdrLink,
    since_ms: i64,
    snapshot: Option<i64>,
) -> Option<crate::status::LinkFacts> {
    Some(crate::status::LinkFacts {
        link,
        since_ms,
        last_snapshot_at: snapshot,
    })
}

/// The monitor's `herdr_link` finding, if any.
fn link_finding(m: &HealthMonitor) -> Option<HealthFinding> {
    lock(&m.list())
        .iter()
        .find(|f| f.check_id == HERDR_LINK)
        .cloned()
}

/// What core's `herdr_link` says at `now_ms` for the status file's `link`.
fn core_link(link: Option<crate::status::LinkFacts>, now_ms: i64) -> Option<Finding> {
    keitora_core::health::herdr_link(
        &HealthInputs {
            link: link.and_then(link_input),
            ..HealthInputs::default()
        },
        now_ms,
    )
}

#[test]
fn a_down_link_warns_after_15_s_errors_after_120_s_and_an_up_read_clears_it_at_once() {
    use keitora_core::status::HerdrLink;
    let (_tmp, _sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    let now = keitora_tasks::now_ms();
    // Down for 14 s: nothing yet.
    let short = linked(HerdrLink::Down, now - 14_000, Some(now - 20_000));
    evaluate_fed(&mut m, &b, None, None, short, now);
    assert!(link_finding(&m).is_none());
    // Down for 16 s: a warning, in core's words.
    let down = linked(HerdrLink::Down, now - 16_000, Some(now - 20_000));
    evaluate_fed(&mut m, &b, None, None, down, now);
    let f = link_finding(&m).expect("herdr_link");
    assert_eq!(
        f.message,
        "herdr unavailable for 16s (down); status is stale (last snapshot 20s ago)"
    );
    assert_eq!(f.message, core_link(down, now).unwrap().message);
    assert_eq!(f.severity, keitora_surfaces::Severity::Warn);
    // Down for over two minutes, never read: an error.
    let long = linked(HerdrLink::Down, now - 121_000, None);
    evaluate_fed(&mut m, &b, None, None, long, now);
    let f = link_finding(&m).unwrap();
    assert_eq!(f.severity, keitora_surfaces::Severity::Error);
    assert_eq!(f.message, core_link(long, now).unwrap().message);
    assert!(f.message.ends_with("(no snapshot yet)"), "{}", f.message);
    // Read again: cleared on the next evaluation.
    let up = linked(HerdrLink::Up, now, Some(now));
    evaluate_fed(&mut m, &b, None, None, up, now);
    let f = link_finding(&m).unwrap();
    assert!(f.cleared_at.is_some(), "{f:#?}");
}

#[test]
fn a_link_that_is_not_up_silences_the_view_checks() {
    use keitora_core::status::HerdrLink;
    let (_tmp, sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    hook_row(&sb, "alpha", "offline", Some("s1"));
    let now = keitora_tasks::now_ms();
    let engine = hosting(both_checks(now), now);
    // Up: both fire.
    let up = linked(HerdrLink::Up, now - 60_000, Some(now));
    evaluate_fed(&mut m, &b, None, Some(&engine), up, now);
    assert!(alpha_finding(&m, HOOKS_VS_HERDR).is_some());
    // Down just now (no herdr_link yet): neither runs.
    let (_tmp, sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    hook_row(&sb, "alpha", "offline", Some("s1"));
    let down = linked(HerdrLink::Down, now - 1_000, Some(now));
    evaluate_fed(&mut m, &b, None, Some(&engine), down, now);
    for check in [HOOKS_VS_HERDR, HERDR_UNKNOWN, HERDR_LINK] {
        assert!(alpha_finding(&m, check).is_none(), "{check}");
    }
    assert!(link_finding(&m).is_none());
}

#[test]
fn an_unavailable_link_a_test_home_and_a_standby_never_report_the_link() {
    use keitora_core::status::HerdrLink;
    let now = keitora_tasks::now_ms();
    // The status file's own "no link" (a Test home's, or before the first read), however old.
    let (_tmp, _sb, b, mut m) = turn_monitor(keitora_tasks::CliKind::Claude);
    let unavailable = linked(HerdrLink::Unavailable, now - 600_000, None);
    assert_eq!(unavailable.and_then(link_input), None);
    evaluate_fed(&mut m, &b, None, None, unavailable, now);
    evaluate_fed(&mut m, &b, None, None, None, now);
    assert!(link_finding(&m).is_none());
    // A status file before its first read holds its lease but reports no link; another
    // holding the same file stands by and reports none at all.
    let (_tmp, sb) = test_home();
    let db = sb.home().join("status.db");
    let own = crate::status::StatusLink::start(crate::real::StatusTarget::at(db.clone()));
    let facts = own.link_facts().expect("its own lease");
    assert_eq!(facts.link, HerdrLink::Unavailable);
    assert_eq!(link_input(facts), None);
    let standby = crate::status::StatusLink::start(crate::real::StatusTarget::at(db));
    assert_eq!(standby.link_facts(), None);
}
