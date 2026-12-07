//! A real-projects home: the user's own CLI, vetted, in the live grammar,
//! its folder first on the pane's `PATH`, and the gate checked again before it is typed.

use std::sync::atomic::{AtomicBool, AtomicUsize};

use keitora_core::resume::{agent_args, AgentArgsOpts, ResumeDecision};
use keitora_tasks::CliKind;

use super::*;
use crate::server::gate::LiveReads;
use crate::server::herdr::{PaneInfo, ServerStatus};
use crate::server::isolation::Marker;

/// The server's own `PATH` (the app's), with a repeat and an empty entry.
const SERVER_PATH: &str = r"C:\Windows\System32;D:\tools\bin;;c:\windows\system32\;C:\Windows";

/// A live machine whose live herdr gains a pane in the lane once `busy` is set: the gate is
/// clear at the create and not at the run.
struct Flip {
    inner: FakeLive,
    busy: AtomicBool,
}

impl Flip {
    fn quiet() -> Flip {
        Flip {
            inner: quiet_live(),
            busy: AtomicBool::new(false),
        }
    }
}

impl LiveReads for Flip {
    fn markers(&self) -> (Option<Marker>, Option<Marker>) {
        self.inner.markers()
    }
    fn process(&self, pid: u32) -> Option<ProcessFacts> {
        self.inner.process(pid)
    }
    fn pipe_probe(&self) -> EndpointProbe {
        self.inner.pipe_probe()
    }
    fn live_api_socket(&self) -> PathBuf {
        self.inner.live_api_socket()
    }
    fn status(&self) -> Result<ServerStatus, String> {
        self.inner.status()
    }
    fn pane_list(&self) -> Result<(usize, Vec<PaneInfo>), String> {
        if self.busy.load(Ordering::SeqCst) {
            self.inner.calls.fetch_add(1, Ordering::SeqCst);
            return Ok((1, vec![pane("p9", Some(LANE))]));
        }
        self.inner.pane_list()
    }
    fn autorun(&self) -> Result<Vec<String>, String> {
        self.inner.autorun()
    }
    fn canonical(&self, path: &Path) -> Option<PathBuf> {
        self.inner.canonical(path)
    }
}

/// A bare Test home with the run's data folder in `data` and the user's CLIs in `tools`
/// (empty files, never run).
struct Rig {
    _dir: tempfile::TempDir,
    root: PathBuf,
    fake: Arc<Fake>,
    server: Server,
    live: Arc<Flip>,
}

impl Rig {
    fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    fn tools(&self) -> PathBuf {
        self.root.join("tools")
    }

    fn tool(&self, name: &str) -> PathBuf {
        self.tools().join(name)
    }

    /// The last `workspace create`'s `--env` pairs.
    fn created_env(&self) -> Vec<String> {
        let calls = self.fake.calls();
        let create = calls
            .iter()
            .rev()
            .find(|c| c.first().map(String::as_str) == Some("workspace"))
            .expect("a create");
        create
            .windows(2)
            .filter(|w| w[0] == "--env")
            .map(|w| w[1].clone())
            .collect()
    }

    /// The typed lines of every `pane run`.
    fn runs(&self) -> Vec<String> {
        self.fake
            .calls()
            .into_iter()
            .filter(|c| c.get(1).map(String::as_str) == Some("run"))
            .map(|c| c[3].clone())
            .collect()
    }
}

fn agent_vars() -> Vec<(OsString, OsString)> {
    let mut vars = live_vars();
    vars.extend(os(&[("PATH", SERVER_PATH)]));
    vars
}

/// A started real-projects live server on the shared gate; its CLIs `claude.exe`, `codex.cmd` and a few others in `tools`.
fn rig() -> Rig {
    rig_with(None, Flip::quiet())
}

/// [`rig`] with its update pane's folder `update_home`, over the live machine `live`.
fn rig_with(update_home: Option<&str>, live: Flip) -> Rig {
    rig_full(update_home, live, None)
}

/// [`rig_with`] with the managed CLI's folder `cli_dir`.
fn rig_full(update_home: Option<&str>, live: Flip, cli_dir: Option<CliDir>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let root = keitora_test_home::TestHome::bare(&dir.path().join("th"))
        .unwrap()
        .root()
        .to_path_buf();
    let tools = root.join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    for name in [
        "claude.exe",
        "codex.cmd",
        "codex.exe",
        "agy.exe",
        "node.exe",
        "claude.bat",
        "claude.ps1",
    ] {
        std::fs::write(tools.join(name), "").unwrap();
    }
    let live = Arc::new(live);
    let vars = agent_vars();
    let reads: Arc<dyn LiveReads + Send + Sync> = live.clone();
    let home = ServerHome::live_shell(
        || Ok(LiveGate::new(reads)),
        LiveShellSpec {
            rules: &WindowsRules,
            app_dir: Some(root.join("app")),
            update_home: update_home.map(PathBuf::from),
            cli_dir,
            ..live_spec(&root.join("data"), vec![PathBuf::from(LANE)], &vars)
        },
    )
    .unwrap();
    let fake = Fake::new(&home);
    let server = Server::new(home, fake.clone());
    assert_eq!(
        server.ensure().map(Ensured::into_started).map(|s| s.pid),
        Ok(PID)
    );
    fake.calls.lock().unwrap().clear();
    Rig {
        _dir: dir,
        root,
        fake,
        server,
        live,
    }
}

fn opts(autonomy: bool) -> AgentArgsOpts {
    AgentArgsOpts {
        autonomy,
        hook_trust: true,
    }
}

/// Every line `agent_args` builds for a live lane: each CLI, each decision, autonomy on and
/// off.
fn every_live_line() -> Vec<(CliKind, Vec<String>)> {
    let mut out = Vec::new();
    for cli in CliKind::ALL {
        let id = match cli {
            CliKind::Claude => "0a1B-2c",
            CliKind::Codex => "thr_1",
            CliKind::Antigravity => "0b9e6c3e-1f2a",
        };
        for d in [
            ResumeDecision::Fresh,
            ResumeDecision::Continue,
            ResumeDecision::Resume { cli, id: id.into() },
        ] {
            for autonomy in [false, true] {
                out.push((cli, agent_args(cli, &d, &opts(autonomy))));
            }
        }
    }
    out
}

fn stem_of(cli: CliKind) -> &'static str {
    match cli {
        CliKind::Claude => "claude",
        CliKind::Codex => "codex",
        CliKind::Antigravity => "agy",
    }
}

fn strs(words: &[String]) -> Vec<&str> {
    words.iter().map(String::as_str).collect()
}

fn live_line(exe: &str, words: &[&str]) -> String {
    let mut typed = format!(r#""D:\tools\{exe}""#);
    for w in words {
        typed.push(' ');
        typed.push_str(w);
    }
    typed.push_str(AGENT_EXIT_SUFFIX);
    typed
}

// ---- the grammar ----------------------------------------------------------------

/// The live grammar, pinned against what `agent_args` really builds.
#[test]
fn the_live_grammar_is_exactly_agent_args_words_in_its_order() {
    let id = "0a1B-2c";
    let pinned: Vec<(CliKind, ResumeDecision, bool, Vec<&str>)> = vec![
        (CliKind::Claude, ResumeDecision::Fresh, false, vec![]),
        (
            CliKind::Claude,
            ResumeDecision::Fresh,
            true,
            vec!["--dangerously-skip-permissions"],
        ),
        (
            CliKind::Claude,
            ResumeDecision::Continue,
            true,
            vec!["--dangerously-skip-permissions", "--continue"],
        ),
        (
            CliKind::Claude,
            ResumeDecision::Resume {
                cli: CliKind::Claude,
                id: id.into(),
            },
            true,
            vec!["--dangerously-skip-permissions", "--resume", id],
        ),
        (
            CliKind::Codex,
            ResumeDecision::Fresh,
            false,
            vec![
                "-c",
                "check_for_update_on_startup=false",
                "--dangerously-bypass-hook-trust",
            ],
        ),
        (
            CliKind::Codex,
            ResumeDecision::Continue,
            true,
            vec![
                "-c",
                "check_for_update_on_startup=false",
                "resume",
                "--last",
                "--dangerously-bypass-approvals-and-sandbox",
                "--dangerously-bypass-hook-trust",
            ],
        ),
        (
            CliKind::Codex,
            ResumeDecision::Resume {
                cli: CliKind::Codex,
                id: id.into(),
            },
            false,
            vec![
                "-c",
                "check_for_update_on_startup=false",
                "resume",
                id,
                "--dangerously-bypass-hook-trust",
            ],
        ),
        (CliKind::Antigravity, ResumeDecision::Fresh, false, vec![]),
        (
            CliKind::Antigravity,
            ResumeDecision::Continue,
            false,
            vec!["-c"],
        ),
        (
            CliKind::Antigravity,
            ResumeDecision::Resume {
                cli: CliKind::Antigravity,
                id: id.into(),
            },
            true,
            vec!["--dangerously-skip-permissions", "--conversation", id],
        ),
    ];
    for (cli, d, autonomy, want) in pinned {
        let words = agent_args(cli, &d, &opts(autonomy));
        assert_eq!(strs(&words), want, "{cli:?} {d:?} {autonomy}");
    }
    for (cli, words) in every_live_line() {
        let words = strs(&words);
        assert!(live_tail_ok(stem_of(cli), &words), "{words:?}");
        for exe in [
            format!("{}.exe", stem_of(cli)),
            format!("{}.cmd", stem_of(cli)),
        ] {
            let typed = live_line(&exe, &words);
            assert_eq!(
                classify_call(&WindowsRules, &["pane", "run", "p1", &typed]).ok(),
                Some(ServerCall::Run {
                    pane: "p1",
                    typed: &typed
                }),
                "{typed}"
            );
        }
    }
}

#[test]
fn the_live_grammar_refuses_extra_reordered_and_unknown_words() {
    for (cli, words) in every_live_line() {
        let stem = stem_of(cli);
        let words = strs(&words);
        let mut bad: Vec<Vec<&str>> = Vec::new();
        for i in 0..words.len().saturating_sub(1) {
            if words[i] != words[i + 1] {
                let mut w = words.clone();
                w.swap(i, i + 1);
                bad.push(w);
            }
        }
        // Words neither CLI's live line ends or starts with.
        for extra in ["--x", "x", "--dangerously-bypass-hook-trust", "--print"] {
            let mut tail = words.clone();
            tail.push(extra);
            bad.push(tail);
            let mut head = vec![extra];
            head.extend(&words);
            bad.push(head);
        }
        if let Some(last) = words.last() {
            let mut doubled = words.clone();
            doubled.push(last);
            bad.push(doubled);
        }
        if cli == CliKind::Codex {
            // Its last word is the hook trust, which every live Codex line carries.
            bad.push(words[..words.len() - 1].to_vec());
        }
        for w in &bad {
            assert!(!live_tail_ok(stem, w), "{stem} {w:?}");
            let typed = live_line(&format!("{stem}.exe"), w);
            assert!(
                classify_call(&WindowsRules, &["pane", "run", "p1", &typed]).is_err(),
                "{typed}"
            );
        }
    }
    // Codex never without its update-check words or the hook trust; ids stay safe.
    for w in [
        vec!["--dangerously-bypass-hook-trust"],
        vec!["-c", "check_for_update_on_startup=false"],
        vec![
            "-c",
            "check_for_update_on_startup=true",
            "--dangerously-bypass-hook-trust",
        ],
        vec![
            "-c",
            "check_for_update_on_startup=false",
            "resume",
            "-x",
            "--dangerously-bypass-hook-trust",
        ],
    ] {
        assert!(!live_tail_ok("codex", &w), "{w:?}");
    }
    assert!(!live_tail_ok("claude", &["--resume", "a.b"]));
    // Antigravity never takes another CLI's resume words, nor a Codex flag.
    for w in [
        vec!["--continue"],
        vec!["--resume", "abc"],
        vec!["resume", "--last"],
        vec!["--dangerously-bypass-hook-trust"],
        vec!["--conversation", "a.b"],
        vec!["--conversation"],
    ] {
        assert!(!live_tail_ok("agy", &w), "{w:?}");
    }
    // Any other stem takes nothing on a live lane, not even an empty tail.
    for stem in ["node", "keitora-fake-agent", "antigravity", "gemini"] {
        assert!(!live_tail_ok(stem, &[]), "{stem}");
    }
    for exe in ["node.exe", "claude", "claude.ps1"] {
        let typed = live_line(exe, &[]);
        assert!(
            classify_call(&WindowsRules, &["pane", "run", "p1", &typed]).is_err(),
            "{typed}"
        );
    }
    // A batch shim, `.cmd` or `.bat`, takes its CLI's words.
    for exe in ["claude.cmd", "claude.bat"] {
        let typed = live_line(exe, &["--continue"]);
        assert!(
            classify_call(&WindowsRules, &["pane", "run", "p1", &typed]).is_ok(),
            "{typed}"
        );
    }
}

// ---- the home --------------------------------------------------------------------

#[test]
fn a_home_s_command_takes_a_live_agent_line() {
    let with = rig();
    let typed = live_line("claude.exe", &["--continue"]);
    let argv: Vec<String> = ["pane", "run", "p1", &typed]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert!(with.server.home().command(&argv).is_ok());
}

#[test]
fn the_forbidden_folders_are_the_run_s_the_build_s_the_app_s_and_the_live_homes() {
    let r = rig();
    let agents = &r.server.home().scope().agents;
    let data = r.data();
    let want = [
        data.join(keitora_core::run::SERVER_DIR),
        data.clone(),
        PathBuf::from(BIN).parent().unwrap().to_path_buf(),
        r.root.join("app"),
        PathBuf::from(r"C:\Users\x\.keitora"),
        PathBuf::from(r"C:\Users\x\.herdr"),
    ];
    assert_eq!(agents.forbidden(), want);
    assert_eq!(
        agents.forbidden(),
        live_agent_forbidden(
            Flavor::Windows,
            &data,
            Some(Path::new(BIN)),
            Some(&r.root.join("app")),
            Some(Path::new(r"C:\Users\x")),
        ),
        "the set the backend's launcher vets against too"
    );
}

/// The agent CLIs' own homes are no forbidden folder, though they are live homes the
/// server stays clear of: a Claude installed at `~/.claude/local/claude.exe` (where
/// discovery looks) passes, and one in the run's data folder is still refused.
#[test]
fn a_claude_in_its_own_home_passes_and_one_in_the_data_folder_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let root = keitora_test_home::TestHome::bare(&dir.path().join("th"))
        .unwrap()
        .root()
        .to_path_buf();
    let profile = root.join("user");
    let local = profile.join(".claude").join("local");
    let data = root.join("data");
    for d in [&local, &data] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("claude.exe"), "").unwrap();
    }
    let mut vars = agent_vars();
    vars.retain(|(k, _)| k != "USERPROFILE");
    vars.push(("USERPROFILE".into(), profile.clone().into_os_string()));
    let live = [profile.join(".claude"), profile.join(".codex")];
    let reads: Arc<dyn LiveReads + Send + Sync> = Arc::new(quiet_live());
    let home = ServerHome::live_shell(
        || Ok(LiveGate::new(reads)),
        LiveShellSpec {
            rules: &WindowsRules,
            live: &live,
            ..live_spec(&data, vec![PathBuf::from(LANE)], &vars)
        },
    )
    .unwrap();
    let agents = &home.scope().agents;
    let exe = local.join("claude.exe");
    assert_eq!(
        check_live_agent_path(agents, &exe).map(|a| a.path.to_string()),
        Ok(exe.display().to_string())
    );
    assert!(is_refused(check_live_agent_path(
        agents,
        &data.join("claude.exe")
    )));
}

// ---- the path --------------------------------------------------------------------

#[test]
fn a_live_agent_path_is_an_existing_cli_outside_every_forbidden_folder() {
    let r = rig();
    let agents = &r.server.home().scope().agents;
    for ok in [
        "claude.exe",
        "codex.cmd",
        "codex.exe",
        "claude.bat",
        "agy.exe",
    ] {
        let exe = r.tool(ok);
        assert_eq!(
            check_live_agent_path(agents, &exe).map(|a| a.path.to_string()),
            Ok(exe.display().to_string()),
            "{ok}"
        );
    }
    // In a forbidden folder (each made real, so only the folder refuses it).
    let mut inside = Vec::new();
    for dir in [r.data(), r.data().join("live-herdr"), r.root.join("app")] {
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("claude.exe");
        std::fs::write(&exe, "").unwrap();
        inside.push(exe);
    }
    let tools = r.tools().display().to_string();
    let mut bad: Vec<(String, PathBuf)> = vec![
        (
            "a missing file".into(),
            r.tool("missing").join("claude.exe"),
        ),
        ("a .ps1".into(), r.tool("claude.ps1")),
        ("no extension".into(), r.tool("claude")),
        ("another program".into(), r.tool("node.exe")),
        ("a folder".into(), r.tools()),
        ("relative".into(), PathBuf::from(r"tools\claude.exe")),
        ("UNC".into(), PathBuf::from(r"\\srv\share\claude.exe")),
        (
            "a dot part".into(),
            PathBuf::from(format!(r"{tools}\..\tools\claude.exe")),
        ),
        ("a `;`".into(), PathBuf::from(r"D:\a;b\claude.exe")),
        (
            "the build's folder".into(),
            PathBuf::from(r"C:\Program Files\Keitora\herdr\claude.exe"),
        ),
    ];
    for c in AGENT_METACHARS {
        bad.push((
            format!("{c}"),
            PathBuf::from(format!(r"D:\a{c}b\claude.exe")),
        ));
    }
    bad.extend(
        inside
            .into_iter()
            .map(|p| ("a forbidden folder".to_string(), p)),
    );
    for (what, exe) in bad {
        assert!(
            is_refused(check_live_agent_path(agents, &exe)),
            "{what}: {}",
            exe.display()
        );
    }
}

#[test]
fn an_agent_pane_s_path_is_the_agent_folder_then_the_server_s_without_repeats() {
    assert_eq!(
        agent_pane_path(
            Flavor::Windows,
            r"D:\tools\bin",
            Some(OsStr::new(SERVER_PATH))
        ),
        r"D:\tools\bin;C:\Windows\System32;C:\Windows"
    );
    assert_eq!(
        agent_pane_path(
            Flavor::Windows,
            r"C:\Users\x\.local\bin",
            Some(OsStr::new(r"C:\Windows;C:\Users\X\.local\bin\"))
        ),
        r"C:\Users\x\.local\bin;C:\Windows"
    );
    assert_eq!(agent_pane_path(Flavor::Windows, r"D:\t", None), r"D:\t");
}

/// A server `PATH` that isn't all UTF-8 (an entry holding a lone surrogate) keeps every
/// other entry: the pane still finds the system's programs, and only the entry that can't
/// be written is left out.
#[test]
fn an_agent_pane_keeps_the_system_path_when_one_entry_is_not_utf8() {
    use std::os::windows::ffi::OsStringExt;
    let mut wide: Vec<u16> = r"C:\Windows\System32;D:\odd".encode_utf16().collect();
    wide.push(0xD800);
    wide.extend(r";C:\Windows".encode_utf16());
    let base = OsString::from_wide(&wide);
    assert!(base.to_str().is_none(), "not UTF-8");
    assert_eq!(
        agent_pane_path(Flavor::Windows, r"D:\tools", Some(&base)),
        r"D:\tools;C:\Windows\System32;C:\Windows"
    );
}

/// A live create for an agent on a server whose own `PATH` isn't all UTF-8 still hands the
/// pane the system `PATH` after the agent's folder.
#[test]
fn a_live_create_keeps_a_non_utf8_server_path_s_other_entries() {
    use std::os::windows::ffi::OsStringExt;
    let dir = tempfile::tempdir().unwrap();
    let root = keitora_test_home::TestHome::bare(&dir.path().join("th"))
        .unwrap()
        .root()
        .to_path_buf();
    let tools = root.join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    let exe = tools.join("claude.exe");
    std::fs::write(&exe, "").unwrap();
    let mut wide: Vec<u16> = r"C:\Windows\System32;D:\odd".encode_utf16().collect();
    wide.push(0xD800);
    wide.extend(r";C:\Windows".encode_utf16());
    let mut vars = live_vars();
    vars.push(("PATH".into(), OsString::from_wide(&wide)));
    let reads: Arc<dyn LiveReads + Send + Sync> = Arc::new(quiet_live());
    let home = ServerHome::live_shell(
        || Ok(LiveGate::new(reads)),
        LiveShellSpec {
            rules: &WindowsRules,
            ..live_spec(&root.join("data"), vec![PathBuf::from(LANE)], &vars)
        },
    )
    .unwrap();
    let fake = Fake::new(&home);
    let server = Server::new(home, fake.clone());
    server.ensure().map(Ensured::into_started).unwrap();
    server
        .create(Path::new(LANE), &real_pane_vars(), Some(&exe))
        .unwrap();
    let calls = fake.calls();
    let create = calls
        .iter()
        .rev()
        .find(|c| c.first().map(String::as_str) == Some("workspace"))
        .expect("a create");
    let want = format!(r"PATH={};C:\Windows\System32;C:\Windows", tools.display());
    assert!(create.contains(&want), "{create:?}");
}

// ---- the create and the run ------------------------------------------------------

#[test]
fn a_live_create_for_an_agent_puts_its_folder_first_on_the_pane_path() {
    let r = rig();
    let exe = r.tool("claude.exe");
    r.server
        .create(Path::new(LANE), &real_pane_vars(), Some(&exe))
        .unwrap();
    let env = r.created_env();
    let want_path = format!(
        "PATH={};C:\\Windows\\System32;D:\\tools\\bin;C:\\Windows",
        r.tools().display()
    );
    assert_eq!(
        env,
        [
            "KEITORA_PANE=1",
            r"KEITORA_BIN=C:\Users\x\bin\keitora.exe",
            &want_path
        ]
    );
    // A plain shell keeps the server's PATH; a caller's PATH is never taken.
    r.server
        .create(Path::new(LANE), &real_pane_vars(), None)
        .unwrap();
    assert!(r.created_env().iter().all(|kv| !kv.starts_with("PATH=")));
    let mut with_path = real_pane_vars();
    with_path.push(("PATH".into(), r"D:\evil".into()));
    assert!(is_refused(r.server.create(
        Path::new(LANE),
        &with_path,
        Some(&exe)
    )));
}

#[test]
fn a_create_for_an_agent_is_refused_before_the_gate_without_a_good_path() {
    let with = rig();
    assert!(is_refused(with.server.create(
        Path::new(LANE),
        &real_pane_vars(),
        Some(&with.tool("node.exe"))
    )));
    assert_eq!(creates(&with.fake), 0);
    assert_eq!(with.live.inner.calls(), 0, "no live read");
}

#[test]
fn a_live_run_types_each_agent_args_line_after_the_gate_checks_again() {
    for (cli, words) in every_live_line() {
        let r = rig();
        let exe = r.tool(match cli {
            CliKind::Claude => "claude.exe",
            CliKind::Codex => "codex.cmd",
            CliKind::Antigravity => "agy.exe",
        });
        let pane = r
            .server
            .create(Path::new(LANE), &real_pane_vars(), Some(&exe))
            .unwrap();
        let reads = r.live.inner.calls();
        let tail = strs(&words);
        r.server.run_agent(&pane.pane_id, &exe, &tail).unwrap();
        assert!(r.live.inner.calls() > reads, "the gate ran again");
        let mut want = format!("\"{}\"", exe.display());
        for w in &tail {
            want.push(' ');
            want.push_str(w);
        }
        want.push_str(AGENT_EXIT_SUFFIX);
        assert_eq!(r.runs(), [want]);
    }
}

#[test]
fn a_live_run_is_only_the_agent_its_pane_was_made_for() {
    let r = rig();
    let claude = r.tool("claude.exe");
    let codex = r.tool("codex.exe");
    let shell = r
        .server
        .create(Path::new(LANE), &real_pane_vars(), None)
        .unwrap();
    let for_claude = r
        .server
        .create(Path::new(LANE), &real_pane_vars(), Some(&claude))
        .unwrap();
    let codex_words = agent_args(CliKind::Codex, &ResumeDecision::Fresh, &opts(false));
    for (pane, exe, words) in [
        (&shell, &claude, Vec::new()),
        (&for_claude, &codex, strs(&codex_words)),
    ] {
        assert!(
            is_refused(r.server.run_agent(&pane.pane_id, exe, &words)),
            "{}",
            exe.display()
        );
    }
    // Words the live grammar refuses, and a closed pane.
    assert!(is_refused(r.server.run_agent(
        &for_claude.pane_id,
        &claude,
        &["--resume", "-x"]
    )));
    r.server.close(&for_claude.pane_id).unwrap();
    assert!(is_refused(r.server.run_agent(
        &for_claude.pane_id,
        &claude,
        &[]
    )));
    assert!(r.runs().is_empty());
}

#[test]
fn a_live_run_is_refused_when_the_gate_no_longer_clears_the_lane() {
    let r = rig();
    let exe = r.tool("claude.exe");
    let pane = r
        .server
        .create(Path::new(LANE), &real_pane_vars(), Some(&exe))
        .unwrap();
    r.live.busy.store(true, Ordering::SeqCst);
    let Err(ServerError::Refused(m)) = r.server.run_agent(&pane.pane_id, &exe, &[]) else {
        panic!("not refused");
    };
    assert_eq!(m, "the live herdr already has a pane there (p9)");
    assert!(r.runs().is_empty(), "nothing typed");
}

// ---- the agent update pane ------------------------------------------------------

/// The user's home, where an update pane opens.
const HOME: &str = r"C:\Users\x";

/// The last `workspace create`'s cwd.
fn created_cwd(r: &Rig) -> String {
    let calls = r.fake.calls();
    let create = calls
        .iter()
        .rev()
        .find(|c| c.first().map(String::as_str) == Some("workspace"))
        .expect("a create");
    create[3].clone()
}

#[test]
fn an_update_pane_opens_in_the_user_s_home_with_the_lane_env_and_no_cwd_lookup() {
    let r = rig_with(Some(HOME), Flip::quiet());
    let pane = r
        .server
        .create(Path::new(HOME), &real_pane_vars(), None)
        .unwrap();
    assert_eq!(created_cwd(&r), HOME);
    assert_eq!(
        r.created_env(),
        [
            "KEITORA_PANE=1",
            r"KEITORA_BIN=C:\Users\x\bin\keitora.exe",
            "NoDefaultCurrentDirectoryInExePath=1",
        ]
    );
    assert!(r.live.inner.calls() > 0, "the gate ran for the home");
    // Never an agent's pane: a run in it is refused.
    let words = agent_args(CliKind::Claude, &ResumeDecision::Fresh, &opts(true));
    assert!(is_refused(r.server.run_agent(
        &pane.pane_id,
        &r.tool("claude.exe"),
        &strs(&words)
    )));
    assert!(r.runs().is_empty());
    // A lane's plain shell is unchanged.
    r.server
        .create(Path::new(LANE), &real_pane_vars(), None)
        .unwrap();
    assert_eq!(
        r.created_env(),
        ["KEITORA_PANE=1", r"KEITORA_BIN=C:\Users\x\bin\keitora.exe"]
    );
}

#[test]
fn an_update_pane_is_only_a_plain_shell_in_the_home_with_the_lane_env() {
    let r = rig_with(Some(HOME), Flip::quiet());
    let mut extra = real_pane_vars();
    extra.push(("NoDefaultCurrentDirectoryInExePath".into(), "1".into()));
    let mut with_path = real_pane_vars();
    with_path.push(("PATH".into(), r"D:\evil".into()));
    let refusals = [
        // An agent in the home, a folder under or above it, and a caller's own variables.
        (HOME, real_pane_vars(), Some(r.tool("claude.exe"))),
        (r"C:\Users\x\Downloads", real_pane_vars(), None),
        (r"C:\Users", real_pane_vars(), None),
        (r"C:\Users\x\..\x", real_pane_vars(), None),
        (HOME, extra, None),
        (HOME, with_path, None),
        (HOME, Vec::new(), None),
    ];
    for (cwd, env, agent) in refusals {
        assert!(
            is_refused(r.server.create(Path::new(cwd), &env, agent.as_deref())),
            "{cwd} {env:?} {agent:?}"
        );
    }
    assert_eq!(creates(&r.fake), 0);
    assert_eq!(r.live.inner.calls(), 0, "no live read");
    // Without a home there is no update pane.
    {
        let r = rig_with(None, Flip::quiet());
        assert!(is_refused(r.server.create(
            Path::new(HOME),
            &real_pane_vars(),
            None
        )));
        assert_eq!(creates(&r.fake), 0);
    }
}

#[test]
fn an_update_pane_is_refused_while_the_live_herdr_has_a_pane_in_the_home() {
    let busy = Flip {
        inner: FakeLive::with_panes(vec![pane("p2", Some(r"C:\Users\x\repos\proj"))]),
        busy: AtomicBool::new(false),
    };
    let r = rig_with(Some(HOME), busy);
    assert!(is_refused(r.server.create(
        Path::new(HOME),
        &real_pane_vars(),
        None
    )));
    assert_eq!(creates(&r.fake), 0);
    assert!(r.live.inner.calls() > 0, "the gate read the live herdr");
}

/// A user home that isn't a plain drive folder (a UNC profile, a relative or dotted path)
/// costs only the update pane: the live home still starts and its lanes still open, and a
/// create in that home is refused.
#[test]
fn an_update_home_that_isn_t_a_plain_absolute_path_only_loses_the_update_pane() {
    for bad in [r"Users\x", r"C:\Users\x\..\y", r"\\srv\share\x"] {
        let r = rig_with(Some(bad), Flip::quiet());
        r.server
            .create(Path::new(LANE), &real_pane_vars(), None)
            .unwrap_or_else(|e| panic!("{bad}: the lane opens: {e:?}"));
        assert!(
            is_refused(r.server.create(Path::new(bad), &real_pane_vars(), None)),
            "{bad}"
        );
        assert_eq!(creates(&r.fake), 1, "{bad}");
    }
    assert!(is_plain_drive_dir(Path::new(HOME)));
    assert!(!is_plain_drive_dir(Path::new(r"\\srv\share\x")));
}

// ---- the managed CLI's folder ---------------------------------------------------

/// The installed Keitora's managed CLI folder, as a test names it.
const CLI: &str = r"C:\Users\x\AppData\Local\Keitora\bin";

/// A folder lookup answering `dir`, counting its calls.
fn counted(dir: Option<&'static str>) -> (CliDir, Arc<AtomicUsize>) {
    let n = Arc::new(AtomicUsize::new(0));
    let seen = n.clone();
    let cli = CliDir::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        dir.map(PathBuf::from)
    });
    (cli, n)
}

#[test]
fn every_real_projects_pane_starts_its_path_with_the_cli_folder() {
    let (cli, lookups) = counted(Some(CLI));
    let r = rig_full(Some(HOME), Flip::quiet(), Some(cli));
    assert_eq!(
        lookups.load(Ordering::SeqCst),
        0,
        "not before the first pane"
    );
    let server = r"C:\Windows\System32;D:\tools\bin;C:\Windows";
    // A plain shell (a restart's or a boot's), an agent and an update pane.
    r.server
        .create(Path::new(LANE), &real_pane_vars(), None)
        .unwrap();
    let shell_path = format!("PATH={CLI};{server}");
    assert_eq!(
        r.created_env(),
        [
            "KEITORA_PANE=1",
            r"KEITORA_BIN=C:\Users\x\bin\keitora.exe",
            &shell_path
        ]
    );
    let exe = r.tool("claude.exe");
    r.server
        .create(Path::new(LANE), &real_pane_vars(), Some(&exe))
        .unwrap();
    let agent_path = format!("PATH={CLI};{};{server}", r.tools().display());
    assert_eq!(r.created_env().last(), Some(&agent_path));
    r.server
        .create(Path::new(HOME), &real_pane_vars(), None)
        .unwrap();
    assert_eq!(
        r.created_env(),
        [
            "KEITORA_PANE=1",
            r"KEITORA_BIN=C:\Users\x\bin\keitora.exe",
            "NoDefaultCurrentDirectoryInExePath=1",
            &shell_path
        ]
    );
    assert_eq!(lookups.load(Ordering::SeqCst), 1, "looked up once");
    // A caller's own PATH is still refused.
    let mut with_path = real_pane_vars();
    with_path.push(("PATH".into(), CLI.into()));
    assert!(is_refused(r.server.create(
        Path::new(LANE),
        &with_path,
        None
    )));
}

#[test]
fn a_cli_folder_already_on_the_server_path_is_listed_once() {
    let (cli, _) = counted(Some(r"d:\TOOLS\bin\"));
    let r = rig_full(None, Flip::quiet(), Some(cli));
    r.server
        .create(Path::new(LANE), &real_pane_vars(), None)
        .unwrap();
    assert_eq!(
        r.created_env().last().map(String::as_str),
        Some(r"PATH=d:\TOOLS\bin\;C:\Windows\System32;C:\Windows")
    );
}

/// A lookup that finds nothing (the mirror failed with no copy), or a folder that isn't a
/// plain one, leaves each pane's PATH as it would be: the pane still opens.
#[test]
fn no_usable_cli_folder_leaves_the_panes_as_they_were() {
    for dir in [
        None,
        Some(r"bin\keitora"),
        Some(r"D:\a;b"),
        Some(r"\\srv\share\bin"),
    ] {
        let (cli, lookups) = counted(dir);
        let r = rig_full(None, Flip::quiet(), Some(cli));
        r.server
            .create(Path::new(LANE), &real_pane_vars(), None)
            .unwrap();
        assert_eq!(
            r.created_env(),
            ["KEITORA_PANE=1", r"KEITORA_BIN=C:\Users\x\bin\keitora.exe"],
            "{dir:?}"
        );
        let exe = r.tool("claude.exe");
        r.server
            .create(Path::new(LANE), &real_pane_vars(), Some(&exe))
            .unwrap();
        let want = format!(
            r"PATH={};C:\Windows\System32;D:\tools\bin;C:\Windows",
            r.tools().display()
        );
        assert_eq!(r.created_env().last(), Some(&want), "{dir:?}");
        assert_eq!(lookups.load(Ordering::SeqCst), 1, "{dir:?}");
    }
}

/// A refused create never runs the lookup (it may copy the CLI).
#[test]
fn a_refused_create_looks_nothing_up() {
    let (cli, lookups) = counted(Some(CLI));
    let r = rig_full(None, Flip::quiet(), Some(cli));
    let exe = r.tool("node.exe");
    assert!(is_refused(r.server.create(
        Path::new(LANE),
        &real_pane_vars(),
        Some(&exe)
    )));
    assert!(is_refused(r.server.create(
        Path::new(r"D:\elsewhere"),
        &real_pane_vars(),
        None
    )));
    assert_eq!(lookups.load(Ordering::SeqCst), 0);
}
