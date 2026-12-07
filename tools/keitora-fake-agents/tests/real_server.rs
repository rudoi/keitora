//! The fake agent on a home's REAL server: the pinned keitora-herdr started through the
//! same `Server` the app's host wraps, a pane made and the per-CLI fake run in it the
//! way the backend's sessions do (`workspace create` with the home's pane variables, then
//! `pane run`), the byte stream attached and a line typed through the app's own input path
//! (`ByteStream`, `Out::Input`), its echo read off the rendered screen (`TermModel`).
//!
//! Runs only with `KEITORA_TEST_HERDR_BIN` naming a built `keitora-herdr.exe` (with its
//! `conpty\` folder beside it), and skips with a note otherwise. The server's home, socket
//! and every folder it touches are in a temp folder; it is started with no inherited
//! `HERDR_*`, inside its own kill-on-close Job, and stopped (its PID checked gone)
//! before the test ends, also when an assertion fails. The live server is never touched.
#![allow(clippy::disallowed_methods)]
// tests of a crate that is its own process: they read their environment
// It launches agents, which start on Windows only for now.
#![cfg(windows)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use keitora_live::server::herdr::PaneInfo;
use keitora_live::server::lifecycle::{Ensured, LiveGate, LiveShellSpec, RealServerOps, Server};
use keitora_live::server::live_fakes::FakeLive;
use keitora_live::server::{ServerLife, ServerSettings};
use keitora_term::model::TermModel;
use keitora_term::stream::{ByteStream, Out, PaneId, Pump, Size};

const FAKE: &str = env!("CARGO_BIN_EXE_keitora-fake-agents");
const BIN_ENV: &str = "KEITORA_TEST_HERDR_BIN";
/// What the fake's pane launch prints first.
const BANNER: &str = "keitora fake agent: claude ready";
const PROMPT: &str = "claude>";
const WAIT: Duration = Duration::from_secs(20);
const SIZE: Size = Size {
    cols: 120,
    rows: 30,
};

/// A temp home, its real server and one pane running the fake as `bin\claude.exe`.
struct Rig {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    server: Arc<Server>,
    pid: u32,
    /// Set once the create answered (the rig exists first, so a failed create still stops
    /// the server).
    pane: Option<PaneInfo>,
    pane_env: Vec<(String, OsString)>,
    stopped: bool,
}

impl Rig {
    fn bin(&self) -> PathBuf {
        self.root.join("bin")
    }

    fn pane(&self) -> &PaneInfo {
        self.pane.as_ref().expect("the pane was made")
    }

    /// Stop the server: its Job emptied and its PID gone.
    fn stop(&mut self) {
        self.stopped = true;
        self.server.stop().expect("the server stops");
        let facts = self.server.last_stop().expect("a stop was recorded");
        assert_eq!(facts.pid, self.pid);
        assert!(facts.job_empty, "{facts:?}");
        assert!(facts.process_gone, "{facts:?}");
        assert!(!runs(self.pid), "pid {} still runs", self.pid);
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if !self.stopped {
            let _ = self.server.stop();
        }
    }
}

/// Whether `pid` still runs.
fn runs(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: plain Win32 calls on a handle this function opens and closes.
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let alive = GetExitCodeProcess(h, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let _ = CloseHandle(h);
        alive
    }
}

/// The herdr binary to test with, or `None` (with a note) when the variable is unset.
fn herdr_bin() -> Option<PathBuf> {
    match std::env::var_os(BIN_ENV) {
        Some(v) if !v.is_empty() => Some(PathBuf::from(v)),
        _ => {
            eprintln!("skipped: {BIN_ENV} is not set");
            None
        }
    }
}

/// Build the home, start its server and launch the fake in a pane, as the app does.
fn rig(bin: PathBuf) -> Rig {
    rig_with(bin, &[])
}

/// [`rig`], the fake started with the command-line `tail` (`claude.exe <tail> & exit`).
fn rig_with(bin: PathBuf, tail: &[&str]) -> Rig {
    let mut rig = home(bin);
    let pane = rig.agent_pane(tail);
    rig.pane = Some(pane);
    rig
}

/// Build the home and start its server, with no pane yet: a bare Test home (its data folder
/// `<root>\data`, its server's home `<root>\herdr`), its one lane `<root>\repos\proj`, and
/// the fake as the user's own `<root>\bin\claude.exe`.
fn home(bin: PathBuf) -> Rig {
    home_with(bin, ServerLife::KillOnClose)
}

/// [`home`], its server living as `life` says.
fn home_with(bin: PathBuf, life: ServerLife) -> Rig {
    let tmp = tempfile::Builder::new().prefix("kfr-").tempdir().unwrap();
    let th = keitora_test_home::TestHome::bare(&tmp.path().join("sb")).expect("a Test home");
    let root = th.root().to_path_buf();
    let lane = root.join("repos").join("proj");
    std::fs::create_dir_all(&lane).unwrap();
    std::fs::create_dir_all(th.bin()).unwrap();
    std::fs::copy(FAKE, th.bin().join("claude.exe")).unwrap();
    // The app hands its children the Test home's launch env: no inherited herdr variable.
    let vars = th.launch_env().expect("the Test home's launch env");
    // The home's pane variables: the pane marker and the Test home's Keitora homes.
    let pane_env: Vec<(String, OsString)> = vec![
        ("KEITORA_PANE".into(), "1".into()),
        ("KEITORA_HOME".into(), th.home().into_os_string()),
        (
            "KEITORA_CONFIG_HOME".into(),
            th.config_home().into_os_string(),
        ),
    ];
    let data = th.data();
    let spec = LiveShellSpec {
        rules: &keitora_live::server::platform::WindowsRules,
        server: ServerSettings {
            life,
            ..ServerSettings::for_tests(bin, th.herdr_home())
        },
        data_dir: &data,
        allowed: vec![lane],
        live: &[],
        vars: &vars,
        pane_vars: pane_env.clone(),
        app_dir: None,
        update_home: None,
        cli_dir: None,
        login_path: None,
    };
    let gate = || Ok(LiveGate::new(Arc::new(FakeLive::with_panes(Vec::new()))));
    let server =
        Arc::new(Server::live(gate, spec, Arc::new(RealServerOps)).expect("the home's server"));
    let ensured = server.ensure().expect("the server starts");
    assert!(matches!(ensured, Ensured::Started(_)), "{ensured:?}");
    let started = ensured.into_started();
    Rig {
        _tmp: tmp,
        root,
        server,
        pid: started.pid,
        pane: None,
        pane_env,
        stopped: false,
    }
}

impl Rig {
    /// The project lane every pane runs in.
    fn lane(&self) -> PathBuf {
        self.root.join("repos").join("proj")
    }

    /// A new pane in the lane, running the fake as `claude.exe <tail> & exit`.
    fn agent_pane(&self, tail: &[&str]) -> PaneInfo {
        let pane = self
            .server
            .create(
                &self.lane(),
                &self.pane_env,
                Some(&self.bin().join("claude.exe")),
            )
            .expect("workspace create");
        self.server
            .run_agent(&pane.pane_id, &self.bin().join("claude.exe"), tail)
            .expect("pane run");
        pane
    }

    /// Whether `pane_id` is in the server's pane list (a failed read fails the test).
    fn listed(&self, pane_id: &str) -> bool {
        self.server
            .list()
            .expect("pane list")
            .iter()
            .any(|p| p.pane_id == pane_id)
    }

    /// Poll the pane list every 100 ms, up to `cap`, until `pane_id` is gone.
    fn until_unlisted(&self, pane_id: &str, cap: Duration) -> bool {
        let deadline = Instant::now() + cap;
        loop {
            if !self.listed(pane_id) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Whether one of `pane_id`'s foreground processes is the fake's `claude.exe`, within
    /// [`WAIT`].
    fn until_runs_claude(&self, pane_id: &str) -> bool {
        let deadline = Instant::now() + WAIT;
        loop {
            let runs = self.server.process_info(pane_id).is_ok_and(|info| {
                info.pids.iter().any(|pid| {
                    self.server.process_image(*pid).is_some_and(|image| {
                        Path::new(&image)
                            .file_name()
                            .is_some_and(|n| n.eq_ignore_ascii_case("claude.exe"))
                    })
                })
            });
            if runs {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// The pane's stream on the app's own input path, rendered into a terminal model.
struct View {
    stream: ByteStream,
    model: TermModel,
    woken: mpsc::Receiver<()>,
}

impl View {
    fn attach(rig: &Rig) -> View {
        let (tx, woken) = mpsc::channel();
        let tx = Mutex::new(tx);
        let stream = ByteStream::connect(
            rig.server.stream_port(),
            PaneId(rig.pane().terminal_id.clone()),
            SIZE,
            0,
            Arc::new(move || {
                let _ = tx.lock().unwrap().send(());
            }),
        );
        View {
            stream,
            model: TermModel::new(SIZE.cols, SIZE.rows),
            woken,
        }
    }

    fn rows(&self) -> Vec<String> {
        let (_, rows) = self.model.size();
        (0..usize::from(rows))
            .map(|r| self.model.row_text(r))
            .collect()
    }

    /// The cursor sits right after a prompt that ends its row (the app's `typing_start`).
    fn at_prompt(&self) -> bool {
        let (row, col) = self.model.cursor();
        let text = self.model.row_text(row);
        text.ends_with('>') && col == text.chars().count()
    }

    /// Pump until `done` holds, or `None` after [`WAIT`].
    fn until(&mut self, mut done: impl FnMut(&View) -> bool) -> bool {
        let deadline = Instant::now() + WAIT;
        loop {
            let pump = self.stream.pump(&mut self.model);
            if done(self) {
                return true;
            }
            if matches!(pump, Pump::Ended(_)) || Instant::now() >= deadline {
                return false;
            }
            if !matches!(pump, Pump::Changed { more: true }) {
                let _ = self.woken.recv_timeout(Duration::from_millis(20));
            }
        }
    }
}

/// What the test knows when a wait fails: the screen, the server's read of the pane and
/// the bytes the fake read.
fn diagnosis(rig: &Rig, view: &View) -> String {
    let read = rig
        .server
        .read(&rig.pane().pane_id, 50)
        .unwrap_or_else(|e| format!("(no read: {e})"));
    let input = std::fs::read_to_string(rig.bin().join("claude.input"))
        .unwrap_or_else(|e| format!("(no input log: {e})"));
    format!(
        "screen:\n{}\n-- server read:\n{read}\n-- the fake's input (hex):\n{input}\n-- stream: {:?}",
        view.rows().join("\n"),
        view.stream.diagnostics()
    )
}

/// The echo of `echo <text>` as the app's session smoke reads it: the lowest row that
/// starts with `text` as output (`TermModel::find_output_row`, the smoke's `has_row`), and
/// the bare prompt on the row after it.
fn echo_row(model: &TermModel, text: &str) -> Option<usize> {
    let row = model.find_output_row(text)?;
    (model.row_text(row + 1) == PROMPT).then_some(row)
}

#[test]
fn a_line_typed_through_the_stream_echoes_in_the_fake_on_a_real_server() {
    let Some(bin) = herdr_bin() else { return };
    let mut rig = rig(bin);
    let mut view = View::attach(&rig);
    let ready = view.until(|v| v.rows().iter().any(|r| r.starts_with(BANNER)) && v.at_prompt());
    assert!(
        ready,
        "the fake never sat at its prompt\n{}",
        diagnosis(&rig, &view)
    );
    view.stream
        .send(Out::Input(b"echo x1\r".to_vec()))
        .expect("the stream takes input");
    let echoed = view.until(|v| echo_row(&v.model, "x1").is_some());
    assert!(echoed, "the echo never showed\n{}", diagnosis(&rig, &view));
    drop(view);
    rig.stop();
}

/// An id no transcript has.
const MISSING_ID: &str = "00000000-0000-4000-8000-00000000dead";

/// herdr drops a pane from `pane list` once its `& exit` shell ends: the fake refuses a
/// resume of a conversation it has no transcript for and exits, and the pane goes with it.
#[test]
fn a_pane_leaves_the_list_once_its_agent_exits() {
    let Some(bin) = herdr_bin() else { return };
    let mut rig = rig_with(bin, &["--resume", MISSING_ID]);
    let pane = rig.pane().pane_id.clone();
    let started = Instant::now();
    let gone = rig.until_unlisted(&pane, Duration::from_secs(10));
    eprintln!("pane {pane} left the list after {:?}", started.elapsed());
    let left = rig
        .server
        .list()
        .map(|l| l.iter().map(|p| p.pane_id.clone()).collect::<Vec<_>>());
    assert!(gone, "pane {pane} stayed in the list: {left:?}");
    rig.stop();
}

/// The fallback the backend performs, by hand: the missing resume's pane goes, a fresh
/// pane runs `claude` with no tail and is seen running it.
#[test]
fn a_missing_resume_falls_back_to_a_fresh_pane_end_to_end() {
    let Some(bin) = herdr_bin() else { return };
    let mut rig = rig_with(bin, &["--resume", MISSING_ID]);
    let first = rig.pane().pane_id.clone();
    assert!(
        rig.until_unlisted(&first, Duration::from_secs(10)),
        "the missing resume's pane stayed"
    );
    let second = rig.agent_pane(&[]);
    assert_ne!(second.pane_id, first);
    assert!(
        rig.until_runs_claude(&second.pane_id),
        "the fresh pane never ran claude: {:?}",
        rig.server.read(&second.pane_id, 50)
    );
    assert!(rig.listed(&second.pane_id));
    rig.stop();
}

/// A batch file under a neutral name: it appends `ran [<first arg>]` to `marker.log` beside
/// it and ends on its own, with no `exit` of any kind, so only the typed line's tail can end
/// the pane's shell.
const MARKER_CMD: &str = "@echo off\r\n>>\"%~dp0marker.log\" echo ran [%~1]\r\n";

impl Rig {
    /// `marker.log`'s lines, or none before the batch first ran.
    fn marker_lines(&self) -> Vec<String> {
        std::fs::read_to_string(self.bin().join("marker.log"))
            .map(|s| s.lines().map(|l| l.trim_end().to_string()).collect())
            .unwrap_or_default()
    }

    /// Poll `marker.log` every 100 ms, up to [`WAIT`], until it holds `line`.
    fn until_marked(&self, line: &str) -> bool {
        let deadline = Instant::now() + WAIT;
        loop {
            if self.marker_lines().iter().any(|l| l == line) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// A live agent may be an npm `.cmd` shim (or a `.bat` one), and cmd runs a batch named on
/// a line without `call` in place of the rest of a batch. At an interactive prompt the rest
/// of the typed line still runs: the `& exit` tail ends the pane's shell after the batch, so
/// a finished agent is a closed pane. Both shapes are checked, for both extensions: a line
/// typed at the pane's prompt through the stream, with an argument, and the server's own
/// `pane run` line.
#[test]
fn a_typed_cmd_agent_line_still_exits_its_pane() {
    let Some(bin) = herdr_bin() else { return };
    let mut rig = home(bin);
    for ext in ["cmd", "bat"] {
        let _ = std::fs::remove_file(rig.bin().join("marker.log"));
        batch_line_exits_its_pane(&mut rig, ext);
    }
    rig.stop();
}

/// [`a_typed_cmd_agent_line_still_exits_its_pane`] for a batch `claude.<ext>` (a lane runs
/// an agent CLI's shim only).
fn batch_line_exits_its_pane(rig: &mut Rig, ext: &str) {
    let marker = rig.bin().join(format!("claude.{ext}"));
    std::fs::write(&marker, MARKER_CMD).unwrap();

    // Typed at the pane's interactive cmd prompt, through the app's own input path.
    let pane = rig
        .server
        .create(&rig.lane(), &rig.pane_env, None)
        .expect("workspace create");
    rig.pane = Some(pane.clone());
    let mut view = View::attach(rig);
    let ready = view.until(View::at_prompt);
    assert!(
        ready,
        "{ext}: cmd never sat at its prompt\n{}",
        diagnosis(rig, &view)
    );
    let line = format!("\"{}\" arg1 & exit\r", marker.display());
    view.stream
        .send(Out::Input(line.into_bytes()))
        .expect("the stream takes input");
    assert!(
        rig.until_marked("ran [arg1]"),
        "{ext}: the batch never ran: {:?}\n{}",
        rig.marker_lines(),
        diagnosis(rig, &view)
    );
    let screen = view.rows().join("\n");
    drop(view);
    let started = Instant::now();
    assert!(
        rig.until_unlisted(&pane.pane_id, Duration::from_secs(10)),
        "{ext}: the typed line's `& exit` never ran: pane {} is still listed\n{screen}\n-- server read:\n{}",
        pane.pane_id,
        rig.server.read(&pane.pane_id, 50).unwrap_or_default()
    );
    eprintln!(
        "{ext}: typed pane left the list after {:?}",
        started.elapsed()
    );

    // The server's own line: `pane run <pane> "<bin>\claude.cmd" & exit`.
    let pane = rig
        .server
        .create(&rig.lane(), &rig.pane_env, Some(&marker))
        .expect("workspace create");
    rig.server
        .run_agent(&pane.pane_id, &marker, &[])
        .expect("pane run");
    assert!(
        rig.until_marked("ran []"),
        "{ext}: the batch never ran from pane run: {:?}\n{:?}",
        rig.marker_lines(),
        rig.server.read(&pane.pane_id, 50)
    );
    assert!(
        rig.until_unlisted(&pane.pane_id, Duration::from_secs(10)),
        "{ext}: pane run's `& exit` never ran: pane {} is still listed\n{:?}",
        pane.pane_id,
        rig.server.read(&pane.pane_id, 50)
    );
    assert_eq!(rig.marker_lines(), ["ran [arg1]", "ran []"], "{ext}");
}

/// A neutral stand-in named `npm.cmd`: it only echoes its arguments and sets an errorlevel.
const NPM_CMD: &str = "@echo fake npm %*\r\n@exit /b 7\r\n";

/// The agent update line as a `cmd` update pane is typed it (the program by its absolute
/// path, then the update's arguments, then the sentinel with `%^ERRORLEVEL%`), typed into a
/// real pane's `cmd` and submitted as the backend does (`send-text`, then Enter): the
/// program runs, and the sentinel comes back with its errorlevel.
#[test]
fn a_typed_update_line_runs_and_its_sentinel_carries_the_errorlevel() {
    use keitora_core::agent_updates::model::{
        parse_sentinel, render_run_line, ShellFamily, UpdateCommand,
    };
    let Some(bin) = herdr_bin() else { return };
    let mut rig = home(bin);
    let node = rig.root.parent().unwrap().join("node");
    std::fs::create_dir_all(&node).unwrap();
    let npm = node.join("npm.cmd");
    std::fs::write(&npm, NPM_CMD).unwrap();
    let cmd = UpdateCommand {
        program: npm.to_string_lossy().replace('\\', "/"),
        program_is_path: true,
        kind: keitora_core::agent_updates::model::InstallKind::Npm,
        args: "install -g @openai/codex@latest",
    };
    let line = render_run_line(&cmd, ShellFamily::Cmd, true);
    assert_eq!(
        line,
        format!(
            "\"{}\" install -g @openai/codex@latest & call echo __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%",
            npm.display()
        )
    );
    let pane = rig
        .server
        .create(&rig.lane(), &rig.pane_env, None)
        .expect("workspace create");
    rig.pane = Some(pane.clone());
    let read = |rig: &Rig| rig.server.read(&pane.pane_id, 50).unwrap_or_default();
    let until = |rig: &Rig, done: &dyn Fn(&str) -> bool| {
        let deadline = Instant::now() + WAIT;
        loop {
            let text = read(rig);
            if done(&text) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    assert!(
        until(&rig, &|t| t.lines().any(|l| l.trim_end().ends_with('>'))),
        "cmd never showed its prompt:\n{}",
        read(&rig)
    );
    rig.server
        .send_text(&pane.pane_id, &line)
        .expect("send-text");
    rig.server.send_keys(&pane.pane_id, "Enter").expect("Enter");
    assert!(
        until(&rig, &|t| parse_sentinel(t).is_some()),
        "no sentinel came back:\n{}",
        read(&rig)
    );
    let history = read(&rig);
    assert_eq!(parse_sentinel(&history), Some(7), "{history}");
    assert!(
        history
            .lines()
            .any(|l| l.trim() == "fake npm install -g @openai/codex@latest"),
        "the fake never ran:\n{history}"
    );
    rig.stop();
}

/// Put this test process in a kill-on-close Job that forbids breaking away, so a detached
/// server's breakaway is refused and the server (and its console hosts) start inside it: the
/// handle is never closed, so whatever is left dies with the test process at the latest.
fn contain_in_job() {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::AssignProcessToJobObject;
    use windows::Win32::System::Threading::GetCurrentProcess;
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let job = keitora_live::server::job::create_kill_on_close().expect("a job");
        // SAFETY: a job handle this process owns (kept open on purpose) and the pseudo
        // handle of the current process.
        unsafe { AssignProcessToJobObject(HANDLE(job), GetCurrentProcess()) }
            .expect("the test process joins its job");
    });
}

/// Pump `stream` into `model` until `done` holds (`Ok(true)`), it ends (`Err` with the
/// reason), or `cap` passes (`Ok(false)`).
fn pump_until(
    stream: &mut ByteStream,
    model: &mut TermModel,
    woken: &mpsc::Receiver<()>,
    cap: Duration,
    mut done: impl FnMut(&TermModel) -> bool,
) -> Result<bool, keitora_term::stream::EndReason> {
    let deadline = Instant::now() + cap;
    loop {
        let pump = stream.pump(model);
        if done(model) {
            return Ok(true);
        }
        if let Pump::Ended(reason) = pump {
            return Err(reason);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        if !matches!(pump, Pump::Changed { more: true }) {
            let _ = woken.recv_timeout(Duration::from_millis(20));
        }
    }
}

/// A stream on `target`, its model and its wake.
fn connect(
    target: &keitora_terminal::source::StreamTarget,
) -> (ByteStream, TermModel, mpsc::Receiver<()>) {
    let (tx, woken) = mpsc::channel();
    let tx = Mutex::new(tx);
    let stream = ByteStream::connect(
        target.port.clone(),
        target.pane.clone(),
        SIZE,
        0,
        Arc::new(move || {
            let _ = tx.lock().unwrap().send(());
        }),
    );
    (stream, TermModel::new(SIZE.cols, SIZE.rows), woken)
}

/// Type `echo <word>` and wait for its output row.
fn echoes(
    stream: &mut ByteStream,
    model: &mut TermModel,
    woken: &mpsc::Receiver<()>,
    word: &str,
) -> Result<bool, keitora_term::stream::EndReason> {
    // The shell may still be starting: wait for anything on screen first.
    pump_until(stream, model, woken, WAIT, |m| {
        let (_, rows) = m.size();
        (0..usize::from(rows)).any(|r| !m.row_text(r).trim().is_empty())
    })?;
    if stream
        .send(Out::Input(format!("echo {word}\r").into_bytes()))
        .is_err()
    {
        return Ok(false);
    }
    pump_until(stream, model, woken, WAIT, |m| {
        m.find_output_row(word).is_some()
    })
}

/// Whether a scratch pane's source reconnects to a detached server that crashed and was
/// started again by `Server::ensure` (the call the app's restart makes). It doesn't: the new
/// server has none of the old one's panes, so the old pane's stream never echoes again (it
/// ends with `PaneGone`, or is still retrying when the wait ends) and a new stream to the same
/// pane ends with `PaneGone`. What the app does instead is asserted: closing the lane's pane
/// and opening it again on the restarted server gives a working shell. The test records
/// whether a reconnect ever starts working, which would make the reopen unnecessary.
#[test]
fn a_restarted_detached_server_lets_a_pane_source_reconnect() {
    use keitora_live::server::herdr::RealRunner;
    use keitora_live::server::isolation::{pipe_name, EndpointProbe, ProcessId};
    use keitora_live::server::scratch_source::{fixed_ports, ScratchConfig, ScratchSource};
    use keitora_live::server::ServerOps;
    use keitora_terminal::source::TerminalSource;

    let Some(bin) = herdr_bin() else { return };
    // Detached, as the app runs it; the test's own Job still holds what it starts.
    contain_in_job();
    let mut rig = home_with(bin, ServerLife::Detached);
    let first = rig.pid;
    let home = rig.server.home().clone();
    let port: Arc<dyn keitora_term::stream::StreamPort> = Arc::new(
        keitora_term::stream::PipePort::new(home.sockets().client.clone()),
    );
    let source = ScratchSource::on(
        Arc::new(RealRunner {
            env: home.env().clone(),
        }),
        home.home().join("scratch"),
        ScratchConfig::default(),
        fixed_ports(port),
    )
    .expect("a scratch source on the home's server");
    let handle = futures::executor::block_on(source.open("proj", SIZE)).expect("a scratch pane");
    let (mut stream, mut model, woken) = connect(handle.stream());
    assert_eq!(
        echoes(&mut stream, &mut model, &woken, "before1"),
        Ok(true),
        "the pane never echoed before the crash"
    );

    // The crash: the server ends by PID, as a crash would end it.
    let start_time = RealServerOps
        .process(first)
        .expect("the server's facts")
        .start_time;
    RealServerOps
        .kill(
            ProcessId {
                pid: first,
                start_time,
            },
            home.bin(),
        )
        .expect("the server is ended");
    let deadline = Instant::now() + WAIT;
    while runs(first) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!runs(first), "the killed server still runs");
    // The dead server's pipes can linger a moment (this test's own stream still holds one
    // end); the app's recovery retries until they are gone, and this waits for that.
    let pipes = [&home.sockets().api, &home.sockets().client].map(|s| pipe_name(s));
    let deadline = Instant::now() + WAIT;
    while pipes
        .iter()
        .any(|p| RealServerOps.endpoint_probe(p) != EndpointProbe::Absent)
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(50));
    }
    let restarted = rig.server.ensure().expect("the server comes up again");
    assert!(matches!(restarted, Ensured::Started(_)), "{restarted:?}");
    let restarted = restarted.into_started().pid;
    assert_ne!(restarted, first);
    rig.pid = restarted;
    eprintln!("detached server: {first} killed, {restarted} after ensure");

    // Does the pane's own stream come back on the new server?
    let same = echoes(&mut stream, &mut model, &woken, "after1");
    eprintln!(
        "the old pane's stream after the restart: {same:?} ({:?})",
        stream.diagnostics()
    );
    drop(stream);
    // Does a new stream to the same pane attach?
    let (mut again, mut again_model, again_woken) = connect(handle.stream());
    let reattached = echoes(&mut again, &mut again_model, &again_woken, "after2");
    eprintln!("a new stream to the same pane: {reattached:?}");
    drop(again);
    let reconnects = same == Ok(true) || reattached == Ok(true);

    // The fallback: close the lane's pane and open it again on the restarted server.
    handle.detach();
    drop(handle);
    source.close("proj");
    let reopened =
        futures::executor::block_on(source.open("proj", SIZE)).expect("a reopened scratch pane");
    let (mut fresh, mut fresh_model, fresh_woken) = connect(reopened.stream());
    let fallback = echoes(&mut fresh, &mut fresh_model, &fresh_woken, "reopened1");
    eprintln!("close and reopen on the restarted server: {fallback:?}");
    drop(fresh);
    drop(reopened);
    drop(source);

    eprintln!(
        "RESULT: {}",
        if reconnects {
            "the pane source reconnects to the restarted server"
        } else {
            "the pane source does not reconnect; close and reopen works"
        }
    );
    assert_eq!(
        fallback,
        Ok(true),
        "closing and reopening the pane failed (reconnect: {same:?} / {reattached:?})"
    );
    assert!(runs(restarted));
    rig.stop();
}
