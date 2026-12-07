//! The user's own agents on a Mac's server: the pane each gets, the one line typed into it,
//! and everything that is refused with nothing typed.

use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::server::gate::LiveReads;
use crate::server::isolation::{Marker, PipeProbe};
use crate::server::live_fakes::{pane, FakePeers};

const LANE: &str = "/t/repos/proj";

/// A quiet machine that a live pane in the lane can open on.
struct Flip {
    quiet: FakePeers,
    busy: FakePeers,
    is_busy: AtomicBool,
}

impl Flip {
    fn new() -> Flip {
        let mut busy = FakePeers::healthy();
        busy.live.panes = Ok((1, vec![pane("p9", Some(LANE))]));
        Flip {
            quiet: FakePeers::stopped(),
            busy,
            is_busy: AtomicBool::new(false),
        }
    }

    fn now(&self) -> &FakePeers {
        match self.is_busy.load(Ordering::SeqCst) {
            true => &self.busy,
            false => &self.quiet,
        }
    }
}

impl LiveReads for Flip {
    fn markers(&self) -> (Option<Marker>, Option<Marker>) {
        self.now().markers()
    }
    fn process(&self, pid: u32) -> Option<ProcessFacts> {
        self.now().process(pid)
    }
    fn pipe_probe(&self) -> PipeProbe {
        self.now().pipe_probe()
    }
    fn live_api_socket(&self) -> PathBuf {
        self.now().live_api_socket()
    }
    fn status(&self) -> Result<ServerStatus, String> {
        self.now().status()
    }
    fn pane_list(&self) -> Result<(usize, Vec<PaneInfo>), String> {
        self.now().pane_list()
    }
    fn autorun(&self) -> Result<Vec<String>, String> {
        self.now().autorun()
    }
    fn canonical(&self, path: &Path) -> Option<PathBuf> {
        self.now().canonical(path)
    }
    fn proof(&self) -> OwnershipProof {
        OwnershipProof::SocketPeers
    }
    fn has_autorun(&self) -> bool {
        false
    }
    fn client_probe(&self) -> PipeProbe {
        self.now().client_probe()
    }
    fn api_peer(&self) -> Option<Peer> {
        self.now().api_peer()
    }
    fn client_peer(&self) -> Option<Peer> {
        self.now().client_peer()
    }
    fn user(&self) -> Option<u32> {
        self.now().user()
    }
    fn sockets_missing(&self) -> bool {
        self.now().sockets_missing()
    }
    fn any_stock_server(&self) -> Result<Option<u32>, String> {
        self.now().any_stock_server()
    }
}

/// How a rig's server differs from the usual one.
struct With {
    shell: &'static str,
    lang: &'static str,
    cli_dir: Option<CliDir>,
    login: Option<&'static str>,
    /// The folder of the CLIs, in the rig's own.
    tools: &'static str,
}

impl Default for With {
    fn default() -> With {
        With {
            shell: "/bin/zsh",
            lang: "",
            cli_dir: None,
            login: None,
            tools: "my tools",
        }
    }
}

/// A started server, and a folder of empty, executable CLIs that never run.
struct Rig {
    tmp: tempfile::TempDir,
    tools: PathBuf,
    server: Server,
    fake: Arc<Fake>,
    live: Arc<Flip>,
}

fn rig() -> Rig {
    rig_with(With::default())
}

fn rig_with(with: With) -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let tools = tmp.path().join(with.tools);
    for dir in [&tools, &tmp.path().join("app")] {
        std::fs::create_dir(dir).unwrap();
        for name in ["claude", "codex", "agy", "npm"] {
            let f = dir.join(name);
            std::fs::write(&f, "").unwrap();
            std::fs::set_permissions(&f, PermissionsExt::from_mode(0o755)).unwrap();
        }
    }
    let mut vars = vars();
    for (k, v) in &mut vars {
        if k == "SHELL" {
            *v = with.shell.into();
        }
    }
    vars.extend(os(&[("LANG", with.lang)]));
    let live = Arc::new(Flip::new());
    let reads: Arc<dyn LiveReads + Send + Sync> = live.clone();
    let spec = LiveShellSpec {
        rules: &MacRules,
        app_dir: Some(tmp.path().join("app")),
        cli_dir: with.cli_dir,
        login_path: with.login.map(|p| LoginPath::own(Some(p.into()))),
        ..spec(Path::new(DATA), &vars, ServerLife::Detached)
    };
    let home = ServerHome::live_shell(|| Ok(LiveGate::new(reads)), spec).unwrap();
    let fake = Fake::new(&home);
    let server = Server::new(home, fake.clone());
    server.ensure().unwrap();
    fake.w().log.clear();
    Rig {
        tmp,
        tools,
        server,
        fake,
        live,
    }
}

impl Rig {
    fn tool(&self, name: &str) -> PathBuf {
        self.tools.join(name)
    }

    fn create(&self, exe: &Path) -> Result<PaneInfo, ServerError> {
        self.server.create(Path::new(LANE), &pane_vars(), Some(exe))
    }

    /// The last call that ran, without its time limit.
    fn last_run(&self) -> String {
        let log = self.fake.log();
        let run = log.iter().rev().find(|l| l.starts_with("run ")).unwrap();
        run["run ".len()..].rsplit_once(' ').unwrap().0.to_string()
    }

    /// Assert that nothing was typed.
    fn typed_nothing(&self) {
        assert!(!self.fake.log().iter().any(|l| l.contains("pane run")));
    }
}

#[test]
fn an_agents_pane_starts_its_path_with_the_agents_folder() {
    let r = rig();
    r.create(&r.tool("claude")).unwrap();
    assert!(
        r.last_run()
            .ends_with(&format!("PATH={}:/usr/bin:/bin", r.tools.display())),
        "{}",
        r.last_run()
    );
    // The login shell's `PATH`, and the managed CLI's folder first.
    let r = rig_with(With {
        cli_dir: Some(CliDir::new(|| Some("/t/pane-bin".into()))),
        login: Some("/login/bin:/bin"),
        ..With::default()
    });
    r.create(&r.tool("codex")).unwrap();
    let want = format!("PATH=/t/pane-bin:{}:/login/bin:/bin", r.tools.display());
    assert!(r.last_run().ends_with(&want), "{}", r.last_run());
    r.server
        .create(Path::new(LANE), &pane_vars(), None)
        .unwrap();
    assert!(r.last_run().ends_with("PATH=/t/pane-bin:/login/bin:/bin"));
}

/// A folder a login shell's startup files could run something from is never in the `PATH`.
#[test]
fn an_agents_folder_a_shell_could_read_into_stays_out_of_the_path() {
    let r = rig_with(With {
        tools: "a $(x) `y`",
        ..With::default()
    });
    let exe = r.tool("claude");
    let pane = r.create(&exe).unwrap();
    assert!(r.last_run().ends_with("PATH=/usr/bin:/bin"));
    r.server.run_agent(&pane.pane_id, &exe, &[]).unwrap();
    let want = format!("pane run {} exec '{}'", pane.pane_id, exe.display());
    assert_eq!(r.last_run(), want);
}

#[test]
fn each_cli_is_run_by_exactly_the_exec_line_its_grammar_gives() {
    use keitora_core::resume::{build_agent_args, ResumeDecision};
    for shell in ["/bin/zsh", "/bin/bash"] {
        let r = rig_with(With {
            shell,
            ..With::default()
        });
        for cli in keitora_tasks::CliKind::ALL {
            let exe = r.tool(cli.spec().binary);
            let resume = ResumeDecision::Resume {
                cli,
                id: "abc-123".into(),
            };
            for d in [ResumeDecision::Fresh, ResumeDecision::Continue, resume] {
                let words = build_agent_args(cli, true, &d);
                let tail: Vec<&str> = words.iter().map(String::as_str).collect();
                let pane = r.create(&exe).unwrap();
                r.server.run_agent(&pane.pane_id, &exe, &tail).unwrap();
                let mut want = format!("pane run {} exec '{}'", pane.pane_id, exe.display());
                for w in &words {
                    want = format!("{want} {w}");
                }
                assert_eq!(r.last_run(), want);
            }
        }
    }
}

#[test]
fn an_agent_that_may_not_run_makes_no_pane() {
    let r = rig();
    let plain = r.tool("plain");
    std::fs::create_dir(&plain).unwrap();
    std::fs::write(plain.join("claude"), "").unwrap();
    std::fs::set_permissions(plain.join("claude"), PermissionsExt::from_mode(0o644)).unwrap();
    for bad in [
        r.tool("npm"),
        r.tool("gone/claude"),
        r.tool("../my tools/claude"),
        plain.join("claude"),
        r.tmp.path().join("app").join("claude"),
        "claude".into(),
        "/it's/claude".into(),
    ] {
        assert!(
            matches!(r.create(&bad), Err(ServerError::Refused(_))),
            "{bad:?}"
        );
    }
    untouched(&r.fake);
}

#[test]
fn only_the_agent_a_pane_was_made_for_runs_in_it_with_its_own_words() {
    let r = rig();
    let (claude, codex) = (r.tool("claude"), r.tool("codex"));
    let shell = r
        .server
        .create(Path::new(LANE), &pane_vars(), None)
        .unwrap();
    let pane = r.create(&claude).unwrap();
    let run = |pane: &str, exe: &Path, tail: &[&str]| r.server.run_agent(pane, exe, tail);
    let m = why(run(&shell.pane_id, &claude, &[]));
    assert!(m.contains("was not made for the agent"), "{m}");
    let m = why(run(&pane.pane_id, &codex, &[]));
    assert!(
        m.contains("not a tail") || m.contains("was not made"),
        "{m}"
    );
    let m = why(run("p99", &claude, &[]));
    assert!(m.contains("is not ours"), "{m}");
    for bad in [
        &["--help"][..],
        &["; ls"],
        &["--resume", "a b"],
        &["--resume", "-x"],
        &["--resume"],
        &[""],
    ] {
        assert!(run(&pane.pane_id, &claude, bad).is_err(), "{bad:?}");
    }
    // Another spelling of the same file is another program here.
    let other = r.tools.join("claude");
    let other = PathBuf::from(other.to_str().unwrap().replace("my tools", "MY TOOLS"));
    assert!(run(&pane.pane_id, &other, &[]).is_err());
    r.typed_nothing();
    run(&pane.pane_id, &claude, &["--continue"]).unwrap();
}

#[test]
fn an_agent_is_not_typed_once_the_gate_no_longer_clears_the_lane() {
    let r = rig();
    let exe = r.tool("claude");
    let pane = r.create(&exe).unwrap();
    r.live.is_busy.store(true, Ordering::SeqCst);
    assert_eq!(
        why(r.server.run_agent(&pane.pane_id, &exe, &[])),
        "the live herdr already has a pane there (p9)"
    );
    r.typed_nothing();
    assert!(r.create(&exe).is_err());
}

#[test]
fn an_agent_removed_or_made_unrunnable_after_its_pane_opened_is_not_typed() {
    let r = rig();
    let exe = r.tool("claude");
    let pane = r.create(&exe).unwrap();
    std::fs::set_permissions(&exe, PermissionsExt::from_mode(0o644)).unwrap();
    assert!(why(r.server.run_agent(&pane.pane_id, &exe, &[])).ends_with("is not executable"));
    std::fs::remove_file(&exe).unwrap();
    assert!(why(r.server.run_agent(&pane.pane_id, &exe, &[])).ends_with("is not a file"));
    r.typed_nothing();
}

#[test]
fn a_shell_the_line_is_not_written_for_opens_plain_and_starts_no_agent() {
    let r = rig_with(With {
        shell: "/bin/sh",
        ..With::default()
    });
    let says = "the pane's shell sh can't start an agent: set your login shell to zsh, bash or \
                fish";
    assert_eq!(why(r.server.home().agent_shell(None)), says);
    assert_eq!(why(r.create(&r.tool("claude"))), says);
    untouched(&r.fake);
    let pane = r
        .server
        .create(Path::new(LANE), &pane_vars(), None)
        .unwrap();
    assert!(r
        .server
        .run_agent(&pane.pane_id, &r.tool("claude"), &[])
        .is_err());
    r.typed_nothing();
}

/// Without a UTF-8 locale bash reads the bytes of such a letter as keys.
#[test]
fn bash_starts_an_agent_past_ascii_only_with_a_utf8_locale() {
    let tried = |shell, lang| {
        let r = rig_with(With {
            shell,
            lang,
            tools: "outils é日",
            ..With::default()
        });
        let exe = r.tool("claude");
        r.create(&exe)
            .and_then(|p| r.server.run_agent(&p.pane_id, &exe, &[]))
            .map(|()| r.last_run())
    };
    assert!(why(tried("/bin/bash", "")).contains("can't be typed into bash"));
    assert!(why(tried("/bin/bash", "C")).contains("can't be typed into bash"));
    for (shell, lang) in [("/bin/bash", "en_US.UTF-8"), ("/bin/zsh", "")] {
        assert!(tried(shell, lang).unwrap().ends_with("é日/claude'"));
    }
}

#[test]
fn no_agent_runs_in_an_update_pane() {
    let r = rig();
    let home = Path::new("/Users/x");
    let exe = r.tool("claude");
    assert!(r.server.create(home, &pane_vars(), Some(&exe)).is_err());
    let pane = r.server.create(home, &pane_vars(), None).unwrap();
    assert!(r.server.run_agent(&pane.pane_id, &exe, &[]).is_err());
    r.typed_nothing();
}

#[test]
fn the_managed_folder_is_looked_up_once_and_only_past_the_checks() {
    let n = Arc::new(AtomicU32::new(0));
    let seen = n.clone();
    let r = rig_with(With {
        cli_dir: Some(CliDir::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
            Some("/t/pane-bin".into())
        })),
        ..With::default()
    });
    assert!(r.create(&r.tool("npm")).is_err());
    assert_eq!(n.load(Ordering::SeqCst), 0);
    for _ in 0..2 {
        r.create(&r.tool("claude")).unwrap();
    }
    assert_eq!(n.load(Ordering::SeqCst), 1);
}
