//! The transfer, switch and agent update on live lanes (the app on real projects, here
//! over a Test home's registry, never the user's): they run through the lane's own
//! launcher and a scripted Codex (nothing is spawned), write the registry only through the
//! narrow write, type an update only as an absolute vetted program in the user's home, and
//! relaunch through the live launch (Antigravity's filling its global hook and trust files,
//! here the test's own, first). With the permission to drive too, a driver's swap is
//! confirmed in the app and runs as the same live transfer.

use keitora_surfaces::{AgentUpdates as _, Events as _, Sessions as _};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use keitora_core::resume::{agent_args, AgentArgsOpts, ResumeDecision};
use keitora_core::transfer::{ChildEnv, RegistryWrite};
use keitora_surfaces::transfer::TransferOutcome as ModelOutcome;
use keitora_surfaces::CliKind;
use keitora_tasks::CliKind as TasksCli;

use super::launcher::{FakeLauncher as LaneLauncher, LiveAgentLauncher, RealCliLauncher};
use super::*;
use crate::flows::fakes::FakeLauncher as CodexFake;
use crate::flows::FlowParts;
use crate::test_util::wait_until;

const THREAD: &str = "live-thread-1";

/// A live backend on real projects over a Test home's registry, and what a test reads.
struct Rig {
    // First, so it stops before the folders it reads are deleted.
    b: Live,
    tmp: tempfile::TempDir,
    th: keitora_test_home::TempHome,
    host: Arc<FakeHost>,
    lanes: Arc<LaneLauncher>,
    codex: Arc<CodexFake>,
}

/// How a test's [`Rig`] is built.
struct Opts<'a> {
    /// The lanes' agents' launcher, given the test's temp folder; `None` answers
    /// `<tmp>\live-bin\<cli>.exe` (empty files, never run; Antigravity's too).
    launcher: &'a dyn Fn(&Path) -> Option<Arc<dyn LiveAgentLauncher>>,
    /// The app's `PATH`, given the test's temp folder.
    app_path: &'a dyn Fn(&Path) -> String,
    /// The user's own `status.db` is `<tmp>\status.db` (missing until a test makes an app
    /// hold it); else there is none to read (which reads as an app that may run).
    status: bool,
    /// The user's home folder as the app finds it.
    user_home: UserHome<'a>,
    /// The user's `status.db` at `<tmp>\status.db`, `DRIVER` bound to drive `W`, and an app
    /// that confirms swaps.
    drive: bool,
}

/// The user's home folder as a test's app finds it.
#[derive(Clone, Copy)]
enum UserHome<'a> {
    /// `<tmp>\user`.
    Tmp,
    /// This folder.
    At(&'a str),
    /// None found (so no Claude projects folder either).
    Missing,
}

fn default_launcher(_: &Path) -> Option<Arc<dyn LiveAgentLauncher>> {
    None
}

fn default_path(_: &Path) -> String {
    APP_PATH.into()
}

/// The app's own `PATH`.
const APP_PATH: &str = if cfg!(unix) {
    "/t/tools/bin:/usr/bin"
} else {
    r"D:\tools\bin;C:\Windows\System32"
};

/// An npm install's file for `name`: `<name>.cmd`, on Unix a script.
fn shim(name: &str) -> String {
    format!("{name}{}", if cfg!(unix) { "" } else { ".cmd" })
}

/// What a [`shim`] holds, executable.
fn write_shim(path: &Path) {
    keitora_core::hooks::claude::write_executable(path, "#!/usr/bin/env node\n");
}

impl Default for Opts<'_> {
    fn default() -> Self {
        Opts {
            launcher: &default_launcher,
            app_path: &default_path,
            status: false,
            user_home: UserHome::Tmp,
            drive: false,
        }
    }
}

impl Rig {
    /// As [`Opts::default`].
    fn new() -> Rig {
        Rig::build(Opts::default())
    }

    /// [`Rig::new`] with the lanes' agents launched by `launcher(tmp)` when it answers one.
    fn with(launcher: &dyn Fn(&Path) -> Option<Arc<dyn LiveAgentLauncher>>) -> Rig {
        Rig::build(Opts {
            launcher,
            ..Opts::default()
        })
    }

    /// A live backend as `opts` says.
    fn build(opts: Opts<'_>) -> Rig {
        let Opts {
            launcher,
            app_path,
            status,
            user_home,
            drive,
        } = opts;
        let status = status || drive;
        let tmp = tempfile::TempDir::new().unwrap();
        let th = keitora_test_home::TestHome::temp(&World::standard());
        let user = tmp.path().join("user");
        let projects = user.join(".claude").join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        let bin = tmp.path().join("live-bin");
        std::fs::create_dir_all(&bin).unwrap();
        for f in ["claude", "codex", "agy"].map(keitora_test_home::exe_name) {
            keitora_core::hooks::claude::write_executable(&bin.join(f), "");
        }
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let dirs = crate::real::LiveDirs {
            user_home: match user_home {
                UserHome::Tmp => Some(user.clone()),
                UserHome::At(h) => Some(PathBuf::from(h)),
                UserHome::Missing => None,
            },
            status_db: status.then(|| tmp.path().join("status.db")),
            ..Default::default()
        };
        let home = Home::on_dirs(
            th.registry(),
            dirs,
            &data,
            crate::real::HostEnv::for_tests(),
        )
        .unwrap();
        let keitora = hook_bin(tmp.path());
        std::fs::create_dir_all(keitora.parent().unwrap()).unwrap();
        keitora_core::hooks::claude::write_executable(&keitora, "");
        let keitora = keitora.display().to_string();
        let agy = agy_targets(tmp.path());
        let hook_live: crate::sessions::HookLive = Arc::new(move || crate::hooks::LivePaths {
            on_path: Some(keitora.clone()),
            agy: Some(agy.clone()),
            ..Default::default()
        });
        let host = Arc::new(FakeHost::with_claude_projects(projects));
        let lanes = Arc::new(LaneLauncher::new(bin));
        let live_launcher: Arc<dyn LiveAgentLauncher> = match launcher(tmp.path()) {
            Some(l) => l,
            None => lanes.clone(),
        };
        let tuning = SessionTuning {
            hook_live,
            live_launcher,
            ..fake::quick_tuning(Arc::default())
        };
        let codex = Arc::new(CodexFake::new(THREAD));
        let app_env: Vec<(String, OsString)> = vec![
            ("PATH".into(), app_path(tmp.path()).into()),
            ("USERPROFILE".into(), user.clone().into()),
            ("APPDATA".into(), user.join("roaming").into()),
            ("LOCALAPPDATA".into(), user.join("local").into()),
            ("CODEX_HOME".into(), tmp.path().join("codex-home").into()),
            ("TEMP".into(), user.join("tmp").into()),
            ("TMP".into(), user.join("tmp").into()),
            ("ProgramFiles(x86)".into(), r"C:\Program Files (x86)".into()),
            ("USERDOMAIN".into(), "WORKGROUP".into()),
            ("NUMBER_OF_PROCESSORS".into(), "8".into()),
            // A Mac's own.
            ("HOME".into(), user.clone().into()),
            ("USER".into(), "me".into()),
            ("TMPDIR".into(), user.join("tmp").into()),
            ("LANG".into(), "en_US.UTF-8".into()),
            ("HTTPS_PROXY".into(), "http://proxy.example.com".into()),
            // Never passed on.
            ("HERDR_SOCKET_PATH".into(), r"\\.\pipe\x".into()),
            ("KEITORA_HOME".into(), r"D:\scratch\k".into()),
            ("CLAUDE_CODE_ENTRYPOINT".into(), "cli".into()),
        ];
        let b = Live::with_flow_parts(
            home,
            Arc::new(RecordingOpener::default()),
            crate::real::tests::settings::parts(Arc::default()),
            Some(HostParts::of(host.clone())),
            FlowParts {
                panes: None,
                launcher: codex.clone(),
                reader: None,
                app_env: Some(app_env),
            },
            tuning,
        );
        block_on(b.wait_for_sessions()).unwrap();
        if drive {
            th.bind_drive("proj", DRIVER, W, 0).unwrap();
            block_on(b.drive_swaps_confirmed_here()).unwrap();
        }
        Rig {
            tmp,
            th,
            host,
            lanes,
            codex,
            b,
        }
    }

    fn exe(&self, cli: TasksCli) -> PathBuf {
        pane_io::cli_exe(&self.tmp.path().join("live-bin"), cli)
    }

    fn registry(&self) -> Vec<u8> {
        std::fs::read(self.th.registry()).unwrap()
    }

    fn user(&self) -> UserConfig {
        UserConfig::load_from(&self.th.registry()).unwrap()
    }

    fn config(&self) -> keitora_tasks::ProjectConfig {
        self.user()
            .project_config_by_name(P, &self.th.path_roots())
            .unwrap()
    }

    fn entry(&self) -> keitora_tasks::WorktreeEntry {
        self.config()
            .worktree_entry(W)
            .unwrap_or_else(|| keitora_tasks::WorktreeEntry::name_only(W))
    }

    /// The registry with `W`'s entry as `old` again, as this build saves it.
    fn with_entry(&self, old: &keitora_tasks::WorktreeEntry) -> Vec<u8> {
        let mut user = self.user();
        let list = user
            .projects
            .get_mut("proj")
            .unwrap()
            .worktrees
            .as_mut()
            .unwrap();
        let at = list.iter().position(|e| e.name == W).unwrap();
        list[at] = old.clone();
        let out = self.tmp.path().join("restored.toml");
        #[allow(clippy::disallowed_methods)] // a test's own copy
        user.save_to(&out).unwrap();
        std::fs::read(out).unwrap()
    }

    /// `W`'s run line for `cli` as the live launch runs it.
    fn line(&self, cli: TasksCli, decision: &ResumeDecision) -> String {
        let autonomy = keitora_tasks::resolve_autonomy(cli, Some(&self.config()), &self.user());
        let words = agent_args(
            cli,
            decision,
            &AgentArgsOpts {
                autonomy,
                hook_trust: true,
            },
        );
        std::iter::once(self.exe(cli).display().to_string())
            .chain(words)
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn scratch(&self) -> PathBuf {
        self.tmp.path().join("data").join("transfer")
    }

    /// The global Antigravity files this home's live launches fill.
    fn agy(&self) -> keitora_core::hooks::fill::AgyTargets {
        agy_targets(self.tmp.path())
    }

    /// `W`'s live lane folder, as the sessions hold it.
    fn lane_dir(&self) -> PathBuf {
        let paths = self.b.sessions_for_test().unwrap().paths().clone();
        let lanes = &paths.lanes;
        lanes
            .iter()
            .find(|l| l.key == "proj" && l.worktree == W)
            .unwrap_or_else(|| panic!("no lane {W}: {lanes:?}"))
            .dir
            .clone()
    }
}

/// The global Antigravity files a live launch's hooks fill: under `<tmp>\gemini`, never the
/// user's.
fn agy_targets(tmp: &Path) -> keitora_core::hooks::fill::AgyTargets {
    let base = tmp.join("gemini");
    keitora_core::hooks::fill::AgyTargets {
        hooks_file: base.join("config").join("hooks.json"),
        trust_file: base.join("antigravity-cli").join("settings.json"),
    }
}

/// The `keitora` a live launch's hooks name: `<tmp>\hook-bin\keitora.exe`.
fn hook_bin(tmp: &Path) -> PathBuf {
    tmp.join("hook-bin")
        .join(keitora_test_home::exe_name("keitora"))
}

/// `W` set to `cli` in the test registry, with an explicit worktree list (as a desktop
/// app that ran it leaves the registry).
fn seed(l: &Rig, cli: TasksCli) {
    #[allow(clippy::disallowed_methods)] // the Test home's own registry
    keitora_core::transfer::persist::persist_worktree_cli_at(
        &l.th.registry(),
        &l.config(),
        W,
        cli,
        keitora_tasks::ProviderIds::keep(),
    )
    .unwrap();
}

fn refused<T: std::fmt::Debug>(r: Result<T, BackendError>) -> String {
    match r {
        Err(BackendError::Unavailable(m)) => m,
        other => panic!("not refused: {other:?}"),
    }
}

/// A live switch (here from Antigravity, which never ran on the lane, to Codex) vets the
/// target through the lane's launcher, writes only the lane's `cli` and ids (the rest of
/// the registry byte for byte as it was), and the relaunch starts Codex fresh.
#[test]
fn a_live_switch_writes_only_the_lane_s_agent_and_relaunches_it_fresh() {
    let l = Rig::new();
    seed(&l, TasksCli::Antigravity);
    let old = l.entry();
    let before = l.registry();
    let out = block_on(l.b.transfer(
        P,
        W,
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Switch,
        None,
    ))
    .unwrap();
    assert_eq!(
        out,
        ModelOutcome::Switched {
            from: CliKind::Antigravity,
            to: CliKind::Codex
        }
    );
    let entry = l.entry();
    assert_eq!(entry.cli, Some(TasksCli::Codex));
    assert_eq!(l.with_entry(&old), before, "only the lane's agent and ids");
    let asked = l.lanes.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(
        (
            asked[0].0,
            asked[0].1.key.as_str(),
            asked[0].1.worktree.as_str()
        ),
        (TasksCli::Codex, "proj", W)
    );
    assert!(l.codex.calls().is_empty(), "a switch runs no Codex");
    block_on(l.b.session_launch(P, W, true)).unwrap();
    assert_eq!(
        last_run(&l.host),
        l.line(TasksCli::Codex, &ResumeDecision::Fresh)
    );
}

/// A live switch runs no Codex, so it needs neither the Codex home nor the Claude projects
/// folder: with no user home found (and so no Claude projects folder), it still switches.
#[test]
fn a_live_switch_needs_no_codex_home_or_claude_projects() {
    let l = Rig::build(Opts {
        user_home: UserHome::Missing,
        ..Opts::default()
    });
    seed(&l, TasksCli::Antigravity);
    let out = block_on(l.b.transfer(
        P,
        W,
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Switch,
        None,
    ))
    .unwrap();
    assert_eq!(
        out,
        ModelOutcome::Switched {
            from: CliKind::Antigravity,
            to: CliKind::Codex
        }
    );
    assert_eq!(l.entry().cli, Some(TasksCli::Codex));
    assert!(l.codex.calls().is_empty());
}

/// Claude -> Codex on a live lane: the import runs the Codex the lane's launcher vetted,
/// held, under the filtered exact env (the system variables, `PATH` with Codex's folder
/// first, the profile folders and `CODEX_HOME`; nothing else), with its scratch in the
/// run's data folder and Codex's home from `CODEX_HOME`. The registry gets Codex and the
/// thread through the narrow write, and the relaunch resumes the thread. Then Codex ->
/// Claude: the summary runs the same way, and the summary is typed into the relaunched
/// Claude once; no other line is.
#[test]
fn a_live_round_trip_runs_the_vetted_codex_and_types_only_its_own_summary() {
    let l = Rig::new();
    seed(&l, TasksCli::Claude);
    block_on(l.b.session_launch(P, W, false)).unwrap();
    let old = l.entry();
    let before = l.registry();

    let out = block_on(l.b.transfer(
        P,
        W,
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    ))
    .unwrap();
    assert_eq!(
        out,
        ModelOutcome::Imported {
            thread_id: THREAD.into()
        }
    );
    let codex = l.exe(TasksCli::Codex);
    let handed = l.codex.handed();
    assert!(handed.iter().any(|h| h.call == "spawn"), "{handed:?}");
    for h in &handed {
        assert_eq!(h.exe, codex, "{h:?}");
        assert_eq!(h.scratch, l.scratch());
        assert_eq!(h.registry_write, RegistryWrite::Narrow);
        assert_eq!(h.codex_home, l.tmp.path().join("codex-home"));
        let ChildEnv::Exact(vars) = &h.env else {
            panic!("an exact env: {:?}", h.env);
        };
        let names: Vec<&str> = vars.iter().map(|(k, _)| k.as_str()).collect();
        const PASSED: &[&str] = &[
            "PATH",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "CODEX_HOME",
            "TEMP",
            "TMP",
            "ProgramFiles(x86)",
            "USERDOMAIN",
            "NUMBER_OF_PROCESSORS",
        ];
        const PASSED_ON_UNIX: &[&str] = &[
            "PATH",
            "HOME",
            "USER",
            "TMPDIR",
            "LANG",
            "HTTPS_PROXY",
            "CODEX_HOME",
        ];
        for name in if cfg!(unix) { PASSED_ON_UNIX } else { PASSED } {
            assert!(names.contains(name), "{names:?}");
        }
        for name in &names {
            assert!(
                !name.starts_with("HERDR_")
                    && !name.starts_with("KEITORA_")
                    && !name.starts_with("CLAUDE_CODE_"),
                "{names:?}"
            );
            assert!(
                crate::flows::guard::LIVE_SYSTEM_VARS.contains(name)
                    || crate::flows::guard::LIVE_CHILD_VARS.contains(name)
                    || *name == "PATH",
                "{name}"
            );
        }
        let path = &vars.iter().find(|(k, _)| k == "PATH").unwrap().1;
        assert_eq!(
            path.to_string_lossy(),
            format!(
                "{}{}{APP_PATH}",
                codex.parent().unwrap().display(),
                if cfg!(unix) { ':' } else { ';' }
            )
        );
    }
    let entry = l.entry();
    assert_eq!(entry.cli, Some(TasksCli::Codex));
    assert_eq!(entry.codex_thread_id.as_deref(), Some(THREAD));
    let mut back = entry.clone();
    back.cli = old.cli;
    back.codex_thread_id = old.codex_thread_id.clone();
    back.claude_session_id = old.claude_session_id.clone();
    assert_eq!(back, old, "only the lane's agent and ids changed");
    assert_ne!(l.registry(), before);
    block_on(l.b.session_restart(P, W, false)).unwrap();
    assert_eq!(
        last_run(&l.host),
        l.line(
            TasksCli::Codex,
            &ResumeDecision::Resume {
                cli: TasksCli::Codex,
                id: THREAD.into()
            }
        )
    );
    block_on(l.b.transfer_settled(P, W)).unwrap();

    // Codex -> Claude.
    l.host.clear();
    let out = block_on(l.b.transfer(
        P,
        W,
        CliKind::Claude,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    ))
    .unwrap();
    assert_eq!(out, ModelOutcome::Done);
    assert_eq!(l.entry().cli, Some(TasksCli::Claude));
    let summary = l.codex.handed().into_iter().find(|h| h.call == "summary");
    assert_eq!(summary.map(|h| h.exe), Some(codex.clone()));
    // Nothing runs in the lane yet: retryable, nothing typed.
    let m = refused(block_on(l.b.inject_handoff_summary(P, W)));
    assert!(m.ends_with("isn't running"), "{m}");
    block_on(l.b.session_restart(P, W, false)).unwrap();
    assert!(last_run(&l.host).starts_with(&l.exe(TasksCli::Claude).display().to_string()));
    assert!(block_on(l.b.inject_handoff_summary(P, W)).unwrap());
    let sent = l.host.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        sent[0].1.starts_with("Resuming from a Codex session"),
        "{sent:?}"
    );
    assert!(!block_on(l.b.inject_handoff_summary(P, W)).unwrap());

    // A summary file this run's move didn't leave is never typed.
    let summary = keitora_core::transfer::HandoffSummary {
        goal: "not ours".into(),
        key_decisions: Vec::new(),
        next_steps: Vec::new(),
        open_files: Vec::new(),
        notes: String::new(),
    };
    keitora_core::transfer::handoff::write_handoff_summary(&l.scratch(), P, W, &summary).unwrap();
    assert!(!block_on(l.b.inject_handoff_summary(P, W)).unwrap());
    assert_eq!(l.host.sent().len(), 1, "no other line");
}

/// A failed flow's message: `Failed`, never a retryable refusal.
fn failed<T: std::fmt::Debug>(r: Result<T, BackendError>) -> String {
    match r {
        Err(BackendError::Failed(m)) => m,
        other => panic!("not failed: {other:?}"),
    }
}

/// A live switch to Antigravity vets agy through the lane's launcher and writes only the
/// lane's `cli` and ids (nothing global yet). The relaunch then fills Antigravity's global
/// hook key (naming the live `keitora`) and the lane's workspace trust before any pane is
/// made (a create the gate refuses still finds both written, and no run), writes no worktree
/// hook file, and runs agy's own line fresh.
#[test]
fn a_live_switch_to_antigravity_fills_its_hook_and_trust_before_the_relaunch() {
    let l = Rig::new();
    seed(&l, TasksCli::Claude);
    let old = l.entry();
    let before = l.registry();
    let out = block_on(l.b.transfer(
        P,
        W,
        CliKind::Antigravity,
        keitora_surfaces::transfer::TransferMode::Switch,
        None,
    ))
    .unwrap();
    assert_eq!(
        out,
        ModelOutcome::Switched {
            from: CliKind::Claude,
            to: CliKind::Antigravity
        }
    );
    assert_eq!(l.entry().cli, Some(TasksCli::Antigravity));
    assert_eq!(l.with_entry(&old), before, "only the lane's agent and ids");
    let asked: Vec<_> = l
        .lanes
        .asked()
        .into_iter()
        .map(|(cli, lane)| (cli, lane.key, lane.worktree))
        .collect();
    assert_eq!(
        asked,
        [(TasksCli::Antigravity, "proj".to_string(), W.to_string())]
    );
    assert!(l.codex.calls().is_empty(), "a switch runs no Codex");
    let agy = l.agy();
    assert!(
        !agy.hooks_file.exists() && !agy.trust_file.exists(),
        "the switch itself writes nothing global"
    );

    let gate = "the live herdr already has a pane there (p1)";
    *keitora_core::locks::lock(&l.host.refuse_create) = Some(HostError::Refused(gate.into()));
    l.host.clear();
    let m = refused(block_on(l.b.session_launch(P, W, true)));
    assert!(m.contains(gate), "{m}");
    assert!(l.host.runs().is_empty(), "{:?}", l.host.calls());
    let hooks = std::fs::read_to_string(&agy.hooks_file).unwrap();
    let named = hook_bin(l.tmp.path())
        .display()
        .to_string()
        .replace('\\', "/");
    assert!(
        hooks
            .replace("\\\\", "/")
            .replace('\\', "/")
            .contains(&named),
        "names {named}: {hooks}"
    );
    let dir = l.lane_dir();
    let trust: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&agy.trust_file).unwrap()).unwrap();
    assert_eq!(
        trust["trustedWorkspaces"],
        serde_json::json!([dir.to_string_lossy()]),
        "{trust}"
    );
    assert!(
        !dir.join(".claude").join("settings.local.json").exists(),
        "no worktree file for Antigravity"
    );

    *keitora_core::locks::lock(&l.host.refuse_create) = None;
    block_on(l.b.session_launch(P, W, true)).unwrap();
    assert_eq!(
        last_run(&l.host),
        l.line(TasksCli::Antigravity, &ResumeDecision::Fresh)
    );
    assert_eq!(std::fs::read_to_string(&agy.hooks_file).unwrap(), hooks);
}

/// After a live switch to Antigravity, a global hooks file the fill can't read (not JSON)
/// refuses the relaunch before any pane, naming the file; the file is left as it was and the
/// lane stays on Antigravity.
#[test]
fn a_failed_antigravity_hook_fill_refuses_the_relaunch_cleanly() {
    let l = Rig::new();
    seed(&l, TasksCli::Claude);
    block_on(l.b.transfer(
        P,
        W,
        CliKind::Antigravity,
        keitora_surfaces::transfer::TransferMode::Switch,
        None,
    ))
    .unwrap();
    let agy = l.agy();
    std::fs::create_dir_all(agy.hooks_file.parent().unwrap()).unwrap();
    std::fs::write(&agy.hooks_file, "{not json").unwrap();
    l.host.clear();
    for fresh in [true, false] {
        let m = refused(block_on(l.b.session_launch(P, W, fresh)));
        assert!(
            m.contains("hooks could not be written")
                && m.contains(&agy.hooks_file.display().to_string()),
            "{m}"
        );
    }
    assert!(l.host.attempts().is_empty(), "{:?}", l.host.attempts());
    assert!(l.b.session_map().unwrap().get("proj", W).is_none());
    assert_eq!(
        std::fs::read_to_string(&agy.hooks_file).unwrap(),
        "{not json"
    );
    assert_eq!(l.entry().cli, Some(TasksCli::Antigravity));
}

/// A transfer carries a conversation only between Claude and Codex: on a live lane one to
/// or from Antigravity is refused by that pair check, before the launcher is asked for any
/// exe; nothing runs and nothing is written.
#[test]
fn a_live_transfer_with_antigravity_is_refused_before_any_exe_is_vetted() {
    let l = Rig::new();
    seed(&l, TasksCli::Claude);
    let before = l.registry();
    assert_eq!(
        failed(block_on(l.b.transfer(
            P,
            W,
            CliKind::Antigravity,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None
        ))),
        "transfer isn't supported between Claude and Antigravity; use Switch"
    );
    assert_eq!(l.registry(), before);
    seed(&l, TasksCli::Antigravity);
    let before = l.registry();
    for to in [CliKind::Codex, CliKind::Claude] {
        let m = failed(block_on(l.b.transfer(
            P,
            W,
            to,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        )));
        assert!(
            m.starts_with("transfer isn't supported between Antigravity and"),
            "{m}"
        );
    }
    assert!(l.lanes.asked().is_empty(), "{:?}", l.lanes.asked());
    assert!(l.codex.calls().is_empty());
    assert_eq!(l.registry(), before);
}

/// A target the lane's launcher doesn't vet (here: no Codex found anywhere) refuses the
/// transfer and the switch with the launcher's own reason: nothing runs, nothing written.
#[test]
fn a_target_the_launcher_refuses_refuses_the_flow() {
    let none: Arc<dyn LiveAgentLauncher> = Arc::new(RealCliLauncher::new(
        Arc::new(|_| None),
        Vec::new(),
        crate::sessions::fake::build_rules().flavor(),
    ));
    let l = Rig::with(&|_| Some(none.clone()));
    seed(&l, TasksCli::Antigravity);
    let before = l.registry();
    let want = "codex wasn't found: set its path in Settings";
    assert_eq!(
        refused(block_on(l.b.transfer(
            P,
            W,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Switch,
            None
        ))),
        want
    );
    seed(&l, TasksCli::Claude);
    let seeded = l.registry();
    assert_eq!(
        refused(block_on(l.b.transfer(
            P,
            W,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None
        ))),
        want
    );
    assert!(l.codex.calls().is_empty());
    assert_eq!(l.registry(), seeded);
    assert_ne!(before, seeded);
}

/// A Codex the lane's launcher answers from a folder no user CLI lies in (here the run's own
/// data folder) fails the flow's own vet: refused before it runs, nothing written.
#[test]
fn a_codex_in_a_forbidden_folder_never_runs() {
    let l = Rig::with(&|tmp| {
        let bin = tmp.join("data").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for f in ["claude", "codex"].map(keitora_test_home::exe_name) {
            keitora_core::hooks::claude::write_executable(&bin.join(f), "");
        }
        Some(Arc::new(LaneLauncher::new(bin)))
    });
    seed(&l, TasksCli::Claude);
    let before = l.registry();
    let m = refused(block_on(l.b.transfer(
        P,
        W,
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    )));
    assert!(m.contains("which holds no user CLI"), "{m}");
    assert!(l.codex.calls().is_empty());
    assert_eq!(l.registry(), before);
}

// ── The agent update ─────────────────────────────────────────────────────────

const CODEX_NPM_LINE: &str = "install -g @openai/codex@latest";

/// No `PATH` for the app.
fn no_path(_: &Path) -> String {
    String::new()
}

/// A live backend whose lanes' Codex and Claude are npm shims in `<tmp>\nodejs` (the npm
/// install shape) with `npm.cmd` beside them, and no app holding the user's `status.db`.
fn npm_live() -> Rig {
    Rig::build(Opts {
        launcher: &|tmp| {
            let dir = tmp.join("nodejs");
            std::fs::create_dir_all(&dir).unwrap();
            for f in ["codex", "claude", "npm"].map(shim) {
                write_shim(&dir.join(f));
            }
            Some(Arc::new(LaneLauncher::with_cmd_shims(dir)))
        },
        app_path: &no_path,
        status: true,
        ..Opts::default()
    })
}

/// The line a live `cmd` update pane (on Unix, a `zsh` one) is typed for `program` and `args`.
fn update_line(program: &Path, args: &str) -> String {
    if cfg!(unix) {
        return format!(
            "'{}' {args}; echo \"__KEITORA_AGENT_UPDATE_DONE:$?\"",
            program.display()
        );
    }
    format!(
        "\"{}\" {args} & call echo __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%",
        program.display()
    )
}

/// The lines typed into any pane.
fn typed(l: &Rig) -> Vec<String> {
    l.host.sent().into_iter().map(|(_, t)| t).collect()
}

/// Wait (bounded) for the run to end: the tracker no longer reports one running.
fn until_run_ends(l: &Rig) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while block_on(l.b.agent_updates_status())
        .unwrap()
        .running
        .is_some()
    {
        assert!(std::time::Instant::now() < until, "the run never ended");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// A live Codex npm install: the stop closes the lane's Codex, the run opens a plain shell
/// in the user's home with the lanes' own pane variables, types the npm beside the lane's
/// install by its absolute path with exactly the update's arguments, the sentinel completes
/// it, and the restart relaunches Codex on the lane through the live launch.
#[test]
fn a_live_update_runs_the_lane_s_own_npm_in_the_home_and_restarts_the_lane() {
    let l = npm_live();
    seed(&l, TasksCli::Codex);
    block_on(l.b.session_launch(P, W, false)).unwrap();
    let key = keitora_surfaces::agent_updates::UpdateSession {
        project: P.into(),
        worktree: W.into(),
    };
    assert_eq!(
        block_on(l.b.agent_update_live_sessions(CliKind::Codex)).unwrap(),
        std::slice::from_ref(&key)
    );
    assert_eq!(
        block_on(l.b.agent_update_stop(CliKind::Codex)).unwrap(),
        std::slice::from_ref(&key)
    );
    *keitora_core::locks::lock(&l.host.read_answer) =
        Some(Ok("__KEITORA_AGENT_UPDATE_DONE:0\n".into()));
    let plan = block_on(l.b.agent_update_run(CliKind::Codex)).unwrap();
    let user = l.tmp.path().join("user");
    assert_eq!(plan.cwd, user.display().to_string());
    let (cwd, env) = keitora_core::locks::lock(&l.host.last_create)
        .clone()
        .unwrap();
    assert_eq!(cwd, user);
    let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["KEITORA_PANE"], "the lanes' own pane variables");
    let npm = l.tmp.path().join("nodejs").join(shim("npm"));
    assert_eq!(typed(&l), [update_line(&npm, CODEX_NPM_LINE)]);
    until_run_ends(&l);
    assert_eq!(
        block_on(l.b.agent_update_restart(CliKind::Codex)).unwrap(),
        std::slice::from_ref(&key)
    );
    block_on(l.b.session_restart(P, W, false)).unwrap();
    let codex = l.tmp.path().join("nodejs").join(shim("codex"));
    let run = last_run(&l.host);
    assert!(run.starts_with(&codex.display().to_string()), "{run}");
}

/// Claude's own updater runs as the lane's vetted Claude install, by its path.
#[test]
fn a_live_claude_update_runs_the_lane_s_own_install() {
    let l = Rig::build(Opts {
        launcher: &|tmp| {
            let dir = tmp.join("user").join(".local").join("bin");
            std::fs::create_dir_all(&dir).unwrap();
            keitora_core::hooks::claude::write_executable(
                &dir.join(keitora_test_home::exe_name("claude")),
                "",
            );
            Some(Arc::new(LaneLauncher::new(dir)))
        },
        app_path: &no_path,
        status: true,
        ..Opts::default()
    });
    block_on(l.b.agent_update_run(CliKind::Claude)).unwrap();
    let claude = l
        .tmp
        .path()
        .join("user")
        .join(".local")
        .join("bin")
        .join(keitora_test_home::exe_name("claude"));
    assert_eq!(typed(&l), [update_line(&claude, "update")]);
    block_on(l.b.agent_update_close()).unwrap();
}

/// Claude's own updater renames or replaces its own file as it runs: once its line is
/// submitted the update no longer holds that file (the pane never reports it running here,
/// so a hold until it is seen would last [`SEEN_CAP`]).
#[test]
fn a_live_claude_update_lets_go_of_the_program_once_submitted() {
    let l = Rig::build(Opts {
        launcher: &|tmp| {
            let dir = tmp.join("user").join(".local").join("bin");
            std::fs::create_dir_all(&dir).unwrap();
            keitora_core::hooks::claude::write_executable(
                &dir.join(keitora_test_home::exe_name("claude")),
                "",
            );
            Some(Arc::new(LaneLauncher::new(dir)))
        },
        app_path: &no_path,
        status: true,
        ..Opts::default()
    });
    let claude = l.tmp.path().join("user").join(".local").join("bin");
    let (exe, old) = (
        claude.join(keitora_test_home::exe_name("claude")),
        claude.join("claude.old.exe"),
    );
    let started = std::time::Instant::now();
    let renamed = std::thread::scope(|s| {
        let watcher = s.spawn(|| {
            // Wait for the line, then rename the program as its updater would.
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while typed(&l).is_empty() && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                if std::fs::rename(&exe, &old).is_ok() {
                    return Some(started.elapsed());
                }
                if std::time::Instant::now() >= until {
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        });
        block_on(l.b.agent_update_run(CliKind::Claude)).unwrap();
        watcher.join().unwrap()
    });
    let at = renamed.expect("the program can be renamed once its line is submitted");
    assert!(at < pane_io::SEEN_CAP, "{at:?}");
    std::fs::rename(&old, &exe).unwrap();
    block_on(l.b.agent_update_close()).unwrap();
}

/// How a test's npm on the app's `PATH` is set up.
#[derive(Clone, Copy, PartialEq, Debug)]
enum PathNpm {
    /// None at all.
    Missing,
    /// The Node installer's: `npm.cmd` in `<tmp>\nodejs`, its builtin npmrc putting global
    /// packages in `${APPDATA}\npm`, where the lanes' Codex is.
    Installer,
    /// The same npm with no npmrc: it installs beside itself, not where the lanes' Codex is.
    OtherPrefix,
}

/// Where an npm whose prefix is `prefix` puts a CLI (and lies itself): `<prefix>`, on Unix
/// `<prefix>/bin`.
fn npm_bin(prefix: &Path) -> PathBuf {
    match cfg!(unix) {
        true => prefix.join("bin"),
        false => prefix.to_path_buf(),
    }
}

/// With no npm beside the install, the npm on the app's `PATH` (a quoted entry too; never a
/// relative one) runs by its path, but only when it installs where the lanes' install is:
/// one that would update another install is refused with the reason, and with none found
/// the bare name is refused. No pane opens for a refusal.
#[test]
fn a_live_update_runs_a_path_npm_only_for_the_lanes_own_install() {
    for npm in [PathNpm::Installer, PathNpm::OtherPrefix, PathNpm::Missing] {
        let l = Rig::build(Opts {
            launcher: &|tmp| {
                // `APPDATA` is `<tmp>\user\roaming` in the app's env.
                let prefix = tmp.join("user").join("roaming").join("npm");
                let dir = npm_bin(&prefix);
                std::fs::create_dir_all(&dir).unwrap();
                write_shim(&dir.join(shim("codex")));
                let node = tmp.join("nodejs");
                let modules = match cfg!(unix) {
                    true => node.join("lib").join("node_modules"),
                    false => node.join("node_modules"),
                };
                let builtin = modules.join("npm");
                std::fs::create_dir_all(&builtin).unwrap();
                std::fs::create_dir_all(npm_bin(&node)).unwrap();
                if npm != PathNpm::Missing {
                    write_shim(&npm_bin(&node).join(shim("npm")));
                }
                if npm == PathNpm::Installer {
                    let rc = match cfg!(unix) {
                        true => "prefix=${HOME}/roaming/npm\n",
                        false => "prefix=${APPDATA}\\npm\n",
                    };
                    std::fs::write(builtin.join("npmrc"), rc).unwrap();
                }
                Some(Arc::new(LaneLauncher::with_cmd_shims(dir)))
            },
            app_path: &|tmp| {
                let npm = npm_bin(&tmp.join("nodejs"));
                match cfg!(unix) {
                    true => format!(".:{}", npm.display()),
                    false => format!(".;\"{}\"", npm.display()),
                }
            },
            status: true,
            ..Opts::default()
        });
        let run = block_on(l.b.agent_update_run(CliKind::Codex)).map(drop);
        let opened = || keitora_core::locks::lock(&l.host.last_create).clone();
        match npm {
            PathNpm::Installer => {
                run.unwrap();
                let npm = npm_bin(&l.tmp.path().join("nodejs")).join(shim("npm"));
                assert_eq!(typed(&l), [update_line(&npm, CODEX_NPM_LINE)]);
                block_on(l.b.agent_update_close()).unwrap();
                continue;
            }
            PathNpm::OtherPrefix => {
                let m = refused(run);
                assert!(m.contains("installs into"), "{m}");
            }
            PathNpm::Missing => {
                let m = refused(run);
                assert!(
                    m.contains("a live update runs only a program named by its path"),
                    "{m}"
                );
            }
        }
        assert!(typed(&l).is_empty(), "{npm:?}");
        assert!(
            opened().is_none_or(|(cwd, _)| cwd != l.tmp.path().join("user")),
            "{npm:?}: no update pane opened"
        );
    }
}

/// A user home off any drive (a UNC profile; on Unix one that isn't a plain path) costs only the agent update: the lanes still
/// launch their agents, and the update and its stop refuse with the reason; no pane opens.
#[test]
fn a_unc_user_home_keeps_the_lanes_and_refuses_only_the_update() {
    let (home, why) = match cfg!(unix) {
        true => ("/srv/share/../x", "isn't a plain absolute folder"),
        false => (r"\\srv\share\x", "isn't on a drive"),
    };
    let l = Rig::build(Opts {
        user_home: UserHome::At(home),
        status: true,
        ..Opts::default()
    });
    seed(&l, TasksCli::Codex);
    block_on(l.b.session_launch(P, W, false)).unwrap();
    assert!(last_run(&l.host).starts_with(&l.exe(TasksCli::Codex).display().to_string()));
    for m in [
        refused(block_on(l.b.agent_update_run(CliKind::Codex)).map(drop)),
        refused(block_on(l.b.agent_update_stop(CliKind::Codex)).map(drop)),
    ] {
        assert!(m.contains(home) && m.contains(why), "{m}");
    }
    assert!(typed(&l).is_empty());
}

/// A live Antigravity update: the stop closes the lane's agy, the run opens a plain shell
/// in the user's home, types agy's own updater (`update`) by the lane's install's absolute
/// path, the sentinel completes it, and the restart relaunches agy on the lane through the
/// live launch.
#[test]
fn a_live_antigravity_update_runs_the_lane_s_own_agy_and_restarts_the_lane() {
    // Antigravity's own installer's folder under the user's home.
    let agy_dir = |tmp: &Path| {
        let user = tmp.join("user");
        match cfg!(unix) {
            true => user.join(".local").join("bin"),
            false => user.join("AppData").join("Local").join("agy").join("bin"),
        }
    };
    let l = Rig::build(Opts {
        launcher: &|tmp| {
            let dir = agy_dir(tmp);
            std::fs::create_dir_all(&dir).unwrap();
            keitora_core::hooks::claude::write_executable(
                &dir.join(keitora_test_home::exe_name("agy")),
                "",
            );
            Some(Arc::new(LaneLauncher::new(dir)))
        },
        app_path: &no_path,
        status: true,
        ..Opts::default()
    });
    let agy = agy_dir(l.tmp.path()).join(keitora_test_home::exe_name("agy"));
    seed(&l, TasksCli::Antigravity);
    block_on(l.b.session_launch(P, W, false)).unwrap();
    assert!(last_run(&l.host).starts_with(&agy.display().to_string()));
    let key = keitora_surfaces::agent_updates::UpdateSession {
        project: P.into(),
        worktree: W.into(),
    };
    assert_eq!(
        block_on(l.b.agent_update_live_sessions(CliKind::Antigravity)).unwrap(),
        std::slice::from_ref(&key)
    );
    let snap = block_on(l.b.agent_updates_check(true)).unwrap();
    assert_eq!(
        snap.agents[&CliKind::Antigravity].exe.as_deref(),
        Some(agy.display().to_string().as_str()),
        "the lane's own install"
    );
    assert_eq!(
        block_on(l.b.agent_update_stop(CliKind::Antigravity)).unwrap(),
        std::slice::from_ref(&key)
    );
    *keitora_core::locks::lock(&l.host.read_answer) =
        Some(Ok("__KEITORA_AGENT_UPDATE_DONE:0\n".into()));
    let plan = block_on(l.b.agent_update_run(CliKind::Antigravity)).unwrap();
    let user = l.tmp.path().join("user");
    assert_eq!(plan.cwd, user.display().to_string());
    let (cwd, _) = keitora_core::locks::lock(&l.host.last_create)
        .clone()
        .unwrap();
    assert_eq!(cwd, user);
    assert_eq!(typed(&l), [update_line(&agy, "update")]);
    until_run_ends(&l);
    assert_eq!(
        block_on(l.b.agent_update_restart(CliKind::Antigravity)).unwrap(),
        std::slice::from_ref(&key)
    );
    block_on(l.b.session_restart(P, W, false)).unwrap();
    let run = last_run(&l.host);
    assert!(run.starts_with(&agy.display().to_string()), "{run}");
}

/// A launcher answering `<tmp>\<worktree>-bin\<cli>.exe` for the worktrees in `own`, and
/// `<tmp>\live-bin\<cli>.exe` for every other lane: lanes whose installs differ.
struct PerLane {
    tmp: PathBuf,
    own: Vec<&'static str>,
}

impl LiveAgentLauncher for PerLane {
    fn can_launch(&self) -> bool {
        true
    }

    fn exe_for(
        &self,
        cli: TasksCli,
        lane: &LiveLane,
        _configured: Option<&str>,
    ) -> Result<PathBuf, BackendError> {
        let dir = match self.own.contains(&lane.worktree.as_str()) {
            true => format!("{}-bin", lane.worktree),
            false => "live-bin".to_string(),
        };
        Ok(self
            .tmp
            .join(dir)
            .join(keitora_test_home::exe_name(cli.spec().binary)))
    }
}

/// `wt` of the test project set to `cli`.
fn seed_wt(l: &Rig, wt: &str, cli: TasksCli) {
    #[allow(clippy::disallowed_methods)] // the Test home's own registry
    keitora_core::transfer::persist::persist_worktree_cli_at(
        &l.th.registry(),
        &l.config(),
        wt,
        cli,
        keitora_tasks::ProviderIds::keep(),
    )
    .unwrap();
}

/// An update targets the install the lanes running that CLI run, each asked with its own
/// project: when only `W` runs Codex its install is the one checked (whichever lane comes
/// first); when two lanes run different Codex installs the update and its stop refuse,
/// naming both, and nothing is typed.
#[test]
fn a_live_update_targets_the_install_the_lanes_running_it_share() {
    let build = || {
        Rig::build(Opts {
            launcher: &|tmp| {
                Some(Arc::new(PerLane {
                    tmp: tmp.to_path_buf(),
                    own: vec![W],
                }))
            },
            app_path: &no_path,
            status: true,
            ..Opts::default()
        })
    };
    let l = build();
    seed(&l, TasksCli::Codex);
    let snap = block_on(l.b.agent_updates_check(true)).unwrap();
    let alpha = l
        .tmp
        .path()
        .join(format!("{W}-bin"))
        .join(keitora_test_home::exe_name("codex"));
    assert_eq!(
        snap.agents[&CliKind::Codex].exe.as_deref(),
        Some(alpha.display().to_string().as_str())
    );

    let l = build();
    seed(&l, TasksCli::Codex);
    seed_wt(&l, "proj", TasksCli::Codex);
    for m in [
        refused(block_on(l.b.agent_update_run(CliKind::Codex)).map(drop)),
        refused(block_on(l.b.agent_update_stop(CliKind::Codex)).map(drop)),
    ] {
        assert!(
            m.contains("your projects run different codex installs"),
            "{m}"
        );
        assert!(
            m.contains(&format!("{W}-bin")) && m.contains("live-bin"),
            "{m}"
        );
    }
    assert!(typed(&l).is_empty());
}

// â”€â”€ Drive swaps â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// The worktree that drives `W` in these tests.
const DRIVER: &str = "proj";

/// A live backend with the permission to drive and the live flows.
fn drive_live() -> Rig {
    Rig::build(Opts {
        drive: true,
        ..Opts::default()
    })
}

impl Rig {
    /// `W` on `cli`, its agent running in the app's shell.
    fn agent(&self, cli: TasksCli) {
        seed(self, cli);
        block_on(self.b.session_launch(P, W, false)).unwrap();
        self.host.clear();
    }

    /// The ids this run recorded as claimed.
    fn claims(&self) -> String {
        let file = self.b.state().home().drive_claims_file().unwrap();
        std::fs::read_to_string(file).unwrap_or_default()
    }

    /// Whether `id` is recorded as claimed.
    fn claimed(&self, id: i64) -> bool {
        self.claims()
            .lines()
            .any(|l| l.split('\t').next() == Some(id.to_string().as_str()))
    }

    /// A Keitora app holding the user's `status.db` (just acquired).
    fn app_holds(&self) -> keitora_tasks::StatusWriter {
        let mut w = keitora_tasks::StatusWriter::open(&self.tmp.path().join("status.db")).unwrap();
        let now = keitora_tasks::now_ms();
        let me = keitora_tasks::WriterIdentity {
            instance_id: "app".into(),
            pid: 42,
            version: "0.0.0-test".into(),
            started_at: now,
        };
        w.try_acquire(&me, now).unwrap();
        w
    }

    /// Serve once and wait (bounded) for the pass to end with row `id` as `done` says.
    fn served(
        &self,
        id: i64,
        done: impl Fn(&keitora_tasks::DriveRequest) -> bool,
    ) -> keitora_tasks::DriveRequest {
        self.b.poll_sessions_once();
        let until = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let row = drive_get(&*self.th, id);
            if done(&row) && !self.b.state().serving() {
                return row;
            }
            assert!(std::time::Instant::now() < until, "row {id}: {row:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Row `id` left alone by a pass: still pending, unnoted, after a pass and a moment.
    fn untouched(&self, id: i64) {
        self.b.poll_sessions_once();
        std::thread::sleep(Duration::from_millis(500));
        let row = drive_get(&*self.th, id);
        assert_eq!(row.status, "pending", "{row:?}");
        assert!(row.wait_reason.is_empty(), "{row:?}");
    }
}

/// Resolved, applied or refused.
fn resolved(r: &keitora_tasks::DriveRequest) -> bool {
    r.status == "applied" || r.status == "refused"
}

/// Whether a swap ask reached the app.
fn asked_swap(rx: &mut keitora_surfaces::EventReceiver) -> bool {
    drain(rx)
        .iter()
        .any(|e| matches!(e, keitora_surfaces::Event::DriveSwap(_)))
}

/// Claude -> Codex, confirmed: the row waits for the confirm (recorded as this run's claim
/// meanwhile), goes back to running on OK, the app's transfer runs the vetted Codex and
/// writes only the lane's agent and ids, and the transfer's report resolves the row applied
/// with the provider; the claim is forgotten.
#[test]
fn a_live_swap_to_codex_is_confirmed_transferred_and_applied() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    let old = l.entry();
    let (id, ask) = ask_swap(&*l.th, &l.b, "codex");
    assert_eq!(
        ask,
        DriveSwapAsk {
            request_id: id,
            project: P.into(),
            worktree: W.into(),
            driver: DRIVER.into(),
            to: CliKind::Codex,
        }
    );
    row_reads(&*l.th, id, "pending_confirm");
    assert!(
        l.claimed(id),
        "the waiter holds the claim: {:?}",
        l.claims()
    );
    block_on(l.b.drive_swap_report(P, id, SwapReport::Accepted)).unwrap();
    row_reads(&*l.th, id, "running");
    let out = block_on(l.b.transfer(
        P,
        W,
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    ))
    .unwrap();
    assert_eq!(
        out,
        ModelOutcome::Imported {
            thread_id: THREAD.into()
        }
    );
    let codex = l.exe(TasksCli::Codex);
    let handed = l.codex.handed();
    assert!(!handed.is_empty());
    assert!(handed.iter().all(|h| h.exe == codex), "{handed:?}");
    let entry = l.entry();
    assert_eq!(entry.cli, Some(TasksCli::Codex));
    assert_eq!(entry.codex_thread_id.as_deref(), Some(THREAD));
    let mut back = entry.clone();
    back.cli = old.cli;
    back.codex_thread_id = old.codex_thread_id.clone();
    back.claude_session_id = old.claude_session_id.clone();
    assert_eq!(back, old, "only the lane's agent and ids changed");
    block_on(l.b.drive_swap_report(P, id, SwapReport::Applied("Transferred.".into()))).unwrap();
    let row = swap_row(&*l.th, id);
    assert_eq!(row.status, "applied", "{row:?}");
    assert_eq!(row.result, r#"{"provider":"codex"}"#);
    if let Some(d) = drive_store(&*l.th).drive_delivery_get(W).unwrap() {
        assert_eq!(d.awaiting_turn, None, "the old agent's turn is over");
    }
    wait_until("the claim is forgotten", WAIT, POLL, || !l.claimed(id));
}

/// Codex -> Claude, confirmed: after the transfer the summary, and only it, is typed into
/// the relaunched lane.
#[test]
fn a_live_swap_to_claude_types_only_its_summary_into_the_relaunched_lane() {
    let l = drive_live();
    l.agent(TasksCli::Codex);
    let (id, ask) = ask_swap(&*l.th, &l.b, "claude");
    assert_eq!(ask.to, CliKind::Claude);
    block_on(l.b.drive_swap_report(P, id, SwapReport::Accepted)).unwrap();
    let out = block_on(l.b.transfer(
        P,
        W,
        CliKind::Claude,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    ))
    .unwrap();
    assert_eq!(out, ModelOutcome::Done);
    assert_eq!(l.entry().cli, Some(TasksCli::Claude));
    block_on(l.b.session_restart(P, W, false)).unwrap();
    assert!(last_run(&l.host).starts_with(&l.exe(TasksCli::Claude).display().to_string()));
    assert!(block_on(l.b.inject_handoff_summary(P, W)).unwrap());
    let sent = l.host.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        sent[0].1.starts_with("Resuming from a Codex session"),
        "{sent:?}"
    );
    block_on(l.b.drive_swap_report(P, id, SwapReport::Applied("Transferred.".into()))).unwrap();
    let row = swap_row(&*l.th, id);
    assert_eq!(row.result, r#"{"provider":"claude"}"#, "{row:?}");
}

/// A cancel in the app resolves the row refused with its text, and the claim is forgotten.
#[test]
fn a_cancelled_live_swap_is_refused_and_its_claim_forgotten() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    let before = l.registry();
    let (id, _) = ask_swap(&*l.th, &l.b, "codex");
    block_on(l.b.drive_swap_report(P, id, SwapReport::Refused("swap cancelled".into()))).unwrap();
    let row = swap_row(&*l.th, id);
    assert_eq!(
        (row.status.as_str(), row.reason.as_str()),
        ("refused", "swap cancelled")
    );
    wait_until("the claim is forgotten", WAIT, POLL, || !l.claimed(id));
    assert!(l.codex.calls().is_empty());
    assert_eq!(l.registry(), before);
}

/// A swap to Antigravity carries no context (only Claude and Codex transfer): on a live lane
/// it is refused naming the switch in the app (which now runs to Antigravity), never a
/// `reset`; no ask, nothing written.
#[test]
fn a_live_swap_to_antigravity_is_refused_without_an_ask() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    let before = l.registry();
    let mut rx = l.b.subscribe();
    let id = file_kind(&*l.th, "swap", serde_json::json!({ "to": "agy" }));
    let row = l.served(id, resolved);
    assert_eq!(
        (row.status.as_str(), row.reason.as_str()),
        (
            "refused",
            format!(
                "swap can't carry context to antigravity; switch @{W}'s agent to antigravity in {} \
                 instead",
                keitora_surfaces::brand::APP_NAME
            )
            .as_str()
        )
    );
    assert!(!asked_swap(&mut rx));
    assert_eq!(l.registry(), before);
    assert!(!l.claimed(id));
}

/// A launcher that finds Claude for the lanes but no Codex anywhere.
struct NoCodex(PathBuf);

impl LiveAgentLauncher for NoCodex {
    fn can_launch(&self) -> bool {
        true
    }

    fn exe_for(
        &self,
        cli: TasksCli,
        _lane: &LiveLane,
        _configured: Option<&str>,
    ) -> Result<PathBuf, BackendError> {
        match cli {
            TasksCli::Claude => Ok(self.0.join(keitora_test_home::exe_name("claude"))),
            _ => Err(BackendError::Unavailable(
                "codex wasn't found: set its path in Settings".into(),
            )),
        }
    }
}

/// A swap whose target the lane's launcher refuses is refused with the launcher's reason
/// before the human is asked.
#[test]
fn a_live_swap_the_launcher_can_t_run_is_refused_before_any_ask() {
    let l = Rig::build(Opts {
        drive: true,
        launcher: &|tmp| Some(Arc::new(NoCodex(tmp.join("live-bin")))),
        ..Opts::default()
    });
    l.agent(TasksCli::Claude);
    let mut rx = l.b.subscribe();
    let id = file_kind(&*l.th, "swap", serde_json::json!({ "to": "codex" }));
    let row = l.served(id, resolved);
    assert_eq!(
        (row.status.as_str(), row.reason.as_str()),
        ("refused", "codex wasn't found: set its path in Settings")
    );
    assert!(!asked_swap(&mut rx));
    assert!(l.codex.calls().is_empty());
}

/// While a Keitora app holds the user's `status.db` the row is never claimed; one that
/// starts between the ask and the OK refuses the OK and the row, and no transfer runs.
#[test]
fn a_running_keitora_app_keeps_or_refuses_a_live_swap() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    let app = l.app_holds();
    let id = file_kind(&*l.th, "swap", serde_json::json!({ "to": "codex" }));
    l.untouched(id);
    drop(app);

    let l = drive_live();
    l.agent(TasksCli::Claude);
    let before = l.registry();
    let (id, _) = ask_swap(&*l.th, &l.b, "codex");
    let app = l.app_holds();
    let e = block_on(l.b.drive_swap_report(P, id, SwapReport::Accepted)).unwrap_err();
    assert!(
        matches!(&e, BackendError::Unavailable(m) if m == crate::flows::drive_live::APP_RUNNING_SWAP),
        "{e:?}"
    );
    let row = swap_row(&*l.th, id);
    assert_eq!(
        (row.status.as_str(), row.reason.as_str()),
        ("refused", crate::flows::drive_live::APP_RUNNING_SWAP)
    );
    assert!(l.codex.calls().is_empty());
    assert_eq!(l.registry(), before);
    drop(app);
}

/// A swap for a shell with no agent running waits, noted, and is never claimed.
#[test]
fn a_live_swap_to_a_bare_shell_waits_unclaimed() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    *keitora_core::locks::lock(&l.host.procs) = fake::Procs::Fixed(Ok(pane_io::PaneProcesses {
        shell_pid: Some(fake::BARE_SHELL),
        pids: vec![],
    }));
    let id = file_kind(&*l.th, "swap", serde_json::json!({ "to": "codex" }));
    let row = l.served(id, |r| !r.wait_reason.is_empty());
    assert_eq!(row.status, "pending", "{row:?}");
    assert!(row.wait_reason.contains("an agent in @alpha"), "{row:?}");
    assert!(!l.claimed(id));
}

/// A swap this run recorded and left waiting for its confirm is refused as a leftover on
/// the next run's first pass; another app's row waiting for its confirm is left alone.
#[test]
fn a_leftover_swap_awaiting_its_confirm_is_refused_at_the_next_start() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    let store = drive_store(&*l.th);
    let ours = file_kind(&*l.th, "swap", serde_json::json!({ "to": "codex" }));
    let theirs = file_kind(&*l.th, "swap", serde_json::json!({ "to": "codex" }));
    for id in [ours, theirs] {
        assert!(store.drive_request_begin(id).unwrap());
        assert!(store.drive_request_await_confirm(id).unwrap());
    }
    let file = l.b.state().home().drive_claims_file().unwrap();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        format!("{ours}\t{}\n", l.th.task_db("proj").display()),
    )
    .unwrap();
    // Something pending, so the pass opens the store.
    let send = file_kind(&*l.th, "read", serde_json::json!({ "lines": 5 }));
    let _ = l.served(send, resolved);
    let row = drive_get(&*l.th, ours);
    assert_eq!(
        (row.status.as_str(), row.reason.as_str()),
        ("refused", crate::flows::drive_live::LEFTOVER)
    );
    assert_eq!(drive_get(&*l.th, theirs).status, "pending_confirm");
}

/// How long a test here waits for a claim to go, and how often it looks.
const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);

// ── Drive reset and wake on live lanes ───────────────────────────────────────────────────

/// The pane's foreground: its shell and one program `image` beside it.
fn pane_runs(l: &Rig, image: &str) {
    *keitora_core::locks::lock(&l.host.procs) = fake::Procs::Fixed(Ok(pane_io::PaneProcesses {
        shell_pid: Some(fake::BARE_SHELL),
        pids: vec![2002],
    }));
    keitora_core::locks::lock(&l.host.images).insert(2002, image.to_string());
}

/// A live reset restarts the lane's agent fresh, records its result, forgets
/// the saved conversation, and forgets its claim once settled.
#[test]
fn a_live_reset_restarts_the_agent_fresh_and_records_its_provider() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    let before = l.host.runs().len();
    let id = file_kind(&*l.th, "reset", serde_json::json!({}));
    let row = l.served(id, resolved);
    assert_eq!(row.status, "applied", "{row:?}");
    assert_eq!(row.result, r#"{"provider":"claude"}"#);
    assert!(l.host.runs().len() > before, "the agent was relaunched");
    assert_eq!(
        l.entry().claude_session_id,
        None,
        "a fresh reset stays fresh"
    );
    wait_until("the claim is forgotten", WAIT, POLL, || !l.claimed(id));
}

/// A live wake of a running agent changes nothing and says so; with another `--to` it is
/// refused, naming `reset --to`.
#[test]
fn a_live_wake_of_a_running_agent_is_already_awake() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    let before = l.host.runs().len();
    let id = file_kind(&*l.th, "wake", serde_json::json!({}));
    let row = l.served(id, resolved);
    assert_eq!(row.status, "applied", "{row:?}");
    assert_eq!(row.result, r#"{"already_awake":true,"provider":"claude"}"#);
    let other = file_kind(&*l.th, "wake", serde_json::json!({ "to": "codex" }));
    let row = l.served(other, resolved);
    assert_eq!(row.status, "refused", "{row:?}");
    assert!(row.reason.contains("use reset --to codex"), "{row:?}");
    assert_eq!(l.host.runs().len(), before, "nothing relaunched");
}

/// A live wake starts the agent over a bare shell, and never closes anything else the pane
/// runs: a build there is left alone and the wake refused.
#[test]
fn a_live_wake_starts_over_a_bare_shell_and_leaves_any_other_program_alone() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    let cargo = match cfg!(unix) {
        true => "/t/tools/cargo",
        false => r"C:\tools\cargo.exe",
    };
    pane_runs(&l, cargo);
    let before = l.host.runs().len();
    let busy = file_kind(&*l.th, "wake", serde_json::json!({}));
    let row = l.served(busy, resolved);
    assert_eq!(row.status, "refused", "{row:?}");
    assert!(
        row.reason.contains("is running") && row.reason.contains("retry the wake"),
        "{row:?}"
    );
    assert_eq!(l.host.runs().len(), before, "the build is left alone");
    // The agent exited: a bare shell, and whatever starts next is seen as it runs.
    *keitora_core::locks::lock(&l.host.procs) = fake::Procs::Auto;
    l.host.forget_agents();
    let id = file_kind(&*l.th, "wake", serde_json::json!({}));
    let row = l.served(id, resolved);
    assert_eq!(row.status, "applied", "{row:?}");
    assert_eq!(row.result, r#"{"already_awake":false,"provider":"claude"}"#);
    assert!(l.host.runs().len() > before, "started over the bare shell");
}

/// With the user's Keitora app running a reset is never touched.
#[test]
fn a_live_relaunch_beside_an_app_touches_nothing() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    let before = l.host.runs().len();
    let app = l.app_holds();
    let held = file_kind(&*l.th, "reset", serde_json::json!({}));
    l.untouched(held);
    assert_eq!(l.host.runs().len(), before);
    drop(app);
}

/// A relaunch whose new pane the gate refuses is refused, and the lane keeps its shell: the
/// old pane goes only once the new one passed the gate.
#[test]
fn a_live_reset_the_gate_refuses_keeps_the_lane_s_shell() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    let map = l.b.session_map().unwrap();
    let before = map.get("proj", W).expect("running").pane();
    *keitora_core::locks::lock(&l.host.refuse_create) = Some(crate::sessions::HostError::Failed(
        "the live herdr already has a pane there".into(),
    ));
    let id = file_kind(&*l.th, "reset", serde_json::json!({}));
    let row = l.served(id, resolved);
    assert_eq!(row.status, "refused", "{row:?}");
    assert!(row.reason.starts_with("reset failed: "), "{row:?}");
    assert!(!row.reason.contains("has no shell now"), "{row:?}");
    assert_eq!(
        map.get("proj", W).map(|b| b.pane()),
        Some(before),
        "the same shell"
    );
    wait_until("the claim is forgotten", WAIT, POLL, || !l.claimed(id));
}

/// A live reset `--to codex` switches only the lane's entry (its agent and ids), through the
/// narrow write, and relaunches it on Codex.
#[test]
fn a_live_reset_to_another_agent_switches_only_the_lane_s_entry() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    let old = l.entry();
    let id = file_kind(&*l.th, "reset", serde_json::json!({ "to": "codex" }));
    let row = l.served(id, resolved);
    assert_eq!(row.status, "applied", "{row:?}");
    assert_eq!(row.result, r#"{"provider":"codex"}"#);
    let entry = l.entry();
    assert_eq!(entry.cli, Some(TasksCli::Codex));
    let mut back = entry.clone();
    back.cli = old.cli;
    back.codex_thread_id = old.codex_thread_id.clone();
    back.claude_session_id = old.claude_session_id.clone();
    assert_eq!(back, old, "only the lane's agent and ids changed");
}

/// A live wake whose pane can't be read starts nothing and asks for a retry.
#[test]
fn a_live_wake_over_an_unreadable_pane_starts_nothing() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    *keitora_core::locks::lock(&l.host.procs) = fake::Procs::Fixed(Err(
        crate::sessions::HostError::Failed("process-info failed".into()),
    ));
    let before = l.host.runs().len();
    let id = file_kind(&*l.th, "wake", serde_json::json!({}));
    let row = l.served(id, resolved);
    assert_eq!(row.status, "refused", "{row:?}");
    assert!(row.reason.contains("couldn't be read"), "{row:?}");
    assert_eq!(l.host.runs().len(), before, "nothing started");
}

/// A wake of a terminated live lane (no shell of the app's there) is left for the user's
/// own launch, as any lane the app has no shell in.
#[test]
fn a_live_wake_of_a_terminated_lane_is_left_alone() {
    let l = drive_live();
    l.agent(TasksCli::Claude);
    block_on(l.b.session_terminate(P, W)).unwrap();
    let before = l.host.runs().len();
    let id = file_kind(&*l.th, "wake", serde_json::json!({}));
    l.untouched(id);
    assert_eq!(l.host.runs().len(), before, "nothing started");
}
