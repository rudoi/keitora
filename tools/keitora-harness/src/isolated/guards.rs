//! The guards an isolated run goes through, and the running server they
//! hand back.

use super::*;

// ---- guards -----------------------------------------------------------------

/// How long each wait in the protocol lasts.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// For the isolated markers to appear after spawn.
    pub marker_wait: Duration,
    /// For the server to exit after the Job is terminated.
    pub exit_wait: Duration,
    /// For the Job's process list to empty.
    pub job_wait: Duration,
    pub poll: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            marker_wait: Duration::from_secs(15),
            exit_wait: Duration::from_secs(5),
            job_wait: Duration::from_secs(5),
            poll: Duration::from_millis(50),
        }
    }
}

/// The paths the guards compare against.
#[derive(Debug, Clone)]
pub struct LivePaths {
    /// `%USERPROFILE%`.
    pub profile: PathBuf,
    /// The Keitora home (`%KEITORA_HOME%` or `%USERPROFILE%\.keitora`).
    pub keitora_home: PathBuf,
    /// The installed herdr, discovered as the live calls discover it.
    pub live_exe: PathBuf,
    /// `<temp>\keitora-perf`.
    pub perf_root: PathBuf,
}

/// Everything an isolated run needs, checked once on construction.
pub struct Guards {
    os: Arc<dyn IsolationOs>,
    live_runner: Arc<dyn Runner>,
    iso_runner: Arc<dyn Runner>,
    target: IsolatedTarget,
    iso_env: HerdrEnv,
    paths: LivePaths,
    live_sockets: SocketPaths,
    iso_sockets: SocketPaths,
    /// Where the isolated server writes its log and session file.
    iso_data_dir: PathBuf,
    server_vars: Vec<(String, OsString)>,
    /// The isolated binary, normalised, for image matches.
    bin_norm: String,
    pub timing: Timing,
}

impl Guards {
    /// Check the configuration. Pure apart from what `os` is never asked
    /// here: refuses
    /// - a binary that is the installed herdr, or under `.herdr`, `.keitora`
    ///   or the Keitora home, or that is neither `herdr.exe` nor the
    ///   `keitora-herdr.exe` fork ([`IsolatedBuild`]);
    /// - a home that is not `<perf root>\<run>` with a distinctive run id
    ///   ([`is_run_id`]), that is or lies under a live home, or that holds one;
    /// - isolated socket paths or pipe names equal to the live ones;
    /// - a server variable that is not server-only.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        os: Arc<dyn IsolationOs>,
        live_runner: Arc<dyn Runner>,
        iso_runner: Arc<dyn Runner>,
        target: IsolatedTarget,
        iso_env: &HerdrEnv,
        paths: LivePaths,
        server_vars: Vec<(String, OsString)>,
    ) -> Result<Self, IsolationError> {
        let bin = target.bin.to_string_lossy().into_owned();
        let home = target.home.to_string_lossy().into_owned();
        let bin_norm = normalize_path(&bin);
        if bin_norm == normalize_path(&paths.live_exe.to_string_lossy()) {
            return Err(IsolationError::Refused(
                "--herdr-bin is the installed herdr".into(),
            ));
        }
        let live_homes = [
            paths.profile.join(".keitora"),
            paths.profile.join(".herdr"),
            paths.keitora_home.clone(),
        ];
        for h in &live_homes {
            let h = h.to_string_lossy();
            if is_under(&bin, &h) {
                return Err(IsolationError::Refused(
                    "--herdr-bin lies under a live home".into(),
                ));
            }
            if is_under(&home, &h) {
                return Err(IsolationError::Refused(
                    "--herdr-home is or lies under a live home".into(),
                ));
            }
            if is_under(&h, &home) {
                return Err(IsolationError::Refused(
                    "--herdr-home holds a live home".into(),
                ));
            }
        }
        let parent = target
            .home
            .parent()
            .map(|p| normalize_path(&p.to_string_lossy()));
        let perf_root = normalize_path(&paths.perf_root.to_string_lossy());
        let run = target.home.file_name().map(|n| n.to_string_lossy());
        if parent.as_deref() != Some(perf_root.as_str()) || run.as_deref().is_none_or(str::is_empty)
        {
            return Err(IsolationError::Refused(format!(
                "--herdr-home must be <temp>\\{PERF_DIR}\\<run>"
            )));
        }
        if run.as_deref().is_none_or(|r| !is_run_id(r)) {
            return Err(IsolationError::Refused(format!(
                "the run id must be {RUN_PREFIX} and at least {RUN_RANDOM_MIN} letters or digits"
            )));
        }
        let build = IsolatedBuild::of(&bin).ok_or_else(|| {
            IsolationError::Refused(format!("--herdr-bin must be {HERDR_IMAGE} or {FORK_IMAGE}"))
        })?;
        if normalize_path(&iso_env.exe.to_string_lossy()) != bin_norm
            || normalize_path(&iso_env.home.to_string_lossy()) != normalize_path(&home)
        {
            return Err(IsolationError::Refused(
                "the isolated env is not built from this target".into(),
            ));
        }
        let live_sockets = SocketPaths::live(&paths.keitora_home);
        let iso_sockets = SocketPaths::isolated(iso_env)?;
        if !is_under(&iso_sockets.api.to_string_lossy(), &home) {
            return Err(IsolationError::Refused(
                "the isolated socket is outside the isolated home".into(),
            ));
        }
        for iso in iso_sockets.pipes() {
            if live_sockets.pipes().iter().any(|l| same_pipe(l, &iso)) {
                return Err(IsolationError::Refused(format!(
                    "isolated pipe {iso} is a live pipe"
                )));
            }
        }
        let iso_data_dir = iso_env
            .set
            .iter()
            .find(|(k, _)| k == "XDG_CONFIG_HOME")
            .map(|(_, v)| PathBuf::from(v).join(build.app_dir()))
            .ok_or_else(|| IsolationError::Refused("isolated env has no XDG_CONFIG_HOME".into()))?;
        if !is_under(&iso_data_dir.to_string_lossy(), &home) {
            return Err(IsolationError::Refused(
                "the isolated config dir is outside the isolated home".into(),
            ));
        }
        check_server_vars(&server_vars)?;
        Ok(Self {
            os,
            live_runner,
            iso_runner,
            target,
            iso_env: iso_env.clone(),
            paths,
            live_sockets,
            iso_sockets,
            iso_data_dir,
            server_vars,
            bin_norm,
            timing: Timing::default(),
        })
    }

    pub fn target(&self) -> &IsolatedTarget {
        &self.target
    }

    pub fn iso_env(&self) -> &HerdrEnv {
        &self.iso_env
    }

    pub fn iso_sockets(&self) -> &SocketPaths {
        &self.iso_sockets
    }

    /// The isolated server's own config dir, where it writes its log and
    /// session file: `XDG_CONFIG_HOME` joined with the build's name.
    pub fn iso_data_dir(&self) -> &Path {
        &self.iso_data_dir
    }

    /// Record the live server: both markers (plain reads, the same PID), that
    /// PID alive with a `herdr.exe` image and its start time, and a running
    /// status from the installed binary whose socket is the live one.
    pub fn capture_live(&self) -> Result<LiveIdentity, IsolationError> {
        let read = |p: &Path| {
            self.os
                .read_file(p)
                .map_err(|e| IsolationError::Live(format!("marker {}: {e}", p.display())))
                .and_then(|t| parse_marker(&t).map_err(|e| IsolationError::Live(e.to_string())))
        };
        let api = read(&self.live_sockets.api)?;
        let client = read(&self.live_sockets.client)?;
        if api.pid != client.pid {
            return Err(IsolationError::Live(format!(
                "markers disagree: {} vs {}",
                api.pid, client.pid
            )));
        }
        let facts = self
            .os
            .process(api.pid)
            .ok_or_else(|| IsolationError::Live(format!("pid {} cannot be opened", api.pid)))?;
        if !facts.alive {
            return Err(IsolationError::Live(format!("pid {} has exited", api.pid)));
        }
        if !is_herdr_image(&facts.image) {
            return Err(IsolationError::Live(format!(
                "pid {} is not {HERDR_IMAGE}",
                api.pid
            )));
        }
        let status = HerdrClient::new(self.live_runner.clone(), OwnedPanes::new())
            .server_up()
            .map_err(|e| IsolationError::Live(e.to_string()))?;
        let socket = status.socket.as_deref().map(normalize_path);
        if socket != Some(normalize_path(&self.live_sockets.api.to_string_lossy())) {
            return Err(IsolationError::Live(
                "the live status reports another socket".into(),
            ));
        }
        Ok(LiveIdentity {
            api,
            client,
            pid: api.pid,
            image: facts.image,
            start_time: facts.start_time,
            version: status.version,
        })
    }

    /// The live herdr config dir: `<keitora home>\herdr\config\herdr`.
    pub fn live_config_dir(&self) -> PathBuf {
        self.live_sockets
            .api
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    }

    /// The isolated run's id: the home's last component.
    pub fn run_id(&self) -> String {
        self.target
            .home
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The live state an isolated run must leave alone, read-only: both live
    /// markers' contents, the live `config.toml`'s hash, and names and
    /// modified times under `%USERPROFILE%\.herdr\packages`.
    pub fn shared_state(&self) -> Result<SharedState, IsolationError> {
        let read_opt = |p: &Path| match self.os.read_file(p) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(IsolationError::Snapshot(format!("{}: {e}", p.display()))),
        };
        let config = read_opt(&self.live_config_dir().join("config.toml"))?;
        let packages = take_snapshot(
            self.os.as_ref(),
            &[(
                ".herdr\\packages".to_string(),
                self.paths.profile.join(".herdr").join("packages"),
            )],
            SNAPSHOT_MAX_DEPTH,
            SNAPSHOT_MAX_ENTRIES,
        )?;
        Ok(SharedState {
            api_marker: read_opt(&self.live_sockets.api)?,
            client_marker: read_opt(&self.live_sockets.client)?,
            config_hash: config.map(|c| fnv1a64(c.as_bytes())),
            packages,
        })
    }

    /// The isolated server's evidence ([`isolated_evidence`]): the markers in
    /// the socket dir, the log in its own config dir.
    pub fn evidence(&self) -> Result<Vec<String>, IsolationError> {
        let socket_dir = self
            .iso_sockets
            .api
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let list = |dir: &Path, what: &str| {
            self.os
                .list_dir(dir)
                .map_err(|e| IsolationError::Evidence(format!("isolated {what}: {e}")))
        };
        let sockets = list(&socket_dir, "socket dir")?;
        let same = normalize_path(&socket_dir.to_string_lossy())
            == normalize_path(&self.iso_data_dir.to_string_lossy());
        let data = if same {
            sockets.clone()
        } else {
            list(&self.iso_data_dir, "config dir")?
        };
        isolated_evidence(&sockets, &data, &self.iso_sockets)
    }

    /// [`live_leaks`] for this run; any leak is an error. Returns how many
    /// were found (so always 0 on success, but measured).
    pub fn check_leaks(&self, iso_marker: Option<Marker>) -> Result<usize, IsolationError> {
        let leaks = live_leaks(
            self.os.as_ref(),
            &self.live_config_dir(),
            &self.run_id(),
            iso_marker,
        )?;
        if leaks.is_empty() {
            Ok(0)
        } else {
            Err(IsolationError::Leak(leaks))
        }
    }

    fn config_path(&self) -> Result<PathBuf, IsolationError> {
        self.iso_env
            .set
            .iter()
            .find(|(k, _)| k == "HERDR_CONFIG_PATH")
            .map(|(_, v)| PathBuf::from(v))
            .ok_or_else(|| IsolationError::Refused("isolated env has no HERDR_CONFIG_PATH".into()))
    }

    /// Lay out a fresh home: it must be missing or empty; then `config\herdr`,
    /// `state` and the `config.toml` with update checks off.
    pub fn prepare_home(&self) -> Result<(), IsolationError> {
        let home = &self.target.home;
        match self.os.dir_state(home) {
            Ok(DirState::Missing | DirState::Empty) => {}
            Ok(DirState::NonEmpty) => {
                return Err(IsolationError::Home(
                    "not empty; use a fresh run dir".into(),
                ))
            }
            Err(e) => return Err(IsolationError::Home(e.to_string())),
        }
        let config = self.config_path()?;
        let home_s = home.to_string_lossy();
        if !is_under(&config.to_string_lossy(), &home_s) {
            return Err(IsolationError::Refused(
                "the isolated config is outside the isolated home".into(),
            ));
        }
        let state = self.iso_env.state_dir();
        for dir in [config.parent().unwrap_or(home), state.as_path()] {
            self.os
                .create_dir_all(dir)
                .map_err(|e| IsolationError::Home(e.to_string()))?;
        }
        self.os
            .write_file(&config, ISOLATED_CONFIG)
            .map_err(|e| IsolationError::Home(e.to_string()))
    }

    /// Before start: both isolated pipes absent (probed, never opened), their
    /// names unlike the live ones, the live image not the isolated binary,
    /// nothing already running the isolated binary, and no isolated server
    /// reporting in.
    pub fn pre_checks(&self, live: &LiveIdentity) -> Result<(), IsolationError> {
        if normalize_path(&live.image) == self.bin_norm {
            return Err(IsolationError::Refused(
                "--herdr-bin is the live server's image".into(),
            ));
        }
        for name in self.iso_sockets.pipes() {
            if self
                .live_sockets
                .pipes()
                .iter()
                .any(|l| same_pipe(l, &name))
            {
                return Err(IsolationError::Refused(format!("{name} is a live pipe")));
            }
            let probe = self.os.pipe_probe(&name);
            if probe != PipeProbe::Absent {
                return Err(IsolationError::Pipe { name, probe });
            }
        }
        let running = self.os.processes(&self.bin_norm).image_pids;
        if !running.is_empty() {
            return Err(IsolationError::AlreadyRunning(format!(
                "{running:?} already run the isolated binary"
            )));
        }
        let status = status_via(self.iso_runner.as_ref())?;
        self.check_iso_socket(&status)?;
        if status.running {
            return Err(IsolationError::AlreadyRunning(
                "the isolated status reports a server".into(),
            ));
        }
        Ok(())
    }

    fn check_iso_socket(&self, status: &StatusFacts) -> Result<(), IsolationError> {
        let want = normalize_path(&self.iso_sockets.api.to_string_lossy());
        match status.socket.as_deref().map(normalize_path) {
            Some(s) if s == want => Ok(()),
            _ => Err(IsolationError::Verify(
                "the isolated status reports another socket".into(),
            )),
        }
    }

    /// The whole start: record the live server and the shared state, prepare
    /// the home, run the pre-checks, spawn `herdr server` in its own Job, and
    /// verify. A failure after spawn tears the server down before returning
    /// [`IsolationError::Aborted`].
    pub fn start(self: Arc<Self>) -> Result<IsolatedServer, IsolationError> {
        let live = self.capture_live()?;
        let shared = self.shared_state()?;
        self.check_leaks(None)?;
        self.prepare_home()?;
        self.pre_checks(&live)?;
        // Recorded right before spawn (the pre-checks refused any): teardown
        // never kills one of these.
        let pre_existing = self.os.processes(&self.bin_norm).image_pids;
        if !pre_existing.is_empty() {
            return Err(IsolationError::AlreadyRunning(format!(
                "{pre_existing:?} already run the isolated binary"
            )));
        }
        let cmd = server_command(&self.iso_env, &self.server_vars)?;
        let process = self.os.spawn_in_job(cmd, &self.target.home)?;
        let pid = process.pid();
        let child_start = self.os.process(pid).map(|f| f.start_time);
        let mut server = IsolatedServer {
            guards: self,
            process: Arc::new(Mutex::new(process)),
            live,
            shared,
            pid,
            child_start,
            pre_existing,
            start_report: None,
            done: false,
        };
        match server.verify_start() {
            Ok(report) => {
                server.start_report = Some(report);
                Ok(server)
            }
            Err(cause) => {
                let teardown = match server.teardown() {
                    Ok(_) => Vec::new(),
                    Err(IsolationError::Teardown(issues)) => issues,
                    Err(e) => vec![e.to_string()],
                };
                Err(IsolationError::Aborted {
                    cause: Box::new(cause),
                    teardown,
                })
            }
        }
    }
}

// ---- the running server -----------------------------------------------------

type SharedProcess = Arc<Mutex<Box<dyn ServerProcess>>>;

fn check_alive(process: &SharedProcess) -> Result<(), IsolationError> {
    let mut p = process
        .lock()
        .map_err(|_| IsolationError::Spawn("process lock poisoned".into()))?;
    match p.try_wait() {
        Ok(None) => Ok(()),
        Ok(Some(code)) => Err(IsolationError::ChildExited(Some(code))),
        Err(e) => Err(IsolationError::Spawn(e.to_string())),
    }
}

/// What a clean teardown did. The counts are what the checks measured (a
/// clean teardown has them all at 0).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeardownReport {
    /// Stragglers of this run (in the Job, or descended from the child)
    /// still running the isolated binary, killed by PID.
    pub killed: Vec<u32>,
    /// The isolated config dir's evidence, just before the Job was ended.
    pub evidence: Vec<String>,
    /// PIDs still in the Job after the wait.
    pub job_left: usize,
    /// PIDs still running the isolated binary after the kills.
    pub left_running: usize,
    /// Differences in the live identity.
    pub live_changes: usize,
    /// Differences in the shared state.
    pub shared_state_changes: usize,
    /// Traces of the run in the live config dir.
    pub live_leaks: usize,
}

/// What a verified start found. The counts are what the checks measured (a
/// verified start has them all at 0).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartReport {
    /// The isolated API marker (its PID is the child's).
    pub marker: Marker,
    /// The isolated config dir's evidence.
    pub evidence: Vec<String>,
    /// Traces of the run in the live config dir.
    pub live_leaks: usize,
    /// Differences in the shared state since before the start.
    pub shared_state_changes: usize,
}

/// A started, verified isolated server. Dropping it without a teardown still
/// terminates its Job.
pub struct IsolatedServer {
    guards: Arc<Guards>,
    process: SharedProcess,
    /// The live server as recorded before start.
    pub live: LiveIdentity,
    /// The shared state as recorded before start.
    pub shared: SharedState,
    pub pid: u32,
    /// The child's creation time, when it could be read: a descendant is
    /// never older.
    child_start: Option<u64>,
    /// PIDs running the isolated binary before the spawn (always empty after
    /// the pre-checks); never killed.
    pre_existing: Vec<u32>,
    /// What the verified start found; `None` until then.
    pub start_report: Option<StartReport>,
    done: bool,
}

impl IsolatedServer {
    /// The child is still running.
    pub fn check_alive(&self) -> Result<(), IsolationError> {
        check_alive(&self.process)
    }

    /// The server's exit as one message: a thread blocks on the process (no
    /// polling) and sends its exit code once it has exited. Every isolated
    /// call still checks the child first ([`IsolatedRunner`]).
    pub fn exit_signal(&self) -> Result<async_channel::Receiver<Option<i32>>, IsolationError> {
        let wait = self
            .process
            .lock()
            .map_err(|_| IsolationError::Spawn("process lock poisoned".into()))?
            .exit_waiter()
            .map_err(|e| IsolationError::Spawn(format!("exit waiter: {e}")))?;
        let (tx, rx) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("isolated-exit-watch".into())
            .spawn(move || {
                let _ = tx.send_blocking(wait());
            })
            .map_err(|e| IsolationError::Spawn(format!("exit watch: {e}")))?;
        Ok(rx)
    }

    /// A runner for isolated CLI calls that checks the child before each one.
    pub fn runner(&self) -> IsolatedRunner {
        IsolatedRunner {
            process: self.process.clone(),
            inner: self.guards.iso_runner.clone(),
        }
    }

    pub fn guards(&self) -> &Guards {
        &self.guards
    }

    /// The isolated API marker, once the start is verified.
    pub fn marker(&self) -> Option<Marker> {
        self.start_report.as_ref().map(|r| r.marker)
    }

    /// CPU used so far by the server and its Job.
    pub fn cpu(&self) -> Result<CpuSample, IsolationError> {
        let p = self
            .process
            .lock()
            .map_err(|_| IsolationError::Spawn("process lock poisoned".into()))?;
        p.cpu()
            .map_err(|e| IsolationError::Spawn(format!("cpu times: {e}")))
    }

    /// After start: both isolated markers name the child's PID, the isolated
    /// status runs on the isolated socket with `detached_server_daemon` false,
    /// the live server is the one recorded before start, the isolated config
    /// dir holds the server's own files, nothing of the run shows in the live
    /// config dir, and the shared state is unchanged.
    pub fn verify_start(&self) -> Result<StartReport, IsolationError> {
        let g = &self.guards;
        let deadline = Instant::now() + g.timing.marker_wait;
        let markers = loop {
            self.check_alive()?;
            let read = |p: &Path| g.os.read_file(p).ok().and_then(|t| parse_marker(&t).ok());
            if let (Some(a), Some(c)) = (read(&g.iso_sockets.api), read(&g.iso_sockets.client)) {
                break (a, c);
            }
            if Instant::now() >= deadline {
                return Err(IsolationError::Marker("not written in time".into()));
            }
            std::thread::sleep(g.timing.poll);
        };
        for (name, m) in [("api", markers.0), ("client", markers.1)] {
            if m.pid != self.pid {
                return Err(IsolationError::Marker(format!(
                    "{name} marker pid {} is not the child {}",
                    m.pid, self.pid
                )));
            }
        }
        self.check_alive()?;
        let status = status_via(g.iso_runner.as_ref())?;
        g.check_iso_socket(&status)?;
        if !status.running {
            return Err(IsolationError::Verify(
                "isolated status: not running".into(),
            ));
        }
        if status.detached_daemon != Some(false) {
            return Err(IsolationError::Verify(format!(
                "detached_server_daemon is {:?}",
                status.detached_daemon
            )));
        }
        let now = g.capture_live()?;
        let changes = identity_changes(&self.live, &now);
        if !changes.is_empty() {
            return Err(IsolationError::LiveChanged(changes));
        }
        // The server's log may be created a little after its markers.
        let evidence = loop {
            self.check_alive()?;
            match g.evidence() {
                Ok(found) => break found,
                Err(e) if Instant::now() >= deadline => return Err(e),
                Err(_) => std::thread::sleep(g.timing.poll),
            }
        };
        let live_leaks = g.check_leaks(Some(markers.0))?;
        let changes = shared_state_changes(&self.shared, &g.shared_state()?);
        if !changes.is_empty() {
            return Err(IsolationError::SharedStateChanged(changes));
        }
        Ok(StartReport {
            marker: markers.0,
            evidence,
            live_leaks,
            shared_state_changes: changes.len(),
        })
    }

    /// Terminate the Job (never `herdr server stop`), confirm it is empty,
    /// kill by PID what still runs the isolated binary and is this run's (see
    /// [`IsolatedServer::is_ours`]), and re-check the live identity and the
    /// shared-state snapshot. Every step runs; any problem makes it
    /// [`IsolationError::Teardown`].
    pub fn teardown(mut self) -> Result<TeardownReport, IsolationError> {
        self.done = true;
        let g = self.guards.clone();
        let mut issues = Vec::new();
        let mut report = TeardownReport::default();
        // Evidence first, while the server still runs (only after a verified
        // start: an aborted start may have nothing to show).
        if self.start_report.is_some() {
            match g.evidence() {
                Ok(found) => report.evidence = found,
                Err(e) => issues.push(e.to_string()),
            }
        }
        // Who belongs to the run, read before the Job ends (a straggler's
        // parent may die with it).
        let mut job_members: Vec<u32> = Vec::new();
        let mut parents: BTreeMap<u32, u32> =
            g.os.processes(&g.bin_norm).parents.into_iter().collect();
        match self.process.lock() {
            Ok(mut p) => {
                match p.job_pids() {
                    Ok(pids) => job_members.extend(pids),
                    Err(e) => issues.push(format!("job process list: {e}")),
                }
                if let Err(e) = p.terminate_job() {
                    issues.push(format!("TerminateJobObject: {e}"));
                }
                match p.wait_exit(g.timing.exit_wait) {
                    Ok(Some(_)) => {}
                    Ok(None) => issues.push("the server did not exit".into()),
                    Err(e) => issues.push(format!("wait: {e}")),
                }
                // The Job's emptiness is polled: a completion port would tell
                // us without polling, but it is not worth the plumbing for a
                // list that is normally empty on the first look.
                let deadline = Instant::now() + g.timing.job_wait;
                loop {
                    match p.job_pids() {
                        Ok(pids) if pids.is_empty() => break,
                        Ok(_) if Instant::now() < deadline => std::thread::sleep(g.timing.poll),
                        Ok(pids) => {
                            issues.push(format!("job still holds {pids:?}"));
                            report.job_left = pids.len();
                            job_members.extend(pids);
                            break;
                        }
                        Err(e) => {
                            issues.push(format!("job process list: {e}"));
                            break;
                        }
                    }
                }
            }
            Err(_) => issues.push("process lock poisoned".into()),
        }
        // One snapshot for the parents and the stragglers alike.
        let after = g.os.processes(&g.bin_norm);
        for (pid, parent) in after.parents {
            parents.entry(pid).or_insert(parent);
        }
        for pid in after.image_pids {
            if pid == self.live.pid {
                issues.push(format!(
                    "live pid {pid} runs the isolated binary; not killed"
                ));
                continue;
            }
            if self.pre_existing.contains(&pid) {
                issues.push(format!(
                    "pid {pid} ran the isolated binary before the start; not killed"
                ));
                continue;
            }
            if !self.is_ours(pid, &job_members, &parents) {
                issues.push(format!(
                    "pid {pid} runs the isolated binary but is not this run's; not killed"
                ));
                continue;
            }
            match g.os.kill_pid(pid, &g.bin_norm) {
                Ok(()) => report.killed.push(pid),
                Err(e) => issues.push(format!("kill {pid}: {e}")),
            }
        }
        let left = g.os.processes(&g.bin_norm).image_pids;
        report.left_running = left.len();
        if !left.is_empty() {
            issues.push(format!("still running the isolated binary: {left:?}"));
        }
        match g.capture_live() {
            Ok(now) => {
                let changes = identity_changes(&self.live, &now);
                report.live_changes = changes.len();
                if !changes.is_empty() {
                    issues.push(IsolationError::LiveChanged(changes).to_string());
                }
            }
            Err(e) => issues.push(e.to_string()),
        }
        match g.shared_state() {
            Ok(after) => {
                let changes = shared_state_changes(&self.shared, &after);
                report.shared_state_changes = changes.len();
                if !changes.is_empty() {
                    issues.push(IsolationError::SharedStateChanged(changes).to_string());
                }
            }
            Err(e) => issues.push(e.to_string()),
        }
        match g.check_leaks(self.marker()) {
            Ok(n) => report.live_leaks = n,
            Err(e) => {
                if let IsolationError::Leak(leaks) = &e {
                    report.live_leaks = leaks.len();
                }
                issues.push(e.to_string());
            }
        }
        if issues.is_empty() {
            Ok(report)
        } else {
            Err(IsolationError::Teardown(issues))
        }
    }
}

impl IsolatedServer {
    /// Whether `pid` is this run's: the child itself, a member of its Job, or
    /// a descendant of the child no older than it (a reused parent PID cannot
    /// make an older process look like one).
    fn is_ours(&self, pid: u32, job_members: &[u32], parents: &BTreeMap<u32, u32>) -> bool {
        if pid == self.pid || job_members.contains(&pid) {
            return true;
        }
        let Some(child_start) = self.child_start else {
            return false;
        };
        descends_from(pid, self.pid, parents)
            && self
                .guards
                .os
                .process(pid)
                .is_some_and(|f| f.start_time >= child_start)
    }
}

impl Drop for IsolatedServer {
    fn drop(&mut self) {
        if !self.done {
            if let Ok(mut p) = self.process.lock() {
                let _ = p.terminate_job();
            }
        }
    }
}

/// Isolated CLI calls, each preceded by a liveness check of the child.
pub struct IsolatedRunner {
    process: SharedProcess,
    inner: Arc<dyn Runner>,
}

impl Runner for IsolatedRunner {
    fn run(&self, args: &[String], deadline: Duration) -> Result<RawOutput, HerdrError> {
        check_alive(&self.process).map_err(|e| HerdrError::Down(e.to_string()))?;
        self.inner.run(args, deadline)
    }
}

// ---- the real thing ---------------------------------------------------------

#[cfg(windows)]
impl Guards {
    /// Guards over the real OS for `bin` and `home`. The binary is resolved
    /// to its canonical path, the perf root is created under `%TEMP%` and the
    /// home's parent canonicalised, so the comparisons see real paths. The
    /// live calls use the installed herdr, discovered as the live source does.
    #[allow(clippy::disallowed_methods)] // removed when the isolated launcher is deleted
    pub fn for_process(
        bin: PathBuf,
        home: PathBuf,
        server_vars: Vec<(String, OsString)>,
    ) -> Result<Self, IsolationError> {
        use keitora_live::server::herdr::RealRunner;
        use keitora_terminal::text::strip_verbatim;
        let canon = |p: &Path| {
            std::fs::canonicalize(p)
                .map(|c| PathBuf::from(strip_verbatim(&c.to_string_lossy())))
                .map_err(|e| IsolationError::Refused(format!("{}: {e}", p.display())))
        };
        let vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        let live_env =
            super::live_herdr_env(&vars).map_err(|e| IsolationError::Live(e.to_string()))?;
        let profile = keitora_live::server::herdr::lookup(&vars, "USERPROFILE")
            .map(PathBuf::from)
            .ok_or_else(|| IsolationError::Refused("no USERPROFILE".into()))?;
        let keitora_home = keitora_live::server::herdr::keitora_home(&vars)
            .ok_or_else(|| IsolationError::Refused("no Keitora home".into()))?;
        let perf_root = std::env::temp_dir().join(PERF_DIR);
        std::fs::create_dir_all(&perf_root).map_err(|e| IsolationError::Home(e.to_string()))?;
        let perf_root = canon(&perf_root)?;
        let bin = canon(&bin)?;
        if !bin.is_file() {
            return Err(IsolationError::Refused("--herdr-bin is not a file".into()));
        }
        let run = home
            .file_name()
            .ok_or_else(|| IsolationError::Refused("--herdr-home has no run name".into()))?
            .to_os_string();
        let parent = home
            .parent()
            .ok_or_else(|| IsolationError::Refused("--herdr-home has no parent".into()))?;
        let home = canon(parent)?.join(run);
        let target = IsolatedTarget::new(bin, home, &vars)
            .map_err(|e| IsolationError::Refused(e.to_string()))?;
        let iso_env = isolated_env(&target, &vars);
        let live_exe = canon(&live_env.exe).unwrap_or_else(|_| live_env.exe.clone());
        Self::new(
            Arc::new(RealOs),
            Arc::new(keitora_live::server::herdr::LiveReadOnly::over(live_env)),
            Arc::new(RealRunner {
                env: iso_env.clone(),
            }),
            target,
            &iso_env,
            LivePaths {
                profile,
                keitora_home,
                live_exe,
                perf_root,
            },
            server_vars,
        )
    }
}
