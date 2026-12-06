//! The fork's server inside the app: a private server started through every
//! guard, a Scratch source aimed at it, and the teardown that accounts for
//! every pane before the Job ends it.
//!
//! The live servers are only ever read here: a stock herdr's markers, its
//! process, its `status server --json` and its `pane list` (only when one runs),
//! and the managed server's markers and process (never a herdr call). Nothing is
//! started, stopped or closed on either.

use super::*;
use keitora_live::server::herdr::PaneInfo;
use keitora_live::server::scratch::{Ledger, LedgerEntry};
#[cfg(windows)]
use keitora_live::server::scratch_source::{fixed_ports, ScratchConfig, ScratchSource};
use keitora_terminal::text::resolve_path;

/// The perf switches, set on the private server only: the forced attach
/// render gated, attach input marked interactive, 1 ms timers.
pub const FORK_SERVER_VARS: [(&str, &str); 3] = [
    ("KEITORA_PERF_INPUT_RENDER", "1"),
    ("KEITORA_PERF_INTERACTIVE", "1"),
    ("KEITORA_PERF_TIMER", "1"),
];

/// The fork's trace switch: it takes the file the server writes its trace to.
pub const PERF_TRACE_VAR: &str = "KEITORA_PERF_TRACE";

/// The trace file's name in the private home.
pub const PERF_TRACE_FILE: &str = "perf-trace.txt";

/// The private server's variables, as the guards take them: [`FORK_SERVER_VARS`], plus
/// [`PERF_TRACE_VAR`] pointing at `<trace_home>\perf-trace.txt` when a trace is asked for.
/// The trace path is always built here, under the private home, never taken from an
/// operator.
pub fn fork_server_vars(trace_home: Option<&Path>) -> Vec<(String, OsString)> {
    let mut vars: Vec<(String, OsString)> = FORK_SERVER_VARS
        .iter()
        .map(|(k, v)| (k.to_string(), OsString::from(v)))
        .collect();
    if let Some(home) = trace_home {
        vars.push((
            PERF_TRACE_VAR.to_string(),
            home.join(PERF_TRACE_FILE).into_os_string(),
        ));
    }
    vars
}

/// Whether this process's environment `vars` asks for a fork trace (`KEITORA_PERF_TRACE=1`).
pub fn trace_asked(vars: &[(OsString, OsString)]) -> bool {
    keitora_live::server::herdr::lookup(vars, PERF_TRACE_VAR)
        .is_some_and(|v| v == std::ffi::OsStr::new("1"))
}

/// The bundled ConPTY next to the binary: the exact set the fork requires on x64 (it refuses
/// any other set, and without one silently falls back to the system ConPTY).
pub use keitora_core::herdr_bundle::CONPTY_FILES;

/// The spellings a path is compared by: as given, and as the filesystem
/// names it ([`resolve_path`]: `..` folded, 8.3 short names made long, links
/// followed). A check that refuses on any of them refuses on both.
fn spellings(path: &Path) -> [String; 2] {
    [
        normalize_path(&path.to_string_lossy()),
        normalize_path(&resolve_path(path).to_string_lossy()),
    ]
}

/// Refuse a private server binary that is the installed herdr or lives under a live
/// home (`.herdr`, `.keitora`, the Keitora home), and one without its bundled
/// `conpty\` folder. Every path is compared both as given and resolved, so a
/// `..`, an 8.3 short name or a link cannot dress up a live path. `is_file` is
/// the filesystem, faked in tests.
pub fn check_patched_bin(
    bin: &Path,
    live_exe: Option<&Path>,
    vars: &[(OsString, OsString)],
    is_file: &dyn Fn(&Path) -> bool,
) -> Result<(), IsolationError> {
    let b = spellings(bin);
    if live_exe.is_some_and(|l| {
        let l = spellings(l);
        b.iter().any(|b| l.contains(b))
    }) {
        return Err(IsolationError::Refused(
            "the patched binary is the installed herdr".into(),
        ));
    }
    let mut homes: Vec<PathBuf> = Vec::new();
    if let Some(p) = keitora_live::server::herdr::lookup(vars, "USERPROFILE") {
        homes.push(PathBuf::from(p).join(".herdr"));
        homes.push(PathBuf::from(p).join(".keitora"));
    }
    homes.extend(keitora_live::server::herdr::keitora_home(vars));
    let under_home = homes.iter().any(|h| {
        let h = spellings(h);
        b.iter().any(|b| h.iter().any(|h| is_under(b, h)))
    });
    if under_home {
        return Err(IsolationError::Refused(
            "the patched binary lies under a live home (the installed herdr's path)".into(),
        ));
    }
    if !is_file(bin) {
        return Err(IsolationError::Refused(format!(
            "no patched herdr at {} (run the keitora-herdr fork build, scripts/herdr-fork-build.py)",
            bin.display()
        )));
    }
    let dir = bin.parent().unwrap_or_else(|| Path::new(""));
    for f in CONPTY_FILES {
        if !is_file(&dir.join(f)) {
            return Err(IsolationError::Refused(format!(
                "{f} is missing next to the patched herdr"
            )));
        }
    }
    Ok(())
}

/// How the live server's panes differ between two `pane list`s.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneDiff {
    /// Gone after.
    pub missing: Vec<String>,
    /// Still there with other ids or another cwd.
    pub changed: Vec<String>,
    /// Not there before.
    pub new: Vec<String>,
}

impl PaneDiff {
    /// No pane was closed or changed. New panes are someone else's doing (the
    /// live server's own sessions); they are counted, never ours.
    pub fn untouched(&self) -> bool {
        self.missing.is_empty() && self.changed.is_empty()
    }

    pub fn identical(&self) -> bool {
        self.untouched() && self.new.is_empty()
    }
}

/// Compare two `pane list`s by pane id.
pub fn pane_diff(before: &[PaneInfo], after: &[PaneInfo]) -> PaneDiff {
    let mut d = PaneDiff::default();
    for b in before {
        match after.iter().find(|a| a.pane_id == b.pane_id) {
            None => d.missing.push(b.pane_id.clone()),
            Some(a) if a != b => d.changed.push(b.pane_id.clone()),
            Some(_) => {}
        }
    }
    d.new = after
        .iter()
        .filter(|a| !before.iter().any(|b| b.pane_id == a.pane_id))
        .map(|a| a.pane_id.clone())
        .collect();
    d
}

/// Panes a ledger's `run` created and never closed.
pub fn ledger_open(entries: &[LedgerEntry], run: &str) -> Vec<String> {
    let mut open: Vec<String> = Vec::new();
    for e in entries {
        match e {
            LedgerEntry::Created {
                run: r, pane_id, ..
            } if r == run => open.push(pane_id.clone()),
            LedgerEntry::Closed { pane_id, .. } => open.retain(|p| p != pane_id),
            _ => {}
        }
    }
    open
}

/// What a started session found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStart {
    /// The private server's PID (its markers name it).
    pub pid: u32,
    /// Both live servers, recorded before the start.
    pub live: LiveServers,
    pub version: Option<String>,
    /// The isolated config dir's evidence.
    pub evidence: Vec<String>,
    /// Panes on the stock live server once the start was verified, before any work on the
    /// private server (`None`: no stock server ran).
    pub live_panes: Option<usize>,
    pub server_vars: Vec<String>,
}

/// The stock live server's client and its `pane list`, read only, when the guards' capture
/// recorded a stock server (`stock`): the one decision on whether a stock server runs, so
/// the pane accounting can never disagree with the guards. `None` with no stock server (no
/// call is made); a recorded stock server with no installed binary to read it
/// (`live_runner`), or whose pane list fails, fails closed.
pub fn stock_panes(
    stock: Option<&LiveIdentity>,
    live_runner: Option<Arc<dyn Runner>>,
) -> Result<Option<(HerdrClient, Vec<PaneInfo>)>, IsolationError> {
    if stock.is_none() {
        return Ok(None);
    }
    let runner = live_runner.ok_or_else(|| IsolationError::Live(STOCK_UNREADABLE.into()))?;
    let live = HerdrClient::new(runner, OwnedPanes::new());
    let panes = live
        .pane_list()
        .map_err(|e| IsolationError::Live(format!("pane list: {e}")))?;
    Ok(Some((live, panes)))
}

/// What a teardown found. `issues` is empty for a clean one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionReport {
    pub issues: Vec<String>,
    /// Panes on the private server just before its Job ended (0: the source
    /// closed every one), and of those the ones under the scratch root.
    pub iso_panes_left: Option<usize>,
    pub iso_panes_under_root: Option<usize>,
    /// Panes the private ledger created and never closed.
    pub ledger_open: Vec<String>,
    /// The guards' teardown.
    pub teardown: Option<TeardownReport>,
    /// The stock live server's `pane list` once the start was verified and after the
    /// teardown (`None`: the guards recorded no stock server, so no list was taken).
    pub live_before: Option<usize>,
    pub live_after: Option<usize>,
    pub live_diff: Option<PaneDiff>,
}

impl SessionStart {
    /// The stock live server's PID, recorded before the start (`None`: no stock server ran).
    pub fn live_pid(&self) -> Option<u32> {
        self.live.stock.as_ref().map(LiveIdentity::pid)
    }

    /// The managed server's PID, recorded before the start (`None`: none ran, or there was
    /// none to protect).
    pub fn managed_pid(&self) -> Option<u32> {
        self.live.managed.as_ref().map(LiveIdentity::pid)
    }
}

impl SessionReport {
    pub fn clean(&self) -> bool {
        self.issues.is_empty()
    }
}

/// A private fork server with every guard passed. Dropping it without
/// [`PatchedSession::teardown`] still terminates its Job.
pub struct PatchedSession {
    server: IsolatedServer,
    /// The stock live server, read only, and its panes before the start; `None` when none
    /// ran at the start.
    live: Option<(HerdrClient, Vec<PaneInfo>)>,
    /// The private home; the server's trace, when one was asked for, is written here.
    home: PathBuf,
    root: PathBuf,
    start: SessionStart,
}

impl PatchedSession {
    pub fn start_info(&self) -> &SessionStart {
        &self.start
    }

    /// Where the private server writes its trace ([`PERF_TRACE_FILE`] in the private home);
    /// the file exists only when the run asked for one ([`trace_asked`]).
    pub fn trace_file(&self) -> PathBuf {
        self.home.join(PERF_TRACE_FILE)
    }

    /// Start a private server from `bin` through every guard, in a fresh
    /// `<temp>\keitora-perf\kgp-<id>` home, and a Scratch source aimed at
    /// it (ledger and pane cwds under `<home>\scratch`). A stock live herdr is
    /// optional: when the guards' capture found one ([`stock_panes`]), its
    /// `pane list` is taken once the start is verified and compared at
    /// teardown; when none runs, no stock call is made. Any failure after the
    /// spawn has already torn the server down.
    #[cfg(windows)]
    #[allow(clippy::disallowed_methods)] // removed when the isolated launcher is deleted
    pub fn start(
        bin: PathBuf,
        config: ScratchConfig,
    ) -> Result<(Self, ScratchSource), IsolationError> {
        use keitora_live::server::herdr::LiveReadOnly;
        let vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        // The stock herdr is optional now: without one, nothing reads a stock server.
        let live_env = match super::live_herdr_env(&vars) {
            Ok(env) => Some(env),
            Err(e) => {
                eprintln!("keitora-harness: no stock herdr installed ({e})");
                None
            }
        };
        check_patched_bin(
            &bin,
            live_env.as_ref().map(|e| e.exe.as_path()),
            &vars,
            &|p: &Path| p.is_file(),
        )?;
        let home = std::env::temp_dir().join(PERF_DIR).join(new_run_id());
        let trace_home = trace_asked(&vars).then_some(home.as_path());
        let server_vars = fork_server_vars(trace_home);
        let shown_vars: Vec<String> = server_vars
            .iter()
            .map(|(k, v)| format!("{k}={}", v.to_string_lossy()))
            .collect();
        let guards = Guards::for_process(bin, home, server_vars, live_env.clone())?;
        let guards = Arc::new(guards);
        let server = guards.clone().start()?;
        // Read-only: the stock live server's panes, to show afterwards none was touched;
        // only when the guards' own capture found a stock server, so one decision covers
        // both.
        let live_runner = live_env.map(|env| Arc::new(LiveReadOnly::over(env)) as Arc<dyn Runner>);
        let live = match stock_panes(server.live.stock.as_ref(), live_runner) {
            Ok(live) => live,
            Err(cause) => {
                let teardown = match server.teardown() {
                    Ok(_) => Vec::new(),
                    Err(IsolationError::Teardown(issues)) => issues,
                    Err(e) => vec![e.to_string()],
                };
                return Err(IsolationError::Aborted {
                    cause: Box::new(cause),
                    teardown,
                });
            }
        };
        let report = server.start_report.clone();
        let start = SessionStart {
            pid: server.pid,
            live: server.live.clone(),
            version: None,
            evidence: report.map(|r| r.evidence).unwrap_or_default(),
            live_panes: live.as_ref().map(|(_, before)| before.len()),
            server_vars: shown_vars,
        };
        let home = guards.target().home.clone();
        let root = home.join("scratch");
        let mut session = Self {
            server,
            live,
            home,
            root,
            start,
        };
        session.start.version =
            HerdrClient::new(Arc::new(session.server.runner()), OwnedPanes::new())
                .server_up()
                .ok()
                .and_then(|s| s.version);
        // The panes' streams go to the client socket the guards checked.
        let port: Arc<dyn keitora_term::stream::StreamPort> = Arc::new(
            keitora_term::stream::PipePort::new(guards.iso_sockets().client.clone()),
        );
        let source = ScratchSource::on(
            Arc::new(session.server.runner()),
            session.root.clone(),
            config,
            fixed_ports(port),
        );
        match source {
            Ok(source) => Ok((session, source)),
            Err(e) => {
                let report = session.teardown();
                Err(IsolationError::Aborted {
                    cause: Box::new(IsolationError::Spawn(format!("scratch source: {e}"))),
                    teardown: report.issues,
                })
            }
        }
    }

    /// The private server is still running.
    pub fn check_alive(&self) -> Result<(), IsolationError> {
        self.server.check_alive()
    }

    /// One message once the private server has exited
    /// ([`IsolatedServer::exit_signal`]).
    pub fn exit_signal(&self) -> Result<async_channel::Receiver<Option<i32>>, IsolationError> {
        self.server.exit_signal()
    }

    /// Account for the private server's panes, end its Job through the guards'
    /// teardown (never `server stop`), then compare the live `pane list` with
    /// the one from before the start. The Scratch source must be dropped
    /// first, so its panes are closed. Every step runs.
    pub fn teardown(self) -> SessionReport {
        let mut r = SessionReport {
            live_before: self.live.as_ref().map(|(_, before)| before.len()),
            ..SessionReport::default()
        };
        let iso = HerdrClient::new(Arc::new(self.server.runner()), OwnedPanes::new());
        match iso.pane_list() {
            Ok(panes) => {
                let root = keitora_live::server::scratch::canonical_root(&self.root);
                let under =
                    keitora_live::server::scratch::count_under(&panes, &root.to_string_lossy());
                if !panes.is_empty() {
                    r.issues
                        .push(format!("{} panes left on the private server", panes.len()));
                }
                r.iso_panes_left = Some(panes.len());
                r.iso_panes_under_root = Some(under);
            }
            Err(e) => r.issues.push(format!("private pane list: {e}")),
        }
        let ledger = Ledger::new(self.root.join("ledger.jsonl"));
        match ledger.read_all() {
            Ok(entries) => {
                // Every run in the private ledger is this process's.
                let mut runs: Vec<String> = entries
                    .iter()
                    .filter_map(|e| match e {
                        LedgerEntry::Created { run, .. } => Some(run.clone()),
                        _ => None,
                    })
                    .collect();
                runs.dedup();
                r.ledger_open = runs
                    .iter()
                    .flat_map(|run| ledger_open(&entries, run))
                    .collect();
                if !r.ledger_open.is_empty() {
                    r.issues
                        .push(format!("ledger left {} panes open", r.ledger_open.len()));
                }
            }
            Err(e) => r.issues.push(format!("private ledger: {e}")),
        }
        match self.server.teardown() {
            Ok(t) => r.teardown = Some(t),
            Err(IsolationError::Teardown(issues)) => r.issues.extend(issues),
            Err(e) => r.issues.push(e.to_string()),
        }
        // The stock pane diff runs only when a stock server ran at the start.
        let Some((live, live_before)) = &self.live else {
            return r;
        };
        match live.pane_list() {
            Ok(after) => {
                let d = pane_diff(live_before, &after);
                if !d.untouched() {
                    r.issues.push(format!(
                        "live panes touched: missing {:?}, changed {:?}",
                        d.missing, d.changed
                    ));
                }
                r.live_after = Some(after.len());
                r.live_diff = Some(d);
            }
            Err(e) => r.issues.push(format!("live pane list after: {e}")),
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    fn pane(id: &str, cwd: &str) -> PaneInfo {
        PaneInfo {
            workspace_id: format!("w{id}"),
            pane_id: id.into(),
            terminal_id: format!("t{id}"),
            cwd: Some(cwd.into()),
        }
    }

    #[test]
    fn the_server_vars_are_the_three_switches_and_pass_the_guard() {
        let vars = fork_server_vars(None);
        assert_eq!(vars.len(), 3);
        assert!(vars
            .iter()
            .all(|(k, v)| k.starts_with("KEITORA_PERF_") && v == "1"));
        assert_eq!(check_server_vars(&vars), Ok(()));
    }

    #[test]
    fn the_installed_herdr_and_live_homes_are_refused() {
        let vars = os(&[("USERPROFILE", r"C:\Users\x"), ("KEITORA_HOME", r"D:\kh")]);
        let live = PathBuf::from(
            r"C:\Users\x\.herdr\packages\standalone\releases\0.9.5-x86_64-pc-windows-msvc\herdr.exe",
        );
        let all = |_: &Path| true;
        let refused = |bin: &str| {
            matches!(
                check_patched_bin(Path::new(bin), Some(&live), &vars, &all),
                Err(IsolationError::Refused(_))
            )
        };
        assert!(refused(&live.to_string_lossy()));
        assert!(refused(
            &live.to_string_lossy().to_uppercase().replace('\\', "/")
        ));
        assert!(refused(r"C:\Users\x\.herdr\bin\herdr.exe"));
        assert!(refused(r"C:\Users\x\.keitora\herdr.exe"));
        assert!(refused(r"D:\kh\herdr\herdr.exe"));
        let ok = r"C:\Users\x\AppData\Local\keitora-gpui-poc\herdr-patched\herdr.exe";
        assert_eq!(
            check_patched_bin(Path::new(ok), Some(&live), &vars, &all),
            Ok(())
        );
    }

    /// The 8.3 short name of an existing path, if the volume makes them.
    #[cfg(windows)]
    fn short_name(path: &Path) -> Option<PathBuf> {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut buf = vec![0u16; 1024];
        // SAFETY: a nul-terminated input and a buffer of the length passed.
        let n = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
        let n = usize::try_from(n)
            .ok()
            .filter(|&n| n > 0 && n < buf.len())?;
        let short = PathBuf::from(OsString::from_wide(&buf[..n]));
        (short != path).then_some(short)
    }

    #[cfg(windows)]
    #[test]
    fn a_live_path_spelled_another_way_is_still_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = keitora_terminal::text::resolve_path(dir.path());
        let profile = root.join("profile");
        let live = root.join("installed-herdr-release").join("herdr.exe");
        for d in [
            profile.join(".herdr").join("bin"),
            live.parent().unwrap().into(),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(&live, b"").unwrap();
        std::fs::write(profile.join(".herdr").join("bin").join("herdr.exe"), b"").unwrap();
        let vars = vec![(
            OsString::from("USERPROFILE"),
            profile.clone().into_os_string(),
        )];
        let all = |_: &Path| true;
        let refused = |bin: &Path| {
            matches!(
                check_patched_bin(bin, Some(&live), &vars, &all),
                Err(IsolationError::Refused(_))
            )
        };
        // `..` walks back into a live home, or onto the installed binary.
        assert!(refused(
            &profile
                .join("elsewhere")
                .join("..")
                .join(".herdr")
                .join("bin")
                .join("herdr.exe")
        ));
        assert!(refused(
            &live
                .parent()
                .unwrap()
                .join("sub")
                .join("..")
                .join("herdr.exe")
        ));
        // The installed binary by its 8.3 short name.
        if let Some(short) = short_name(&live) {
            assert!(refused(&short), "{}", short.display());
        }
        if let Some(short) = short_name(&profile.join(".herdr").join("bin").join("herdr.exe")) {
            assert!(refused(&short), "{}", short.display());
        }
        // A path that only looks close is fine.
        let ok = root.join("patched").join("herdr.exe");
        assert_eq!(check_patched_bin(&ok, Some(&live), &vars, &all), Ok(()));
    }

    // Windows paths: the private server and its ConPTY folder are Windows-only.
    #[cfg(windows)]
    #[test]
    fn a_missing_binary_or_conpty_is_refused() {
        let bin = PathBuf::from(r"D:\scratch\patched\herdr.exe");
        let have = |files: &'static [&'static str]| {
            move |p: &Path| files.iter().any(|f| Path::new(f) == p)
        };
        let check = |is_file: &dyn Fn(&Path) -> bool| check_patched_bin(&bin, None, &[], is_file);
        assert!(check(&have(&[])).is_err());
        assert!(check(&have(&[r"D:\scratch\patched\herdr.exe"])).is_err());
        assert!(check(&have(&[
            r"D:\scratch\patched\herdr.exe",
            r"D:\scratch\patched\conpty\conpty.dll",
            r"D:\scratch\patched\conpty\x64\OpenConsole.exe",
        ]))
        .is_err());
        assert_eq!(
            check(&have(&[
                r"D:\scratch\patched\herdr.exe",
                r"D:\scratch\patched\conpty\conpty.dll",
                r"D:\scratch\patched\conpty\x64\OpenConsole.exe",
                r"D:\scratch\patched\conpty\arm64\OpenConsole.exe",
                r"D:\scratch\patched\conpty\herdr-conpty.json",
            ])),
            Ok(())
        );
    }

    #[test]
    fn pane_diff_flags_missing_and_changed_and_counts_new() {
        let before = vec![pane("1", r"D:\repos\proj"), pane("2", r"D:\repos\proj")];
        assert!(pane_diff(&before, &before).identical());
        let mut moved = pane("2", r"D:\repos\proj");
        moved.terminal_id = "t-other".into();
        let after = vec![moved, pane("3", r"D:\repos\other-proj")];
        let d = pane_diff(&before, &after);
        assert_eq!(d.missing, vec!["1"]);
        assert_eq!(d.changed, vec!["2"]);
        assert_eq!(d.new, vec!["3"]);
        assert!(!d.untouched());
        // Someone else's new pane alone is not a touch.
        let d = pane_diff(
            &before,
            &[before[0].clone(), before[1].clone(), pane("4", "D:\\x")],
        );
        assert!(d.untouched() && !d.identical());
    }

    #[test]
    fn ledger_open_is_created_minus_closed_for_one_run() {
        let created = |run: &str, id: &str| LedgerEntry::Created {
            run: run.into(),
            n: 1,
            cwd: r"C:\x".into(),
            workspace_id: format!("w{id}"),
            pane_id: id.into(),
            terminal_id: format!("t{id}"),
        };
        let closed = |run: &str, id: &str| LedgerEntry::Closed {
            run: run.into(),
            pane_id: id.into(),
            cwd: r"C:\x".into(),
        };
        let entries = vec![
            created("1-7", "a"),
            created("1-7", "b"),
            created("1-8", "c"),
            closed("1-7", "a"),
        ];
        assert_eq!(ledger_open(&entries, "1-7"), vec!["b"]);
        assert_eq!(ledger_open(&entries, "1-8"), vec!["c"]);
        assert!(ledger_open(&entries, "1-9").is_empty());
    }
}
