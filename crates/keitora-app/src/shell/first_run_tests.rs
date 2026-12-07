//! The first run on temp folders: a desktop Keitora home (`KEITORA_HOME`) with its resume
//! DB, pane map and herdr socket file; a registry (`KEITORA_CONFIG_HOME`) whose worktrees
//! carry the desktop app's hooks; a WebView2 localStorage folder under a temp
//! `LOCALAPPDATA`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use keitora_live::first_run::fixtures;
use keitora_live::first_run::record::{LOG, MARKER};
use keitora_test_home::{TempHome, TestHome};
use serde_json::{json, Value};

use super::*;

struct World {
    _tmp: tempfile::TempDir,
    sb: TempHome,
    local: PathBuf,
    env: Vec<(&'static str, OsString)>,
    worktrees: Vec<PathBuf>,
    gone_bin: String,
    app_bin: String,
    agy: PathBuf,
}

impl World {
    fn new() -> World {
        let tmp = tempfile::TempDir::new().unwrap();
        let sb = TestHome::temp(&keitora_surfaces::World::standard());
        let local = tmp.path().join("local");
        // The desktop app's Keitora home.
        let herdr = sb.home().join("herdr");
        fixtures::resume_db(
            &herdr.join("resume.db"),
            &[("proj", "alpha", "c-1"), ("proj", "bravo", "c-2")],
        );
        std::fs::write(herdr.join("keymap.json"), r#"{"version":2,"entries":[]}"#).unwrap();
        let sock = herdr.join("config").join("herdr").join("herdr.sock");
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        std::fs::write(&sock, b"").unwrap();
        // Its webview's localStorage.
        fixtures::webview2(
            &webview2_dir(&local, brand::MAIN.app_id),
            &[
                ("keitora.theme", "nord"),
                ("keitora:termFontSize", "15"),
                ("keitora.board.showDone", "1"),
                ("keitora:diffSbs", "0"),
                ("keitora:railExpanded", r#"["proj"]"#),
                ("keitora:inspectorCollapsed", "maybe"),
            ],
        );
        // The desktop app's hooks in every worktree on disk, naming its own binary.
        let gone_bin = tmp
            .path()
            .join("old-install")
            .join("keitora-cli.exe")
            .to_string_lossy()
            .into_owned();
        let user = keitora_tasks::UserConfig::load_from(&sb.registry()).unwrap();
        let mut worktrees = Vec::new();
        for pref in user.projects.values() {
            let config = keitora_tasks::effective_config(pref, &sb.path_roots()).unwrap();
            for wt in config.worktrees() {
                let dir =
                    keitora_core::projects::open::configured_worktree_path(&config, &wt).unwrap();
                if dir.is_dir() {
                    keitora_core::hooks::claude::install_hooks_for(&dir, &gone_bin);
                    worktrees.push(dir);
                }
            }
        }
        assert!(!worktrees.is_empty());
        let agy = sb.user().join(".gemini").join("config").join("hooks.json");
        std::fs::create_dir_all(agy.parent().unwrap()).unwrap();
        keitora_core::hooks::antigravity::apply_hooks_at(
            &agy,
            cfg!(windows),
            Some(&gone_bin),
            true,
        )
        .unwrap();
        // The app's own CLI (never run).
        let app_bin = tmp.path().join("app").join("keitora-cli.exe");
        std::fs::create_dir_all(app_bin.parent().unwrap()).unwrap();
        std::fs::write(&app_bin, b"stand-in").unwrap();
        // A hook names only a runnable binary: on Unix, one with its execute bit.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&app_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let env = vec![
            ("KEITORA_HOME", sb.home().into_os_string()),
            ("KEITORA_CONFIG_HOME", sb.config_home().into_os_string()),
            ("USERPROFILE", sb.user().into_os_string()),
            ("HOME", sb.user().into_os_string()),
            ("LOCALAPPDATA", local.clone().into_os_string()),
        ];
        World {
            sb,
            local,
            env,
            worktrees,
            gone_bin,
            app_bin: app_bin.to_string_lossy().into_owned(),
            agy,
            _tmp: tmp,
        }
    }

    fn env(&self) -> impl Fn(&str) -> Option<OsString> + '_ {
        move |k| {
            self.env
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.clone())
        }
    }

    fn data(&self) -> PathBuf {
        self.local.join(brand::MAIN.app_id)
    }

    fn data_dir(&self) -> DataDir {
        DataDir::Local { dir: self.data() }
    }

    fn sources(&self) -> Sources {
        let mut s = Sources::resolve(&self.env());
        // The webview folder on every OS (resolve picks it only on Windows).
        s.webview2 = Some(webview2_dir(&self.local, brand::MAIN.app_id));
        s
    }

    fn run(&self) -> Option<Started> {
        let probe = SocketProbe::for_keitora_home(&self.sb.home());
        run(&self.data(), &self.sources(), Some(&probe))
    }

    fn rewrite(&self) -> Result<HookRewrite, String> {
        keitora_live::hooks::rewrite_all_for_tests(
            &self.sb.registry(),
            Some(self.app_bin.clone()),
            None,
            Some(self.agy.clone()),
        )
    }

    /// Every file the desktop app owns that the migration reads: its Keitora home, the
    /// registry and its webview folder, with their bytes.
    fn desktop_files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut out = BTreeMap::new();
        for root in [
            self.sb.home(),
            self.sb.config_home(),
            self.local.join(brand::MAIN.app_id).join("EBWebView"),
        ] {
            files(&root, &mut out);
        }
        out
    }
}

fn files(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else {
            out.insert(p.clone(), std::fs::read(&p).unwrap());
        }
    }
}

fn json_at(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn resume_row(data: &Path, worktree: &str) -> Option<keitora_tasks::ResumeRow> {
    let db = keitora_core::run::DataLayout::new(data).resume_db;
    let store = keitora_tasks::LocalStore::open_read_only(&db.to_string_lossy()).unwrap();
    store.resume_get("proj", worktree).unwrap()
}

/// Every hook command in a Claude settings file.
fn commands(file: &Path) -> Vec<String> {
    let v = json_at(file);
    let mut out = Vec::new();
    for entries in v["hooks"].as_object().into_iter().flat_map(|m| m.values()) {
        for e in entries.as_array().into_iter().flatten() {
            for h in e["hooks"].as_array().into_iter().flatten() {
                out.extend(h["command"].as_str().map(str::to_string));
            }
        }
    }
    out
}

/// A hook names its binary with forward slashes on Windows.
fn named(p: &str) -> String {
    p.replace('\\', "/")
}

fn step<'a>(started: &'a Started, name: &str) -> &'a str {
    &started
        .steps
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no step {name}: {:?}", started.steps))
        .1
}

#[test]
fn a_first_run_carries_everything_over_and_a_second_is_a_no_op() {
    let w = World::new();
    // A killed earlier run's leftovers: a stale write-ahead log beside the next copy.
    let stale = w.data().join(SCRATCH).join("resume");
    std::fs::create_dir_all(&stale).unwrap();
    std::fs::write(stale.join("resume.db-wal"), b"stale frames").unwrap();
    let before = w.desktop_files();
    let mut started = w.run().expect("the first run runs");
    assert!(started.hooks_pending);
    let data = w.data();

    // The resume store got the desktop app's rows.
    assert_eq!(
        resume_row(&data, "alpha")
            .and_then(|r| r.session_id)
            .as_deref(),
        Some("c-1")
    );
    assert_eq!(
        resume_row(&data, "bravo")
            .and_then(|r| r.session_id)
            .as_deref(),
        Some("c-2")
    );
    assert!(
        step(&started, "resume").contains("2 imported"),
        "{started:?}"
    );

    // The webview's prefs in both state files.
    for name in [state_file::LIVE_FILE_NAME, state_file::FILE_NAME] {
        let v = json_at(&data.join(name));
        assert_eq!(v["theme"], "nord", "{name}: {v}");
        assert_eq!(v["termFontSize"], json!(15.0), "{name}");
        assert_eq!(v["boardShowDone"], json!(true), "{name}");
        assert_eq!(v["diffSbs"], json!(false), "{name}");
        assert_eq!(v["expanded"], json!(["proj"]), "{name}");
        assert!(
            v.get("inspectorCollapsed").is_none(),
            "an invalid value is skipped"
        );
    }
    assert!(step(&started, "prefs").contains("invalid, skipped: keitora:inspectorCollapsed"));

    // A plain launch of the installed build opens the projects by itself.
    assert!(crate::shell::home::applies(true, true));

    // The pane map is not bindings; the herdr server is left alone.
    assert!(step(&started, "keymap").contains("pane map"));
    assert!(step(&started, "herdr").contains("left alone"));

    // The hooks, in the second phase.
    let outcome = started.finish_hooks(|| w.rewrite()).unwrap();
    assert!(outcome.contains("Antigravity file written"), "{outcome}");
    for wt in &w.worktrees {
        let cmds = commands(&wt.join(".claude").join("settings.local.json"));
        assert!(
            cmds.iter().all(|c| !c.contains(&named(&w.gone_bin))),
            "{cmds:?}"
        );
        assert!(
            cmds.iter().any(|c| c.contains(&named(&w.app_bin))),
            "{cmds:?}"
        );
    }
    assert!(!std::fs::read_to_string(&w.agy)
        .unwrap()
        .contains("old-install"));
    assert_eq!(started.finish_hooks(|| panic!("run twice")), None);

    // Nothing of the desktop app's changed.
    assert_eq!(w.desktop_files(), before);
    assert!(!data.join(SCRATCH).exists(), "scratch removed");
    let log = std::fs::read_to_string(data.join(LOG)).unwrap();
    assert!(
        log.contains("resume: 2 rows") && log.contains("hooks: "),
        "{log}"
    );
    let marker = json_at(&data.join(MARKER));
    assert_eq!(marker["version"], json!(1));
    assert!(marker["hooks"].as_str().unwrap().contains("worktrees"));

    // A second start: nothing runs, nothing changes.
    let mut after = BTreeMap::new();
    files(&data, &mut after);
    assert!(w.run().is_none());
    let mut again = BTreeMap::new();
    files(&data, &mut again);
    assert_eq!(after, again);
}

#[test]
fn data_the_app_already_has_wins() {
    let w = World::new();
    let data = w.data();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join(state_file::LIVE_FILE_NAME),
        r#"{"theme":"light","termFontSize":20}"#,
    )
    .unwrap();
    {
        let db = keitora_core::run::DataLayout::new(&data).resume_db;
        fixtures::resume_db(&db, &[("proj", "alpha", "mine-1")]);
    }
    let started = w.run().unwrap();
    let live = json_at(&data.join(state_file::LIVE_FILE_NAME));
    assert_eq!(live["theme"], "light");
    assert_eq!(live["termFontSize"], json!(20));
    assert_eq!(
        live["diffSbs"],
        json!(false),
        "an absent key still comes over"
    );
    assert_eq!(
        resume_row(&data, "alpha")
            .and_then(|r| r.session_id)
            .as_deref(),
        Some("mine-1")
    );
    assert!(
        step(&started, "resume").contains("1 imported, 1 kept"),
        "{started:?}"
    );
}

#[test]
fn a_corrupt_source_is_skipped_and_logged_and_the_rest_comes_over() {
    let w = World::new();
    let resume = w.sb.home().join("herdr").join("resume.db");
    std::fs::write(&resume, b"definitely not an sqlite database file").unwrap();
    std::fs::write(
        webview2_dir(&w.local, brand::MAIN.app_id).join("000009.ldb"),
        b"garbage",
    )
    .unwrap();
    // The app's own state file is unreadable: it is left alone, never started over.
    let data = w.data();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join(state_file::FILE_NAME), b"[broken").unwrap();
    let before = w.desktop_files();
    let started = w.run().unwrap();
    assert!(
        step(&started, "resume").starts_with("failed: "),
        "{started:?}"
    );
    let prefs = step(&started, "prefs");
    assert!(prefs.contains("unreadable, skipped: 000009.ldb"), "{prefs}");
    assert!(prefs.contains("left alone"), "{prefs}");
    assert_eq!(
        std::fs::read(data.join(state_file::FILE_NAME)).unwrap(),
        b"[broken"
    );
    assert_eq!(
        json_at(&data.join(state_file::LIVE_FILE_NAME))["theme"],
        "nord"
    );
    let log = std::fs::read_to_string(data.join(LOG)).unwrap();
    assert!(log.contains("resume: failed"), "{log}");
    assert!(
        data.join(MARKER).is_file(),
        "a failure still writes the marker"
    );
    assert_eq!(w.desktop_files(), before);
}

#[test]
fn pending_hooks_run_on_a_later_start_and_a_failed_rewrite_never_loops() {
    let w = World::new();
    let first = w.run().unwrap();
    assert!(first.hooks_pending);
    drop(first); // the real projects didn't start: hooks stay pending
    let mut later = w.run().expect("only the hooks are left");
    assert!(later.steps.is_empty());
    let outcome = later.finish_hooks(|| panic!("a broken rewrite")).unwrap();
    assert_eq!(outcome, "failed: panicked");
    let marker = json_at(&w.data().join(MARKER));
    assert_eq!(marker["hooks"], json!("failed: panicked"));
    assert!(
        marker["steps"]["resume"].is_string(),
        "the first phase kept"
    );
    assert!(w.run().is_none());
}

#[test]
fn the_hooks_wait_for_a_real_home_with_its_lanes_up() {
    assert!(hooks_due(true, false));
    assert!(
        !hooks_due(true, true),
        "an empty real home keeps them pending"
    );
    assert!(!hooks_due(false, false), "any other home too");
    // Pending survives such a start: the next start's first phase hands them on.
    let w = World::new();
    drop(w.run().unwrap());
    assert!(w
        .run()
        .is_some_and(|s| s.hooks_pending && s.steps.is_empty()));
}

#[test]
fn sources_come_from_the_keitora_overrides_and_the_user_folders() {
    let w = World::new();
    let s = Sources::resolve(&w.env());
    assert_eq!(s.keitora_home, Some(w.sb.home()));
    if cfg!(windows) {
        assert_eq!(
            s.webview2,
            Some(webview2_dir(&w.local, "com.keitora.dispatch"))
        );
    }
    let home = w.sb.user();
    let env = w.env();
    let without = |k: &str| if k == "KEITORA_HOME" { None } else { env(k) };
    assert_eq!(
        Sources::resolve(&without).keitora_home,
        Some(home.join(".keitora"))
    );
    let relative = |k: &str| match k {
        "KEITORA_HOME" => Some(OsString::from("relative")),
        _ => None,
    };
    assert_eq!(Sources::resolve(&relative), Sources::default());
}

#[test]
fn only_a_plain_launch_of_the_installed_build_migrates() {
    let w = World::new();
    for (plain, installed) in [(false, true), (true, false), (false, false)] {
        assert!(at_start(&w.data_dir(), plain, installed, &w.env()).is_none());
    }
    assert!(at_start(&DataDir::None(None), true, true, &w.env()).is_none());
    // A throwaway data folder never migrates (it would write real hooks).
    assert!(at_start(&DataDir::Given(w.data()), true, true, &w.env()).is_none());
    // The data folder holds only the webview's own folder: nothing was written.
    let names: Vec<_> = std::fs::read_dir(w.data())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(names, ["EBWebView"], "nothing written");
}

/// A plain launch of the installed build migrates.
#[test]
fn a_plain_launch_of_the_installed_build_migrates_at_start() {
    let w = World::new();
    let started = at_start(&w.data_dir(), true, true, &w.env()).expect("it runs");
    assert!(started.hooks_pending);
    assert!(w.data().join(MARKER).is_file());
    // The desktop app's prefs live in WebView2, which only a Windows launch reads.
    if cfg!(windows) {
        let state = json_at(&w.data().join(state_file::FILE_NAME));
        assert_eq!(state["theme"], "nord");
    }
}

#[test]
fn a_mac_webviews_settings_come_over() {
    let w = World::new();
    let webkit = webkit_dir(&w.sb.user(), brand::MAIN.app_id);
    fixtures::webkit(
        &webkit,
        &[
            ("keitora.theme", "gruvbox"),
            ("keitora:termFontSize", "13"),
            ("keitora:diffSbs", "1"),
            ("unrelated", "x"),
        ],
    );
    let mut before = BTreeMap::new();
    files(&webkit, &mut before);
    let mut sources = w.sources();
    sources.webview2 = None;
    sources.webkit = Some(webkit.clone());
    let probe = SocketProbe::for_keitora_home(&w.sb.home());
    let started = run(&w.data(), &sources, Some(&probe)).expect("the first run runs");
    for name in [state_file::LIVE_FILE_NAME, state_file::FILE_NAME] {
        let v = json_at(&w.data().join(name));
        assert_eq!(v["theme"], "gruvbox", "{name}: {v}");
        assert_eq!(v["termFontSize"], json!(13.0), "{name}");
        assert_eq!(v["diffSbs"], json!(true), "{name}");
    }
    assert!(!step(&started, "prefs").is_empty());
    let mut after = BTreeMap::new();
    files(&webkit, &mut after);
    assert_eq!(before, after, "the webview's files are left as they were");
}
