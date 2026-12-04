//! Reaching Keitora's herdr server: binary discovery, the environment every
//! call runs with, a [`Runner`] seam for spawning `herdr <args>`, and a typed
//! [`HerdrClient`] over the handful of calls this crate is allowed to make.
//!
//! There is deliberately no call that starts, stops or restarts a server, and the
//! environment is built from variables alone: herdr's `config.toml` is never
//! written.

use std::ffi::{OsStr, OsString};

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::server::owned::{HerdrCall, OwnedPanes, ReadFormat, ReadSource};

/// `CREATE_NO_WINDOW`: no console flashes up for a herdr CLI call. CLI calls never use
/// `DETACHED_PROCESS`, which would give them no console at all; only the home's server is
/// started detached ([`crate::server::lifecycle`]), the way herdr starts its own daemon.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Deadline for `status server --json`.
pub const STATUS_DEADLINE: Duration = Duration::from_secs(3);
/// Deadline for quick calls: `pane close`, `pane list`, `--help`.
pub const QUICK_DEADLINE: Duration = Duration::from_secs(5);
/// Deadline for `workspace create`.
pub const CREATE_DEADLINE: Duration = Duration::from_secs(10);

/// Env var naming the herdr binary outright.
pub const HERDR_BIN_ENV: &str = "KEITORA_HERDR_BIN";

#[cfg(windows)]
const HERDR_EXE_NAME: &str = "herdr.exe";
#[cfg(not(windows))]
const HERDR_EXE_NAME: &str = "herdr";

/// Apply the spawn flags every herdr child gets.
pub fn configure_command(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

// ---- errors -----------------------------------------------------------------

pub use keitora_terminal::herdr::HerdrError;

// ---- environment ------------------------------------------------------------

/// Case-insensitive lookup over a captured environment, as Windows env names are: `name`'s
/// value when it is set and not empty.
pub fn lookup<'a, K: AsRef<OsStr>>(vars: &'a [(K, OsString)], name: &str) -> Option<&'a OsStr> {
    vars.iter()
        .find(|(k, v)| {
            k.as_ref()
                .to_str()
                .is_some_and(|k| k.eq_ignore_ascii_case(name))
                && !v.is_empty()
        })
        .map(|(_, v)| v.as_os_str())
}

/// A path folded for comparison: no `\\?\` prefix, `\` separators, no trailing
/// separator, lowercase (Windows paths are case-insensitive).
pub fn normalize_path(path: &str) -> String {
    let mut out = keitora_terminal::text::strip_verbatim(path)
        .replace('/', r"\")
        .to_lowercase();
    while out.len() > 1 && out.ends_with('\\') && !out.ends_with(r":\") {
        out.pop();
    }
    out
}

/// Whether `path` is `root` or lies under it (normalised, component-aligned).
pub fn is_under(path: &str, root: &str) -> bool {
    let path = normalize_path(path);
    let root = normalize_path(root);
    path == root
        || path
            .strip_prefix(&root)
            .is_some_and(|rest| rest.starts_with('\\') || root.ends_with('\\'))
}

/// Whether a path is absolute in the Windows sense (`X:\…`, a UNC `\\…` path, or any
/// `\\?\` extended-length path), judged on its text so the check is the same on every
/// host; on Unix an absolute Unix path is too. A root-relative `\foo` or drive-relative
/// `C:foo` is not.
pub(crate) fn is_absolute_home(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('/', r"\");
    let p = normalize_path(&text);
    let b = p.as_bytes();
    let windows = text.starts_with(r"\\")
        || (b.len() >= 3 && b[0].is_ascii_alphabetic() && &b[1..3] == br":\");
    windows || cfg!(unix) && path.is_absolute()
}

/// `%KEITORA_HOME%` when it is a usable override, else `None`: a blank value (empty or
/// only whitespace) or a relative one (an unexpanded `~/…`, a bare folder name) counts as
/// unset, as `keitora_tasks::keitora_home` reads it on Windows. (On Unix this also takes
/// a Windows-shaped `D:\kh`, which keitora-tasks does not; this resolver is used only for
/// Windows-shaped environments.) A usable value is kept verbatim.
pub(crate) fn keitora_home_var(vars: &[(OsString, OsString)]) -> Option<&OsStr> {
    // A blank value is never absolute.
    lookup(vars, "KEITORA_HOME").filter(|v| is_absolute_home(Path::new(v)))
}

/// The Keitora home: `%KEITORA_HOME%` when usable, else `%USERPROFILE%\.keitora` (on Unix
/// also `$HOME/.keitora`).
pub fn keitora_home(vars: &[(OsString, OsString)]) -> Option<PathBuf> {
    if let Some(home) = keitora_home_var(vars) {
        return Some(PathBuf::from(home));
    }
    lookup_profile(vars).map(|p| PathBuf::from(p).join(".keitora"))
}

/// The user's home folder: `%USERPROFILE%`, then on Unix `$HOME`.
fn lookup_profile(vars: &[(OsString, OsString)]) -> Option<&OsStr> {
    lookup(vars, "USERPROFILE").or_else(|| lookup(vars, "HOME").filter(|_| cfg!(unix)))
}

/// The prefix of the private server's perf switches (`KEITORA_PERF_*`).
/// They are server-only: every herdr call strips any inherited one.
pub const PERF_VAR_PREFIX: &str = "KEITORA_PERF_";

/// Whether an inherited variable is stripped from every herdr call: any
/// `HERDR_*` or `KEITORA_PERF_*` (case-insensitive prefixes, as Windows names
/// are).
pub fn is_stripped_var(name: &str) -> bool {
    ["HERDR_", PERF_VAR_PREFIX].iter().any(|prefix| {
        name.get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
    })
}

/// The environment and binary every herdr call runs with, matching how Keitora
/// reaches its own server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HerdrEnv {
    /// The herdr binary.
    pub exe: PathBuf,
    /// herdr's home, `<keitora home>\herdr`.
    pub home: PathBuf,
    /// Variables set on every call.
    pub set: Vec<(String, OsString)>,
    /// Inherited variables removed from every call.
    pub remove: Vec<String>,
}

impl HerdrEnv {
    /// Build from a captured environment. Pure: reads nothing but `vars`.
    ///
    /// Sets `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `HERDR_CONFIG_PATH` under the
    /// herdr home; removes every inherited `HERDR_*` and `KEITORA_PERF_*`
    /// ([`is_stripped_var`]), and `XDG_DATA_HOME`, `XDG_CACHE_HOME` and
    /// `XDG_RUNTIME_DIR` when they point under the Keitora home.
    pub fn from_vars(vars: &[(OsString, OsString)], exe: PathBuf) -> Result<Self, HerdrError> {
        #[allow(clippy::disallowed_methods)]
        // the live Keitora home this server must stay clear of, from its spawn env
        let kh = keitora_home(vars)
            .ok_or_else(|| HerdrError::Setup("neither KEITORA_HOME nor USERPROFILE".into()))?;
        Ok(Self::live_in(&kh, vars, exe))
    }

    /// [`HerdrEnv::from_vars`] over the Keitora home `kh` given, not read from `vars`.
    pub fn live_in(kh: &Path, vars: &[(OsString, OsString)], exe: PathBuf) -> Self {
        let kh_str = kh.to_string_lossy().into_owned();
        Self::base(exe, kh.join("herdr"), vars, |v| {
            is_under(&v.to_string_lossy(), &kh_str)
        })
    }

    /// The env every herdr call starts from, live or isolated, for a herdr
    /// `home`: `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `HERDR_CONFIG_PATH`
    /// under it; every inherited `HERDR_*` and `KEITORA_PERF_*`
    /// ([`is_stripped_var`]) removed, and `XDG_DATA_HOME`, `XDG_CACHE_HOME` and
    /// `XDG_RUNTIME_DIR` removed where `drop_xdg` says so of their value.
    pub(crate) fn base(
        exe: PathBuf,
        home: PathBuf,
        vars: &[(OsString, OsString)],
        drop_xdg: impl Fn(&OsStr) -> bool,
    ) -> Self {
        let config = home.join("config");
        let set = vec![
            (
                "XDG_CONFIG_HOME".to_string(),
                config.clone().into_os_string(),
            ),
            (
                "XDG_STATE_HOME".to_string(),
                home.join("state").into_os_string(),
            ),
            (
                "HERDR_CONFIG_PATH".to_string(),
                config.join("herdr").join("config.toml").into_os_string(),
            ),
        ];
        let other_xdg = ["XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"];
        let mut remove: Vec<String> = vars
            .iter()
            .filter_map(|(k, v)| Some((k.to_str()?, v)))
            .filter(|(k, v)| {
                is_stripped_var(k)
                    || (other_xdg.iter().any(|n| k.eq_ignore_ascii_case(n)) && drop_xdg(v))
            })
            .map(|(k, _)| k.to_string())
            .collect();
        remove.sort();
        remove.dedup();
        Self {
            exe,
            home,
            set,
            remove,
        }
    }

    /// Set `name` on every call, replacing any earlier value.
    pub(crate) fn set_var(&mut self, name: &str, value: OsString) {
        self.set.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
        self.set.push((name.to_string(), value));
    }

    /// herdr's state directory, `<herdr home>\state`.
    pub fn state_dir(&self) -> PathBuf {
        self.home.join("state")
    }

    /// Apply the removals, then the settings, to `cmd`.
    pub fn apply(&self, cmd: &mut Command) {
        for name in &self.remove {
            cmd.env_remove(name);
        }
        for (k, v) in &self.set {
            cmd.env(k, v);
        }
    }

    /// A `herdr <args>` command with this env and the spawn flags: the one
    /// choke point every herdr call goes through. The argv must pass
    /// [`check_argv`], so nothing that can start, stop, update or attach to a
    /// server is ever built here.
    pub fn command<S: AsRef<OsStr>>(&self, args: &[S]) -> Result<Command, HerdrError> {
        check_argv(args)?;
        Ok(self.build(args, None))
    }

    /// The move's call to the old app's server ([`crate::migrate::client`]), the only one
    /// that may stop it: its environment only `vars` (none of this process's own) with this
    /// env's changes.
    pub(crate) fn migration_command(
        &self,
        call: &crate::migrate::client::MigrationCall,
        vars: &[(OsString, OsString)],
    ) -> Command {
        self.build(call.argv(), Some(vars))
    }

    /// The one place a herdr command is built: `exe` with `args`, the inherited
    /// environment (or with `from`, only those variables) with this env's changes.
    fn build<S: AsRef<OsStr>>(&self, args: &[S], from: Option<&[(OsString, OsString)]>) -> Command {
        let mut cmd = Command::new(&self.exe);
        cmd.args(args);
        if let Some(vars) = from {
            cmd.env_clear();
            for (k, v) in vars {
                if k.to_str().is_some_and(|k| !is_stripped_var(k)) {
                    cmd.env(k, v);
                }
            }
        }
        self.apply(&mut cmd);
        configure_command(&mut cmd);
        cmd
    }
}

/// The shape check every argv passes before a process is built: it must be one
/// of the exact shapes in [`crate::server::owned`]. Ownership of the pane or terminal id
/// in it is checked earlier, by [`crate::server::owned::OwnedPanes::check`]; this is the
/// last line, where no ownership set is at hand.
pub fn check_argv<S: AsRef<OsStr>>(args: &[S]) -> Result<(), HerdrError> {
    crate::server::owned::classify_os(args).map(|_| ())
}

// ---- target -----------------------------------------------------------------

/// Keitora's running (live) herdr server, reached the way Keitora reaches it.
/// It is only ever read: its one client ([`HerdrTarget::client`]) runs `status
/// server --json` and `pane list` and refuses everything else. This process's
/// own panes live on a private server ([`crate::server::isolation`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HerdrTarget {
    env: HerdrEnv,
}

impl HerdrTarget {
    /// The live target in the Keitora home `keitora_home`, run as `exe` (the user's
    /// Keitora's own pinned herdr, so its client speaks the live server's protocol), or the
    /// discovered binary without a pin, from the environment `vars` (the Run settings'
    /// child environment), whose inherited herdr variables the client strips.
    pub fn live_with(
        keitora_home: &Path,
        exe: Option<PathBuf>,
        vars: &[(OsString, OsString)],
    ) -> Result<Self, HerdrError> {
        let exe = match exe {
            Some(exe) => exe,
            None => discover_exe(&DiscoveryInputs::from_process(vars))
                .ok_or_else(|| HerdrError::Setup("no herdr binary found".into()))?,
        };
        Ok(Self {
            env: HerdrEnv::live_in(keitora_home, vars, exe),
        })
    }

    /// The live target over an env built elsewhere (tests).
    pub fn from_env(env: HerdrEnv) -> Self {
        Self { env }
    }

    /// The only client of the live server: read-only ([`LiveReadOnly`]).
    pub fn client(&self) -> HerdrClient {
        HerdrClient::new(
            Arc::new(LiveReadOnly::over(self.env.clone())),
            OwnedPanes::new(),
        )
    }
}

// ---- binary discovery -------------------------------------------------------

/// The leading `major.minor.patch` of a release dir name (`v` prefix ignored).
pub fn parse_release_version(name: &str) -> Option<(u64, u64, u64)> {
    let name = name.strip_prefix('v').unwrap_or(name);
    let mut parts = name.split('.');
    let mut next = |last: bool| -> Option<u64> {
        let part = parts.next()?;
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() || (!last && digits.len() != part.len()) {
            return None;
        }
        digits.parse().ok()
    };
    let major = next(false)?;
    let minor = next(false)?;
    let patch = next(true)?;
    Some((major, minor, patch))
}

/// Release dir names, newest first: by numeric version (unparsable last), then
/// by name descending.
pub fn release_order(mut names: Vec<String>) -> Vec<String> {
    names.sort_by(|a, b| {
        parse_release_version(b)
            .cmp(&parse_release_version(a))
            .then_with(|| b.cmp(a))
    });
    names
}

/// What [`discover_exe`] looks at, injectable for tests.
pub struct DiscoveryInputs<'a> {
    /// `KEITORA_HERDR_BIN`.
    pub env_override: Option<PathBuf>,
    /// The process `PATH`.
    pub path: Option<OsString>,
    /// `%USERPROFILE%\.herdr\packages\standalone\releases`.
    pub releases_root: Option<PathBuf>,
    /// Whether a path is an existing file.
    pub is_file: &'a dyn Fn(&Path) -> bool,
    /// The entry names of a directory (empty when it is missing).
    pub list_dir: &'a dyn Fn(&Path) -> Vec<String>,
}

fn real_is_file(p: &Path) -> bool {
    p.is_file()
}

fn real_list_dir(p: &Path) -> Vec<String> {
    std::fs::read_dir(p)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

impl DiscoveryInputs<'static> {
    /// Inputs read from the real process environment and filesystem.
    pub fn from_process(vars: &[(OsString, OsString)]) -> Self {
        Self {
            env_override: lookup(vars, HERDR_BIN_ENV).map(PathBuf::from),
            path: lookup(vars, "PATH").map(OsStr::to_os_string),
            releases_root: lookup_profile(vars).map(|p| {
                PathBuf::from(p)
                    .join(".herdr")
                    .join("packages")
                    .join("standalone")
                    .join("releases")
            }),
            is_file: &real_is_file,
            list_dir: &real_list_dir,
        }
    }
}

/// Find the stock herdr that reads the user's live server: `KEITORA_HERDR_BIN`, then `herdr.exe`
/// on `PATH`, then the newest standalone release. The user config is not consulted. It never
/// picks the app's bundled keitora-herdr: that one only runs the app's own managed server
/// (`keitora_core::herdr_bundle::discover`).
pub fn discover_exe(inputs: &DiscoveryInputs<'_>) -> Option<PathBuf> {
    if let Some(p) = &inputs.env_override {
        if (inputs.is_file)(p) {
            return Some(p.clone());
        }
    }
    if let Some(path) = &inputs.path {
        for dir in std::env::split_paths(path) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let cand = dir.join(HERDR_EXE_NAME);
            if (inputs.is_file)(&cand) {
                return Some(cand);
            }
        }
    }
    let root = inputs.releases_root.as_ref()?;
    release_order((inputs.list_dir)(root))
        .into_iter()
        .map(|name| root.join(name).join(HERDR_EXE_NAME))
        .find(|cand| (inputs.is_file)(cand))
}

// ---- runner -----------------------------------------------------------------

/// One finished herdr process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawOutput {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `herdr <args>` under a deadline. The seam tests replace.
pub trait Runner: Send + Sync {
    fn run(&self, args: &[String], deadline: Duration) -> Result<RawOutput, HerdrError>;
}

/// A runner for the live server that runs only `status server --json` and
/// `pane list`: every other shape, even an allowed one, is refused before
/// anything is spawned. A run only ever reads the live server; its own panes
/// live on a private one.
pub struct LiveReadOnly(Arc<dyn Runner>);

impl LiveReadOnly {
    /// Over the real runner with `env` (the live server's).
    pub fn over(env: HerdrEnv) -> Self {
        Self(Arc::new(RealRunner { env }))
    }
}

impl Runner for LiveReadOnly {
    fn run(&self, args: &[String], deadline: Duration) -> Result<RawOutput, HerdrError> {
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        match crate::server::owned::classify(&words)? {
            HerdrCall::StatusServer | HerdrCall::PaneList => self.0.run(args, deadline),
            _ => Err(HerdrError::Refused(
                "the live server takes only `status server --json` and `pane list` from this process"
                    .into(),
            )),
        }
    }
}

/// The real runner: `std::process::Command` with the isolated env.
pub struct RealRunner {
    pub env: HerdrEnv,
}

impl Runner for RealRunner {
    fn run(&self, args: &[String], deadline: Duration) -> Result<RawOutput, HerdrError> {
        keitora_probe_counters::inc(keitora_probe_counters::Counter::HerdrSpawn);
        run_bounded(self.env.command(args)?, &args.join(" "), deadline)
    }
}

/// Run `cmd` (already built at a choke point) to its end under `deadline`, reading its output;
/// past the deadline the child is killed, by its handle. `label` names it in a timeout.
pub fn run_bounded(cmd: Command, label: &str, deadline: Duration) -> Result<RawOutput, HerdrError> {
    run_bounded_with_input(cmd, label, deadline, None)
}

/// [`run_bounded`], with `input` written to the child's stdin (then closed) from a thread of
/// its own, so a child that doesn't read it can't stall the deadline; `None`: no stdin.
pub fn run_bounded_with_input(
    mut cmd: Command,
    label: &str,
    deadline: Duration,
    input: Option<&[u8]>,
) -> Result<RawOutput, HerdrError> {
    {
        cmd.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| HerdrError::Spawn(e.to_string()))?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            let input = input.to_vec();
            std::thread::spawn(move || {
                use std::io::Write as _;
                let _ = stdin.write_all(&input);
                // Dropped here: the child reads end of input.
            });
        }
        let drain = |r: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                if let Some(mut r) = r {
                    let _ = r.read_to_end(&mut buf);
                }
                String::from_utf8_lossy(&buf).into_owned()
            })
        };
        let out = drain(
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
        );
        let err = drain(
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
        );
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if start.elapsed() >= deadline => {
                    // Our own child, by handle: never a kill by image name.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(HerdrError::Timeout {
                        args: label.to_string(),
                    });
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => return Err(HerdrError::Spawn(e.to_string())),
            }
        };
        Ok(RawOutput {
            success: status.success(),
            code: status.code(),
            stdout: out.join().unwrap_or_default(),
            stderr: err.join().unwrap_or_default(),
        })
    }
}

// ---- client -----------------------------------------------------------------

/// `status server --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerStatus {
    pub running: bool,
    pub version: Option<String>,
    pub protocol: Option<u64>,
    pub socket: Option<String>,
}

/// A pane's identity, from `workspace create` or a `pane list` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneInfo {
    pub workspace_id: String,
    pub pane_id: String,
    pub terminal_id: String,
    pub cwd: Option<String>,
}

/// Parse a pane object; `None` when an id is missing.
pub fn parse_pane(value: &Value) -> Option<PaneInfo> {
    let s = |k: &str| value.get(k).and_then(Value::as_str).map(str::to_string);
    Some(PaneInfo {
        workspace_id: s("workspace_id")?,
        pane_id: s("pane_id")?,
        terminal_id: s("terminal_id")?,
        cwd: s("cwd"),
    })
}

/// The API error in a herdr output: stdout's JSON decides alone when it parses,
/// else stderr's.
pub fn error_body(out: &RawOutput) -> Option<HerdrError> {
    let parse = |s: &str| serde_json::from_str::<Value>(s.trim()).ok();
    let value = parse(&out.stdout).or_else(|| parse(&out.stderr))?;
    let err = value.get("error")?;
    let field = |k: &str| {
        err.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    Some(HerdrError::Api {
        code: field("code"),
        message: field("message"),
    })
}

/// Interpret a JSON call's output: an error body is an error even on exit 0; a
/// non-JSON success is `Null`; a non-JSON failure is [`HerdrError::Exit`].
pub fn interpret_json(out: &RawOutput) -> Result<Value, HerdrError> {
    if let Some(err) = error_body(out) {
        return Err(err);
    }
    if let Ok(v) = serde_json::from_str::<Value>(out.stdout.trim()) {
        return Ok(v);
    }
    if out.success {
        return Ok(Value::Null);
    }
    Err(HerdrError::Exit {
        code: out.code,
        stderr: out.stderr.clone(),
    })
}

/// `pane get`'s scroll position: how far the viewport sits above the live tail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollInfo {
    /// Lines above the live tail (`scroll.offset_from_bottom`; `0` is live).
    pub offset_from_bottom: u32,
    /// The most it can be (`scroll.max_offset_from_bottom`), when reported.
    pub max_offset: Option<u32>,
    /// The pane's row count (`scroll.viewport_rows`); `None` when absent or zero.
    pub viewport_rows: Option<u16>,
}

/// Parse a `pane get` body: the pane object under `/result/pane`, its scroll
/// position under `scroll`. `None` when `offset_from_bottom` is missing.
pub fn parse_scroll(value: &Value) -> Option<ScrollInfo> {
    let scroll = value.pointer("/result/pane/scroll")?;
    let num = |k: &str| scroll.get(k).and_then(Value::as_u64);
    let to_u32 = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
    Some(ScrollInfo {
        offset_from_bottom: num("offset_from_bottom").map(to_u32)?,
        max_offset: num("max_offset_from_bottom").map(to_u32),
        viewport_rows: num("viewport_rows")
            .map(|n| u16::try_from(n).unwrap_or(u16::MAX))
            .filter(|&n| n > 0),
    })
}

/// Interpret a raw (non-JSON) call's output, as `pane read` prints it: stdout as
/// is on success; on failure the error body, else [`HerdrError::Exit`].
pub fn interpret_raw(out: RawOutput) -> Result<String, HerdrError> {
    if out.success {
        return Ok(out.stdout);
    }
    if let Some(err) = error_body(&out) {
        return Err(err);
    }
    Err(HerdrError::Exit {
        code: out.code,
        stderr: out.stderr,
    })
}

/// The allowed herdr calls, over a [`Runner`]. Every argv is checked against
/// [`OwnedPanes`] first: its exact shape, and that any pane or terminal id in it
/// belongs to a pane this process created. A refused call never reaches the
/// runner.
#[derive(Clone)]
pub struct HerdrClient {
    runner: Arc<dyn Runner>,
    owned: OwnedPanes,
}

impl HerdrClient {
    pub fn new(runner: Arc<dyn Runner>, owned: OwnedPanes) -> Self {
        Self { runner, owned }
    }

    /// The set of panes this client may touch.
    pub fn owned(&self) -> &OwnedPanes {
        &self.owned
    }

    fn run_checked(&self, args: &[&str], deadline: Duration) -> Result<RawOutput, HerdrError> {
        self.owned.check(args)?;
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        self.runner.run(&args, deadline)
    }

    fn call_json(&self, args: &[&str], deadline: Duration) -> Result<Value, HerdrError> {
        interpret_json(&self.run_checked(args, deadline)?)
    }

    /// The server status; [`HerdrError::Down`] when it cannot be reached, answers
    /// with an error, or says it is not running.
    pub fn server_up(&self) -> Result<ServerStatus, HerdrError> {
        let v = self
            .call_json(&["status", "server", "--json"], STATUS_DEADLINE)
            .map_err(|e| HerdrError::Down(e.to_string()))?;
        let status = ServerStatus {
            running: v.get("running").and_then(Value::as_bool).unwrap_or(false),
            version: v.get("version").and_then(Value::as_str).map(str::to_string),
            protocol: v.get("protocol").and_then(Value::as_u64),
            socket: v.get("socket").and_then(Value::as_str).map(str::to_string),
        };
        if !status.running {
            return Err(HerdrError::Down("running is false".into()));
        }
        Ok(status)
    }

    /// `workspace create --cwd <cwd>` → the root pane.
    pub fn workspace_create(&self, cwd: &str) -> Result<PaneInfo, HerdrError> {
        let v = self.call_json(&["workspace", "create", "--cwd", cwd], CREATE_DEADLINE)?;
        v.pointer("/result/root_pane")
            .and_then(parse_pane)
            .ok_or_else(|| HerdrError::Parse("workspace create: missing root_pane ids".into()))
    }

    /// `pane close <pane_id>`; `pane_not_found` counts as success.
    pub fn pane_close(&self, pane_id: &str) -> Result<(), HerdrError> {
        match self.call_json(&["pane", "close", pane_id], QUICK_DEADLINE) {
            Ok(_) => Ok(()),
            Err(e) if e.api_code() == Some("pane_not_found") => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// `pane list` read strictly: how many entries the answer had, and those that parsed
    /// (a caller that must not miss a pane compares the two).
    pub fn pane_list_strict(&self) -> Result<(usize, Vec<PaneInfo>), HerdrError> {
        let v = self.call_json(&["pane", "list"], QUICK_DEADLINE)?;
        let panes = v
            .pointer("/result/panes")
            .and_then(Value::as_array)
            .ok_or_else(|| HerdrError::Parse("pane list: missing result.panes".into()))?;
        Ok((panes.len(), panes.iter().filter_map(parse_pane).collect()))
    }

    /// `pane list` → every pane with its ids (entries missing ids are skipped).
    pub fn pane_list(&self) -> Result<Vec<PaneInfo>, HerdrError> {
        self.pane_list_strict().map(|(_, panes)| panes)
    }

    /// `pane read <pane> --source <s> --format <f> [--lines N]` → the rendered
    /// content as herdr prints it (raw, not JSON). Read-only.
    pub fn pane_read(
        &self,
        pane_id: &str,
        source: ReadSource,
        format: ReadFormat,
        lines: Option<u32>,
    ) -> Result<String, HerdrError> {
        let args = pane_read_args(pane_id, source, format, lines);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        interpret_raw(self.run_checked(&args, QUICK_DEADLINE)?)
    }

    /// `pane get <pane>` → its scroll position. Read-only.
    pub fn pane_get(&self, pane_id: &str) -> Result<ScrollInfo, HerdrError> {
        let v = self.call_json(&["pane", "get", pane_id], QUICK_DEADLINE)?;
        parse_scroll(&v)
            .ok_or_else(|| HerdrError::Parse("pane get: missing scroll.offset_from_bottom".into()))
    }

    /// The raw text of `herdr --help` (read-only, any exit code).
    pub fn help(&self) -> Result<String, HerdrError> {
        let out = self.run_checked(&["--help"], QUICK_DEADLINE)?;
        Ok(if out.stdout.trim().is_empty() {
            out.stderr
        } else {
            out.stdout
        })
    }
}

/// The `pane read` argv; `--lines` only when a cap is asked for.
pub fn pane_read_args(
    pane_id: &str,
    source: ReadSource,
    format: ReadFormat,
    lines: Option<u32>,
) -> Vec<String> {
    let mut args: Vec<String> = [
        "pane",
        "read",
        pane_id,
        "--source",
        source.as_str(),
        "--format",
        format.as_str(),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if let Some(n) = lines {
        args.push("--lines".into());
        args.push(n.to_string());
    }
    args
}

/// The subcommand names a clap-style `--help` lists under its `Commands:` header.
pub fn help_subcommands(help: &str) -> Vec<String> {
    let mut in_commands = false;
    let mut out = Vec::new();
    for line in help.lines() {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("commands:") || trimmed.eq_ignore_ascii_case("subcommands:")
        {
            in_commands = true;
            continue;
        }
        if !in_commands {
            continue;
        }
        if trimmed.is_empty() {
            if out.is_empty() {
                continue;
            }
            break;
        }
        if !line.starts_with(char::is_whitespace) {
            break;
        }
        if let Some(word) = trimmed.split_whitespace().next() {
            out.push(word.trim_end_matches(',').to_string());
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)] // tests of the Keitora home lookup itself
pub(crate) mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// A scripted runner: pops one response per call and records the argv.
    #[derive(Default)]
    pub struct FakeRunner {
        pub calls: Mutex<Vec<Vec<String>>>,
        pub responses: Mutex<VecDeque<Result<RawOutput, HerdrError>>>,
    }

    impl FakeRunner {
        pub fn push_json(&self, body: &str) {
            self.responses.lock().unwrap().push_back(Ok(RawOutput {
                success: true,
                code: Some(0),
                stdout: body.into(),
                stderr: String::new(),
            }));
        }
        pub fn push(&self, r: Result<RawOutput, HerdrError>) {
            self.responses.lock().unwrap().push_back(r);
        }
        pub fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl Runner for FakeRunner {
        fn run(&self, args: &[String], _deadline: Duration) -> Result<RawOutput, HerdrError> {
            self.calls.lock().unwrap().push(args.to_vec());
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(HerdrError::Spawn("no scripted response".into())))
        }
    }

    pub const UP: &str = r#"{"running":true,"version":"0.9.5","protocol":22,"socket":"s"}"#;

    fn os(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    #[test]
    fn env_uses_keitora_home_when_set() {
        let vars = os(&[
            ("KEITORA_HOME", r"D:\scratch\kh"),
            ("USERPROFILE", r"C:\Users\x"),
        ]);
        let env = HerdrEnv::from_vars(&vars, "herdr".into()).unwrap();
        assert_eq!(env.home, PathBuf::from(r"D:\scratch\kh").join("herdr"));
    }

    #[test]
    fn a_whitespace_keitora_home_is_unset() {
        let vars = os(&[("USERPROFILE", r"C:\Users\x"), ("KEITORA_HOME", " \t")]);
        assert_eq!(keitora_home_var(&vars), None);
        assert_eq!(
            keitora_home(&vars),
            Some(PathBuf::from(r"C:\Users\x").join(".keitora"))
        );
        let vars = os(&[("KEITORA_HOME", r"D:\my home ")]);
        assert_eq!(keitora_home_var(&vars), Some(OsStr::new(r"D:\my home ")));
    }

    #[test]
    fn a_relative_keitora_home_is_unset() {
        for rel in [r"rel\home", "~/x", r"\foo", "C:foo", r" D:\kh", "."] {
            let vars = os(&[("USERPROFILE", r"C:\Users\x"), ("KEITORA_HOME", rel)]);
            assert_eq!(keitora_home_var(&vars), None, "{rel:?}");
            assert_eq!(
                keitora_home(&vars),
                Some(PathBuf::from(r"C:\Users\x").join(".keitora")),
                "{rel:?}"
            );
        }
        for abs in [
            r"D:\kh",
            "d:/kh",
            r"\\srv\share\kh",
            "//srv/share/kh",
            r"\\?\UNC\srv\share\kh",
            r"\\?\C:\kh",
        ] {
            let vars = os(&[("KEITORA_HOME", abs)]);
            assert_eq!(keitora_home_var(&vars), Some(OsStr::new(abs)), "{abs:?}");
        }
    }

    #[test]
    fn env_falls_back_to_userprofile_and_sets_the_three_vars() {
        let vars = os(&[("USERPROFILE", r"C:\Users\x"), ("KEITORA_HOME", "")]);
        let env = HerdrEnv::from_vars(&vars, "herdr".into()).unwrap();
        let home = PathBuf::from(r"C:\Users\x").join(".keitora").join("herdr");
        assert_eq!(env.home, home);
        let set: Vec<(&str, PathBuf)> = env
            .set
            .iter()
            .map(|(k, v)| (k.as_str(), PathBuf::from(v)))
            .collect();
        assert_eq!(
            set,
            vec![
                ("XDG_CONFIG_HOME", home.join("config")),
                ("XDG_STATE_HOME", home.join("state")),
                (
                    "HERDR_CONFIG_PATH",
                    home.join("config").join("herdr").join("config.toml")
                ),
            ]
        );
        assert_eq!(env.state_dir(), home.join("state"));
    }

    #[test]
    fn env_without_any_home_is_a_setup_error() {
        assert!(matches!(
            HerdrEnv::from_vars(&os(&[("PATH", "x")]), "herdr".into()),
            Err(HerdrError::Setup(_))
        ));
    }

    #[test]
    fn env_removes_every_herdr_var_case_insensitively() {
        let vars = os(&[
            ("USERPROFILE", r"C:\Users\x"),
            ("HERDR_SOCKET", "a"),
            ("herdr_pane_id", "b"),
            ("Herdr_Config_Path", "c"),
            ("HERDRX", "keep"),
            ("MY_HERDR_THING", "keep"),
            ("KEITORA_PERF_TRACE", "t"),
            ("keitora_perf_timer", "1"),
            ("KEITORA_PERFX", "keep"),
            ("KEITORA_HOME", r"C:\Users\x\.keitora"),
        ]);
        let env = HerdrEnv::from_vars(&vars, "herdr".into()).unwrap();
        assert_eq!(
            env.remove,
            vec![
                "HERDR_SOCKET",
                "Herdr_Config_Path",
                "KEITORA_PERF_TRACE",
                "herdr_pane_id",
                "keitora_perf_timer"
            ]
        );
        assert!(!is_stripped_var("H\u{e9}RDR_X"));
        assert!(!is_stripped_var("KEITORA_PERF"));
    }

    #[test]
    fn env_removes_xdg_dirs_only_under_the_keitora_home() {
        let vars = os(&[
            ("USERPROFILE", r"C:\Users\x"),
            ("XDG_DATA_HOME", r"C:/Users/X/.keitora/data"),
            ("XDG_CACHE_HOME", r"C:\Users\x\.keitora-other\cache"),
            ("XDG_RUNTIME_DIR", r"\\?\C:\Users\x\.keitora"),
        ]);
        let env = HerdrEnv::from_vars(&vars, "herdr".into()).unwrap();
        assert_eq!(env.remove, vec!["XDG_DATA_HOME", "XDG_RUNTIME_DIR"]);
    }

    #[test]
    fn env_apply_sets_and_removes() {
        let vars = os(&[("USERPROFILE", r"C:\Users\x"), ("HERDR_SOCKET", "a")]);
        let env = HerdrEnv::from_vars(&vars, "herdr".into()).unwrap();
        let cmd = env.command(&["status", "server", "--json"]).unwrap();
        let envs: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert!(envs.contains(&("HERDR_SOCKET".into(), None)));
        assert!(envs
            .iter()
            .any(|(k, v)| k == "XDG_STATE_HOME"
                && v.as_deref().is_some_and(|v| v.ends_with("state"))));
    }

    #[test]
    fn command_refuses_before_building_anything() {
        let vars = os(&[("USERPROFILE", r"C:\Users\x")]);
        let env = HerdrEnv::from_vars(&vars, "herdr".into()).unwrap();
        assert!(matches!(
            env.command(&["server"]),
            Err(HerdrError::Refused(_))
        ));
        let runner = RealRunner { env };
        let refused = runner.run(&["server".to_string()], QUICK_DEADLINE);
        assert!(matches!(refused, Err(HerdrError::Refused(_))));
    }
    #[test]
    fn normalize_and_is_under() {
        assert_eq!(normalize_path(r"\\?\C:\A\b\"), r"c:\a\b");
        assert_eq!(normalize_path("C:/A/b"), r"c:\a\b");
        assert_eq!(normalize_path(r"C:\"), r"c:\");
        assert!(is_under(r"C:\Tmp\poc\run\1", "c:/tmp/poc"));
        assert!(is_under("c:/tmp/poc", r"C:\Tmp\Poc\"));
        assert!(!is_under(r"C:\Tmp\poc-other", r"C:\Tmp\poc"));
        assert!(is_under(r"C:\anything", r"C:\"));
    }

    #[test]
    fn version_parse_and_release_order() {
        assert_eq!(
            parse_release_version("0.9.5-x86_64-pc-windows-msvc"),
            Some((0, 9, 5))
        );
        assert_eq!(parse_release_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_release_version("1.2"), None);
        assert_eq!(parse_release_version("1a.2.3"), None);
        let order = release_order(vec![
            "0.9.5-x86_64-pc-windows-msvc".into(),
            "junk".into(),
            "0.10.0-x86_64-pc-windows-msvc".into(),
            "0.9.10-x86_64-pc-windows-msvc".into(),
            "v0.9.5-aarch64".into(),
        ]);
        assert_eq!(
            order,
            vec![
                "0.10.0-x86_64-pc-windows-msvc",
                "0.9.10-x86_64-pc-windows-msvc",
                "v0.9.5-aarch64",
                "0.9.5-x86_64-pc-windows-msvc",
                "junk",
            ]
        );
    }

    fn discover_with(
        env_override: Option<&str>,
        path: Option<&str>,
        files: &[&str],
        releases: &[&str],
    ) -> Option<PathBuf> {
        let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        let releases: Vec<String> = releases.iter().map(|s| s.to_string()).collect();
        let is_file = move |p: &Path| files.iter().any(|f| f == p);
        let list_dir = move |_: &Path| releases.clone();
        discover_exe(&DiscoveryInputs {
            env_override: env_override.map(PathBuf::from),
            path: path.map(OsString::from),
            releases_root: Some(PathBuf::from("R")),
            is_file: &is_file,
            list_dir: &list_dir,
        })
    }

    #[test]
    fn discovery_order_override_then_path_then_newest_release() {
        let on_path = PathBuf::from("P2").join(HERDR_EXE_NAME);
        let rel_new = PathBuf::from("R").join("0.10.0-t").join(HERDR_EXE_NAME);
        let rel_old = PathBuf::from("R").join("0.9.5-t").join(HERDR_EXE_NAME);
        let files_all = [
            "OVR",
            on_path.to_str().unwrap(),
            rel_new.to_str().unwrap(),
            rel_old.to_str().unwrap(),
        ];
        let sep = if cfg!(windows) { ";" } else { ":" };
        let path = format!("P1{sep}{sep}P2");
        let rels = ["0.9.5-t", "0.10.0-t"];
        assert_eq!(
            discover_with(Some("OVR"), Some(&path), &files_all, &rels),
            Some("OVR".into())
        );
        // A missing override falls through.
        assert_eq!(
            discover_with(Some("NOPE"), Some(&path), &files_all, &rels),
            Some(on_path.clone())
        );
        assert_eq!(
            discover_with(None, None, &files_all, &rels),
            Some(rel_new.clone())
        );
        // The newest release without an exe is skipped.
        assert_eq!(
            discover_with(None, None, &[rel_old.to_str().unwrap()], &rels),
            Some(rel_old)
        );
        assert_eq!(discover_with(None, None, &[], &rels), None);
    }

    fn client(fake: &Arc<FakeRunner>) -> HerdrClient {
        HerdrClient::new(
            fake.clone(),
            crate::server::owned::tests::owned_with(&[("w1:p1", "term_1")]),
        )
    }

    #[test]
    fn the_live_read_only_runner_passes_status_and_pane_list() {
        let fake = Arc::new(FakeRunner::default());
        fake.push_json(UP);
        fake.push_json(r#"{"result":{"panes":[]}}"#);
        let live = HerdrClient::new(Arc::new(LiveReadOnly(fake.clone())), OwnedPanes::new());
        assert!(live.server_up().is_ok());
        assert_eq!(live.pane_list().unwrap(), vec![]);
        assert_eq!(
            fake.calls(),
            vec![vec!["status", "server", "--json"], vec!["pane", "list"]]
        );
    }

    #[test]
    fn the_live_read_only_runner_refuses_everything_else_without_running_it() {
        let fake = Arc::new(FakeRunner::default());
        let live = LiveReadOnly(fake.clone());
        for argv in [
            &["workspace", "create", "--cwd", r"D:\scratch\x"][..],
            &["pane", "close", "w1:p1"],
            &["pane", "get", "w1:p1"],
            &["--help"],
            &["server", "stop"],
            &[],
        ] {
            let args: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
            assert!(
                matches!(live.run(&args, QUICK_DEADLINE), Err(HerdrError::Refused(_))),
                "{argv:?}"
            );
        }
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn server_up_reads_the_flat_status() {
        let fake = Arc::new(FakeRunner::default());
        fake.push_json(UP);
        let s = client(&fake).server_up().unwrap();
        assert_eq!(s.version.as_deref(), Some("0.9.5"));
        assert_eq!(s.protocol, Some(22));
        assert_eq!(fake.calls(), vec![vec!["status", "server", "--json"]]);
    }

    #[test]
    fn server_down_on_false_error_body_or_spawn_failure() {
        let fake = Arc::new(FakeRunner::default());
        fake.push_json(r#"{"running":false}"#);
        fake.push_json(r#"{"error":{"code":"x","message":"m"}}"#);
        fake.push(Err(HerdrError::Spawn("gone".into())));
        let c = client(&fake);
        for _ in 0..3 {
            assert!(matches!(c.server_up(), Err(HerdrError::Down(_))));
        }
    }

    #[test]
    fn error_body_counts_even_on_exit_zero_and_falls_back_to_stderr() {
        let out = RawOutput {
            success: true,
            code: Some(0),
            stdout: r#"{"error":{"code":"pane_not_found","message":"no"}}"#.into(),
            stderr: String::new(),
        };
        assert_eq!(
            interpret_json(&out).unwrap_err().api_code(),
            Some("pane_not_found")
        );
        let out = RawOutput {
            success: false,
            code: Some(1),
            stdout: String::new(),
            stderr: r#"{"error":{"code":"bad","message":"no"}}"#.into(),
        };
        assert_eq!(interpret_json(&out).unwrap_err().api_code(), Some("bad"));
        let out = RawOutput {
            success: false,
            code: Some(2),
            stdout: "not json".into(),
            stderr: "boom".into(),
        };
        assert_eq!(
            interpret_json(&out),
            Err(HerdrError::Exit {
                code: Some(2),
                stderr: "boom".into()
            })
        );
        let out = RawOutput {
            success: true,
            ..Default::default()
        };
        assert_eq!(interpret_json(&out), Ok(Value::Null));
    }

    #[test]
    fn workspace_create_reads_the_root_pane() {
        let fake = Arc::new(FakeRunner::default());
        fake.push_json(r#"{"id":"cli:workspace:create","result":{"root_pane":{"pane_id":"w2:p1","terminal_id":"term_1","workspace_id":"w2","cwd":"D:\\scratch\\1"}}}"#);
        fake.push_json(r#"{"result":{"root_pane":{"pane_id":"w2:p1"}}}"#);
        let c = client(&fake);
        let p = c.workspace_create(r"D:\scratch\1").unwrap();
        assert_eq!(
            p,
            PaneInfo {
                workspace_id: "w2".into(),
                pane_id: "w2:p1".into(),
                terminal_id: "term_1".into(),
                cwd: Some(r"D:\scratch\1".into()),
            }
        );
        assert!(matches!(c.workspace_create("x"), Err(HerdrError::Parse(_))));
        assert_eq!(
            fake.calls()[0],
            vec!["workspace", "create", "--cwd", r"D:\scratch\1"]
        );
    }

    #[test]
    fn pane_close_treats_not_found_as_success() {
        let fake = Arc::new(FakeRunner::default());
        fake.push_json(r#"{"result":{}}"#);
        fake.push_json(r#"{"error":{"code":"pane_not_found","message":"gone"}}"#);
        fake.push_json(r#"{"error":{"code":"other","message":"no"}}"#);
        let c = client(&fake);
        assert!(c.pane_close("w1:p1").is_ok());
        assert!(c.pane_close("w1:p1").is_ok());
        assert!(c.pane_close("w1:p1").is_err());
        assert_eq!(fake.calls()[0], vec!["pane", "close", "w1:p1"]);
    }

    #[test]
    fn pane_list_skips_entries_missing_ids() {
        let fake = Arc::new(FakeRunner::default());
        fake.push_json(r#"{"result":{"panes":[{"pane_id":"w1:p1","terminal_id":"t","workspace_id":"w1","cwd":"c"},{"pane_id":"w2:p1"}]}}"#);
        fake.push_json(r#"{"result":{}}"#);
        let c = client(&fake);
        let panes = c.pane_list().unwrap();
        assert_eq!(panes.len(), 1);
        assert_eq!(panes[0].cwd.as_deref(), Some("c"));
        assert!(matches!(c.pane_list(), Err(HerdrError::Parse(_))));
    }

    #[test]
    fn help_returns_raw_text_and_lists_subcommands() {
        let fake = Arc::new(FakeRunner::default());
        let text = "A terminal multiplexer\n\nUsage: herdr <COMMAND>\n\nCommands:\n  workspace  Manage workspaces\n  pane       Manage panes\n  status     Show status\n  help       Print help\n\nOptions:\n  -h, --help  Print help\n";
        fake.push(Ok(RawOutput {
            success: true,
            code: Some(0),
            stdout: text.into(),
            stderr: String::new(),
        }));
        let got = client(&fake).help().unwrap();
        assert_eq!(got, text);
        assert_eq!(fake.calls()[0], vec!["--help"]);
        assert_eq!(
            help_subcommands(text),
            vec!["workspace", "pane", "status", "help"]
        );
        assert!(help_subcommands("no commands here").is_empty());
    }

    #[test]
    fn foreign_ids_are_refused_before_the_runner_runs() {
        let fake = Arc::new(FakeRunner::default());
        let c = client(&fake);
        let refused = |r: Result<(), HerdrError>| matches!(r, Err(HerdrError::Refused(_)));
        assert!(refused(c.pane_close("w2:p1")));
        assert!(refused(
            c.pane_read("w2:p1", ReadSource::Visible, ReadFormat::Ansi, None)
                .map(|_| ())
        ));
        assert!(refused(c.pane_get("w2:p1").map(|_| ())));
        assert!(fake.calls().is_empty(), "nothing reached the runner");
    }

    #[test]
    fn pane_read_returns_raw_stdout_and_builds_the_exact_argv() {
        let fake = Arc::new(FakeRunner::default());
        // Raw ANSI that happens to look like JSON is still returned as is.
        let body = "\x1b[1mC:\\Users\\x>\x1b[0m {\"error\":1}\r\n";
        fake.push(Ok(RawOutput {
            success: true,
            code: Some(0),
            stdout: body.into(),
            stderr: String::new(),
        }));
        fake.push(Ok(RawOutput {
            success: false,
            code: Some(1),
            stdout: r#"{"error":{"code":"pane_not_found","message":"gone"}}"#.into(),
            stderr: String::new(),
        }));
        fake.push(Ok(RawOutput {
            success: false,
            code: Some(3),
            stdout: String::new(),
            stderr: "boom".into(),
        }));
        let c = client(&fake);
        let got = c
            .pane_read("w1:p1", ReadSource::Visible, ReadFormat::Ansi, None)
            .unwrap();
        assert_eq!(got, body);
        let err = c
            .pane_read("w1:p1", ReadSource::Recent, ReadFormat::Text, Some(500))
            .unwrap_err();
        assert_eq!(err.api_code(), Some("pane_not_found"));
        assert_eq!(
            c.pane_read("w1:p1", ReadSource::Recent, ReadFormat::Text, None),
            Err(HerdrError::Exit {
                code: Some(3),
                stderr: "boom".into()
            })
        );
        let calls = fake.calls();
        assert_eq!(
            calls[0],
            ["pane", "read", "w1:p1", "--source", "visible", "--format", "ansi"]
        );
        assert_eq!(
            calls[1],
            ["pane", "read", "w1:p1", "--source", "recent", "--format", "text", "--lines", "500"]
        );
    }

    #[test]
    fn pane_get_reads_the_scroll_offset() {
        let fake = Arc::new(FakeRunner::default());
        fake.push_json(
            r#"{"result":{"pane":{"pane_id":"w1:p1","scroll":{"offset_from_bottom":12,"max_offset_from_bottom":400,"viewport_rows":30}}}}"#,
        );
        fake.push_json(r#"{"result":{"pane":{"pane_id":"w1:p1","scroll":{"offset_from_bottom":0,"viewport_rows":0}}}}"#);
        fake.push_json(r#"{"result":{"pane":{"pane_id":"w1:p1"}}}"#);
        fake.push_json(r#"{"error":{"code":"pane_not_found","message":"gone"}}"#);
        let c = client(&fake);
        assert_eq!(
            c.pane_get("w1:p1").unwrap(),
            ScrollInfo {
                offset_from_bottom: 12,
                max_offset: Some(400),
                viewport_rows: Some(30),
            }
        );
        assert_eq!(
            c.pane_get("w1:p1").unwrap(),
            ScrollInfo {
                offset_from_bottom: 0,
                max_offset: None,
                viewport_rows: None,
            }
        );
        assert!(matches!(c.pane_get("w1:p1"), Err(HerdrError::Parse(_))));
        assert_eq!(
            c.pane_get("w1:p1").unwrap_err().api_code(),
            Some("pane_not_found")
        );
        assert_eq!(fake.calls()[0], ["pane", "get", "w1:p1"]);
    }

    #[test]
    fn parse_scroll_saturates_huge_values() {
        let v: Value = serde_json::from_str(
            r#"{"result":{"pane":{"scroll":{"offset_from_bottom":99999999999,"viewport_rows":100000}}}}"#,
        )
        .unwrap();
        let s = parse_scroll(&v).unwrap();
        assert_eq!(s.offset_from_bottom, u32::MAX);
        assert_eq!(s.viewport_rows, Some(u16::MAX));
    }
}
