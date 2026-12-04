//! A minimal JSON-RPC-2.0-over-stdio client for `codex app-server`, generic over its
//! streams (a spawned child in production, an in-process fake in tests), and the
//! process helpers the transfer spawns Codex with.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::codex_env::{parse_codex_version_output, CodexEnv, CodexHomeSource};
use super::handoff::summarize_with;
use super::import::ImportResult;
use super::seams::{ChildEnv, CodexLauncher, TransferHome, VersionProbe, VettedExe};
use super::HandoffSummary;
use super::{
    TransferFailure, POLL_SLICE, STDERR_LINE_MAX_BYTES, STDERR_RING_MAX_BYTES,
    STDERR_RING_MAX_LINES, TEARDOWN_GRACE,
};
use crate::procs::truncate_at_char_boundary;

// ---------------------------------------------------------------------------
// Minimal JSON-RPC-2.0-over-stdio client for `codex app-server`
// ---------------------------------------------------------------------------

/// A parsed inbound line. Classified purely so the request/response/notification
/// demux is unit-testable.
#[derive(Debug, PartialEq)]
enum Frame {
    /// A response to one of our requests (integer `id`, no `method`).
    Response {
        id: i64,
        result: Option<Value>,
        error: Option<RpcErrData>,
    },
    /// A notification (has `method`, no `id` or a `null` one).
    Notification { method: String, params: Value },
    /// A server-initiated request (has both `id` and `method`) — we reply `-32601`.
    /// The id is kept verbatim: servers may use integers or strings.
    ServerRequest { id: Value, method: String },
    /// Unrecognized shape.
    Junk,
}

#[derive(Debug, Clone, PartialEq)]
struct RpcErrData {
    code: i64,
    message: String,
}

/// A request failure: an RPC error object (carries `code`, e.g. `-32601`), a
/// transport failure, the server going away, the shared deadline passing, or the
/// user cancelling.
#[derive(Debug)]
pub(crate) enum ReqErr {
    Rpc { code: i64, message: String },
    Transport(String),
    Closed,
    TimedOut,
    Cancelled,
}

impl std::fmt::Display for ReqErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReqErr::Rpc { code, message } => {
                write!(f, "codex app-server error {code}: {message}")
            }
            ReqErr::Transport(m) => write!(f, "{m}"),
            ReqErr::Closed => write!(f, "codex app-server closed unexpectedly"),
            ReqErr::TimedOut => write!(f, "timed out waiting for codex app-server"),
            ReqErr::Cancelled => write!(f, "cancelled"),
        }
    }
}

/// Classify one inbound JSON message. Pure.
///
/// A `null` id counts as absent. A response must carry an integer id (we only
/// ever send integer ids), so a string-id response is junk; a server request may
/// carry either.
fn classify(v: &Value) -> Frame {
    let method = v.get("method").and_then(Value::as_str);
    let id = v.get("id").filter(|i| !i.is_null());
    match (id, method) {
        (Some(id), Some(m)) => Frame::ServerRequest {
            id: id.clone(),
            method: m.to_string(),
        },
        (Some(id), None) => {
            let Some(id) = id.as_i64() else {
                return Frame::Junk;
            };
            let error = v.get("error").map(|e| RpcErrData {
                code: e.get("code").and_then(Value::as_i64).unwrap_or(0),
                message: e
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            });
            Frame::Response {
                id,
                result: v.get("result").cloned(),
                error,
            }
        }
        (None, Some(m)) => Frame::Notification {
            method: m.to_string(),
            params: v.get("params").cloned().unwrap_or(Value::Null),
        },
        (None, None) => Frame::Junk,
    }
}

/// A bounded, newest-wins buffer of the app-server's stderr lines, shared between
/// the pump thread and the client. Codex's real failure reason usually lands here,
/// so it is captured while the process is alive rather than read after it exits.
#[derive(Clone)]
struct StderrRing {
    inner: Arc<Mutex<RingInner>>,
    /// Set by the pump on EOF or a read error.
    done: Arc<AtomicBool>,
}

#[derive(Default)]
struct RingInner {
    lines: VecDeque<String>,
    bytes: usize,
}

impl StderrRing {
    fn new() -> Self {
        StderrRing {
            inner: Arc::new(Mutex::new(RingInner::default())),
            done: Arc::new(AtomicBool::new(false)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RingInner> {
        // Stderr text must never panic the import: recover a poisoned lock.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Append one line (cut to the per-line cap), then drop the oldest lines until
    /// both the line and byte caps hold. The newest lines always survive.
    fn push(&self, line: &str) {
        let line = truncate_at_char_boundary(line, STDERR_LINE_MAX_BYTES).to_string();
        let mut g = self.lock();
        g.bytes += line.len();
        g.lines.push_back(line);
        while g.lines.len() > STDERR_RING_MAX_LINES || g.bytes > STDERR_RING_MAX_BYTES {
            match g.lines.pop_front() {
                Some(old) => g.bytes -= old.len(),
                None => break,
            }
        }
    }

    fn mark_done(&self) {
        self.done.store(true, Ordering::Release);
    }

    /// The buffered lines joined by `\n`; `""` when empty. Never waits.
    fn tail(&self) -> String {
        let g = self.lock();
        g.lines
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Wait up to `wait` for the pump to hit EOF, then [`tail`](Self::tail). Used
    /// only where the process is known or suspected dead, so a crashing Codex's
    /// last words are not lost to a race with the pump.
    fn tail_settled(&self, wait: Duration) -> String {
        let until = Instant::now() + wait;
        while !self.done.load(Ordering::Acquire) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.tail()
    }
}

/// Drain `stderr` into `ring` line by line until EOF or a read error, then mark
/// the ring done. Reads bytes, so invalid UTF-8 is decoded lossily instead of
/// ending the loop. Blocking; run on its own thread.
fn pump_stderr<E: Read>(stderr: E, ring: StderrRing) {
    let mut reader = BufReader::new(stderr);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&buf);
                let line = text.trim_end_matches(['\r', '\n']);
                if !line.trim().is_empty() {
                    ring.push(line);
                }
            }
        }
    }
    ring.mark_done();
}

/// Drain the app-server's stdout: newline-delimited JSON → classified frames →
/// channel. The sender drops on EOF, which the client sees as `Closed`.
fn pump_stdout<R: Read>(stdout: R, tx: Sender<Frame>) {
    let mut reader = BufReader::new(stdout);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&buf);
                let line = text.trim();
                if line.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                if tx.send(classify(&v)).is_err() {
                    break;
                }
            }
        }
    }
}

/// What `initialize` told us about the server.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct HandshakeInfo {
    /// `codexHome`, kept only when it is a non-empty absolute path.
    pub(crate) codex_home: Option<PathBuf>,
    /// `userAgent`, when it is a string.
    pub(crate) user_agent: Option<String>,
}

impl HandshakeInfo {
    pub(crate) fn from_initialize(result: &Value) -> Self {
        let codex_home = result
            .get("codexHome")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let user_agent = result
            .get("userAgent")
            .and_then(Value::as_str)
            .map(str::to_string);
        HandshakeInfo {
            codex_home,
            user_agent,
        }
    }
}

/// Called once from `Drop` with the grace period to wait for a clean exit before
/// killing. A real child wraps the process; the test fake records the call.
pub(crate) type Teardown = Box<dyn FnOnce(Duration) + Send>;

/// The `codex app-server` client: newline-delimited JSON over a writer, integer
/// request ids, stdout and stderr pump threads, and a buffer for notifications
/// that arrive while awaiting a response. Generic over the writer so tests can
/// drive it with an in-process fake; every read honours the cancel flag and the
/// one shared deadline.
pub struct AppServer<W: Write> {
    /// `None` after close.
    stdin: Option<W>,
    rx: Receiver<Frame>,
    stderr: StderrRing,
    next_id: i64,
    /// Notifications seen while awaiting a response, scanned by `wait_notification`.
    notif_buf: VecDeque<(String, Value)>,
    pub(crate) cancel: Arc<AtomicBool>,
    deadline: Instant,
    /// Set by `abort`: teardown then kills without a grace period.
    pub(crate) aborted: bool,
    teardown: Option<Teardown>,
    /// The `clientInfo.version` the handshake sends: this crate's version unless
    /// the host sets its own.
    pub(crate) client_version: &'static str,
}

impl<W: Write> AppServer<W> {
    /// Build a client over arbitrary streams. The reader and stderr streams are
    /// consumed by their pump threads here (neither is joined).
    pub fn from_streams<R, E>(
        reader: R,
        stderr: E,
        writer: W,
        cancel: Arc<AtomicBool>,
        deadline: Instant,
        teardown: Option<Teardown>,
    ) -> Self
    where
        R: Read + Send + 'static,
        E: Read + Send + 'static,
    {
        let (tx, rx) = std::sync::mpsc::channel::<Frame>();
        std::thread::spawn(move || pump_stdout(reader, tx));
        let ring = StderrRing::new();
        {
            let ring = ring.clone();
            std::thread::spawn(move || pump_stderr(stderr, ring));
        }
        AppServer {
            stdin: Some(writer),
            rx,
            stderr: ring,
            next_id: 1,
            notif_buf: VecDeque::new(),
            cancel,
            deadline,
            aborted: false,
            teardown,
            client_version: env!("CARGO_PKG_VERSION"),
        }
    }

    /// Mark the server for an immediate kill (no grace) when it is dropped. Used on
    /// cancel and timeout, where waiting for a clean exit is pointless.
    pub(crate) fn abort(&mut self) {
        self.aborted = true;
    }

    /// Handshake: `initialize` request (clientInfo names Keitora; `capabilities`
    /// reproduced verbatim incl. `optOutNotificationMethods`) then the mandatory
    /// `initialized` notification.
    pub(crate) fn handshake(&mut self) -> Result<HandshakeInfo, ReqErr> {
        let init = json!({
            "clientInfo": { "title": "Keitora", "name": "Keitora", "version": self.client_version },
            "capabilities": {
                "experimentalApi": false,
                "requestAttestation": false,
                "optOutNotificationMethods": [
                    "item/agentMessage/delta",
                    "item/reasoning/summaryTextDelta",
                    "item/reasoning/summaryPartAdded",
                    "item/reasoning/textDelta"
                ]
            }
        });
        let result = self.request("initialize", init)?;
        let info = HandshakeInfo::from_initialize(&result);
        self.send(&json!({ "method": "initialized", "params": {} }))
            .map_err(ReqErr::Transport)?;
        Ok(info)
    }

    fn send(&mut self, msg: &Value) -> Result<(), String> {
        let line = format!(
            "{}\n",
            serde_json::to_string(msg).map_err(|e| e.to_string())?
        );
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "codex app-server stdin is closed".to_string())?;
        stdin
            .write_all(line.as_bytes())
            .map_err(|e| format!("write codex app-server stdin: {e}"))?;
        stdin
            .flush()
            .map_err(|e| format!("flush codex app-server stdin: {e}"))
    }

    /// The one receive loop: waits in short slices so a cancel is noticed within
    /// [`POLL_SLICE`], and gives up at the shared deadline.
    fn next_frame(&mut self) -> Result<Frame, ReqErr> {
        loop {
            if self.cancel.load(Ordering::Acquire) {
                return Err(ReqErr::Cancelled);
            }
            let now = Instant::now();
            if now >= self.deadline {
                return Err(ReqErr::TimedOut);
            }
            let slice = (self.deadline - now).min(POLL_SLICE);
            match self.rx.recv_timeout(slice) {
                Ok(f) => return Ok(f),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err(ReqErr::Closed),
            }
        }
    }

    /// Send a request and await its matching response, buffering notifications and
    /// replying `-32601` to any server-initiated request meanwhile.
    pub(crate) fn request(&mut self, method: &str, params: Value) -> Result<Value, ReqErr> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({ "id": id, "method": method, "params": params }))
            .map_err(ReqErr::Transport)?;
        loop {
            match self.next_frame()? {
                Frame::Response {
                    id: rid,
                    result,
                    error,
                } if rid == id => {
                    return match error {
                        Some(err) => Err(ReqErr::Rpc {
                            code: err.code,
                            message: err.message,
                        }),
                        None => Ok(result.unwrap_or(Value::Null)),
                    };
                }
                Frame::Notification { method: m, params } => self.notif_buf.push_back((m, params)),
                Frame::ServerRequest { id: sid, .. } => self.reject_server_request(&sid),
                Frame::Response { .. } | Frame::Junk => {}
            }
        }
    }

    /// Await the first `method` notification whose params satisfy `matches`. The
    /// buffer of notifications seen during earlier requests is scanned first, so a
    /// notification that beat its request's response is not missed. Any other
    /// notification read meanwhile goes to `on_other` and is dropped; server
    /// requests get `-32601`.
    pub(crate) fn wait_notification(
        &mut self,
        method: &str,
        mut matches: impl FnMut(&Value) -> bool,
        mut on_other: impl FnMut(&str, &Value),
    ) -> Result<Value, ReqErr> {
        if let Some(pos) = self
            .notif_buf
            .iter()
            .position(|(m, p)| m == method && matches(p))
        {
            if let Some((_, params)) = self.notif_buf.remove(pos) {
                return Ok(params);
            }
        }
        loop {
            match self.next_frame()? {
                Frame::Notification { method: m, params } => {
                    if m == method && matches(&params) {
                        return Ok(params);
                    }
                    on_other(&m, &params);
                }
                Frame::ServerRequest { id: sid, .. } => self.reject_server_request(&sid),
                Frame::Response { .. } | Frame::Junk => {}
            }
        }
    }

    /// Reply `-32601` to a server-initiated request (mirrors the plugin's
    /// `handleServerRequest`), echoing its id verbatim. Best-effort — a write
    /// failure here is non-fatal.
    fn reject_server_request(&mut self, id: &Value) {
        let _ = self.send(&json!({
            "id": id,
            "error": { "code": -32601, "message": "Unsupported server request" }
        }));
    }

    /// The captured stderr lines joined by `\n`; `""` when empty. Never waits.
    pub(crate) fn stderr_tail(&self) -> String {
        self.stderr.tail()
    }

    /// Like [`stderr_tail`](Self::stderr_tail), but first waits up to 200 ms for the
    /// stderr pump to reach EOF. For paths where the process has likely died.
    pub(crate) fn stderr_tail_settled(&self) -> String {
        self.stderr.tail_settled(Duration::from_millis(200))
    }
}

/// Why [`AppServer::spawn`] could not start the child.
#[derive(Debug)]
pub enum SpawnError {
    /// The executable does not exist (`io::ErrorKind::NotFound`).
    NotFound(String),
    Other(String),
}

impl SpawnError {
    pub(crate) fn into_result(self) -> ImportResult {
        ImportResult::Failed(match self {
            SpawnError::NotFound(message) => TransferFailure::CodexNotFound {
                message,
                stderr_tail: String::new(),
            },
            SpawnError::Other(message) => TransferFailure::ProtocolError {
                message,
                stderr_tail: String::new(),
            },
        })
    }
}

impl AppServer<Box<dyn Write + Send>> {
    /// Spawn `codex app-server` in `cwd` with an explicit environment. Windows goes
    /// through `cmd.exe` (see [`codex_command`]), so the direct child is the shell
    /// and teardown kills the whole tree; on unix the child leads its own process
    /// group and teardown kills the group, so a wrapper's grandchild dies too.
    pub(crate) fn spawn(
        env: &CodexEnv,
        cwd: &str,
        cancel: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<Self, SpawnError> {
        let mut cmd = codex_command(&env.exe, &["app-server"]);
        cmd.current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        apply_codex_env(&mut cmd, env);
        Self::spawn_command(cmd, env, cancel, deadline, PathBuf::from("taskkill"))
    }

    /// Spawn a built `app-server` command (its env already applied). `taskkill` is
    /// the Windows tree killer the teardown runs.
    fn spawn_command(
        mut cmd: Command,
        env: &CodexEnv,
        cancel: Arc<AtomicBool>,
        deadline: Instant,
        taskkill: PathBuf,
    ) -> Result<Self, SpawnError> {
        crate::procs::hide_window(&mut cmd);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let mut child = cmd.spawn().map_err(|e| {
            let message = format!("failed to spawn {} app-server: {e}", env.exe);
            if e.kind() == std::io::ErrorKind::NotFound {
                SpawnError::NotFound(message)
            } else {
                SpawnError::Other(message)
            }
        })?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            teardown_child(child, Duration::ZERO, &taskkill);
            return Err(SpawnError::Other(
                "codex app-server pipes unavailable".to_string(),
            ));
        };

        let teardown: Teardown = Box::new(move |grace| teardown_child(child, grace, &taskkill));
        Ok(AppServer::from_streams(
            stdout,
            stderr,
            Box::new(stdin) as Box<dyn Write + Send>,
            cancel,
            deadline,
            Some(teardown),
        ))
    }
}

/// `PATH` when resolution produced one; `CODEX_HOME` only when the user set it
/// explicitly (otherwise Codex applies its own default and the pane agrees). Set on
/// the `Command`, so on Windows `cmd.exe` inherits them and the short-path program
/// resolves under them.
pub(crate) fn apply_codex_env(cmd: &mut Command, env: &CodexEnv) {
    if let Some(path) = &env.path {
        cmd.env("PATH", path);
    }
    if env.codex_home_source == CodexHomeSource::EnvVar {
        cmd.env("CODEX_HOME", &env.codex_home);
    }
}

/// Give `child` up to `grace` to exit on its own (stdin is already closed), then
/// force-kill it. Windows: the direct child is `cmd.exe`, so a bare kill would
/// orphan the real codex grandchild — kill the whole tree instead. Unix: kill the
/// child's process group even when the child itself already exited, so a lingering
/// grandchild dies too; then a direct kill as a backstop.
fn teardown_child(mut child: Child, grace: Duration, taskkill: &Path) {
    let until = Instant::now() + grace;
    let exited = loop {
        match child.try_wait() {
            Ok(Some(_)) => break true,
            Ok(None) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => break false,
        }
    };
    #[cfg(windows)]
    if !exited {
        kill_process_tree_windows(taskkill, child.id());
    }
    #[cfg(unix)]
    {
        let _ = (exited, taskkill);
        crate::platform::kill_group_kill(child.id());
        let _ = child.kill();
    }
    let _ = child.wait();
}

impl<W: Write> Drop for AppServer<W> {
    fn drop(&mut self) {
        // Closing stdin makes app-server see EOF and exit on its own.
        drop(self.stdin.take());
        if let Some(t) = self.teardown.take() {
            t(if self.aborted {
                Duration::ZERO
            } else {
                TEARDOWN_GRACE
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Process spawning helpers
// ---------------------------------------------------------------------------

/// Build a `codex …` command. On win32 the `codex` shim is a `.cmd`, so route
/// through `cmd.exe` (the reference plugin's `shell: true`; also keeps `cmd.exe` the
/// direct child so the teardown tree-kill targets it) using the 8.3 short path so a
/// space in the path can't split the launch line. The program and each arg are passed
/// as SEPARATE `Command` args — Rust applies correct Windows argv quoting, which
/// survives cmd.exe's parsing and the shim's `%*` forwarding. Hand-joining a `/C`
/// string and quoting it ourselves mangled multi-word args (the handoff prompt got
/// split into `Summarize` / `this` / … and Codex rejected the extra positionals).
/// On unix invoke the resolved binary directly.
pub use crate::agent_updates::version::cli_command as codex_command;

/// Kill an entire process tree on Windows (`taskkill /PID <pid> /T /F`), with the
/// `taskkill` the caller names.
#[cfg(windows)]
fn kill_process_tree_windows(taskkill: &Path, pid: u32) {
    let mut cmd = Command::new(taskkill);
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
    crate::procs::hide_window(&mut cmd);
    let _ = cmd.stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// Run a prepared command to completion under a wall-clock deadline, draining both
/// pipes on their own threads. Returns `(status_ok, stdout, stderr)`. A timeout
/// runs `taskkill` over the tree on Windows. Mirrors `dispatch.rs::run_claude_bounded`.
pub(crate) fn run_bounded(
    mut cmd: Command,
    timeout: Duration,
    taskkill: &Path,
) -> Result<(bool, Vec<u8>, Vec<u8>), String> {
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn codex: {e}"))?;
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = err_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child
            .try_wait()
            .map_err(|e| format!("wait on codex: {e}"))?
        {
            Some(status) => break status,
            None => {
                if Instant::now() >= deadline {
                    // On Windows the codex summary runs through `cmd.exe /C` (see
                    // `codex_command`), so `child` is the shell and the real `codex`
                    // is a grandchild — a bare `child.kill()` would kill `cmd.exe` and
                    // ORPHAN the codex tree. Tree-kill the whole `cmd.exe → codex …`
                    // tree with the same `taskkill /T /F` the `AppServer` teardown
                    // uses; on unix the direct child IS codex, so a plain kill (the
                    // child is a group leader) suffices. Reap either way.
                    #[cfg(windows)]
                    kill_process_tree_windows(taskkill, child.id());
                    #[cfg(not(windows))]
                    {
                        let _ = taskkill;
                        let _ = child.kill();
                    }
                    let _ = child.wait();
                    let _ = out_reader.join();
                    let _ = err_reader.join();
                    return Err(format!("codex timed out after {}s", timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok((status.success(), stdout, stderr))
}

// ---------------------------------------------------------------------------
// The production launcher
// ---------------------------------------------------------------------------

/// How long `<exe> --version` may take under [`ChildEnv::Exact`].
const EXACT_VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// Runs the real Codex. With [`ChildEnv::Inherit`] every spawn goes through
/// [`codex_command`] and the version comes from `version` (the host's cache); with
/// [`ChildEnv::Exact`] the vetted file runs directly, never through a shell the caller
/// names, and the version is `<exe> --version`, uncached. A vetted `.cmd` or `.bat` (an
/// npm-installed Codex) runs through std's own batch-file spawn, which starts the system
/// folder's `cmd.exe` and escapes every argument (refusing one with a line break).
pub struct SystemLauncher {
    /// The Windows tree killer the teardown runs.
    pub taskkill: PathBuf,
    /// The host's `codex --version` for `Inherit`.
    pub version: VersionProbe,
}

impl SystemLauncher {
    /// `codex <args>` for `exe`, its environment applied last.
    fn command(
        &self,
        exe: &VettedExe,
        env: &CodexEnv,
        home: &TransferHome,
        args: &[&str],
    ) -> Command {
        let mut cmd = match home.child_env {
            ChildEnv::Inherit => codex_command(&exe.path().to_string_lossy(), args),
            ChildEnv::Exact(_) => {
                let mut cmd = Command::new(exe.path());
                cmd.args(args);
                cmd
            }
        };
        home.child_env.apply(&mut cmd, env);
        cmd
    }
}

impl CodexLauncher for SystemLauncher {
    fn version(&self, exe: &VettedExe, env: &CodexEnv, home: &TransferHome) -> Option<String> {
        exe.recheck().ok()?;
        match home.child_env {
            ChildEnv::Inherit => (self.version)(&exe.path().to_string_lossy(), env.path.as_deref()),
            ChildEnv::Exact(_) => {
                let mut cmd = self.command(exe, env, home, &["--version"]);
                cmd.stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                crate::procs::hide_window(&mut cmd);
                let (ok, stdout, _) =
                    run_bounded(cmd, EXACT_VERSION_TIMEOUT, &self.taskkill).ok()?;
                if !ok {
                    return None;
                }
                parse_codex_version_output(&String::from_utf8_lossy(&stdout))
            }
        }
    }

    fn spawn_app_server(
        &self,
        exe: &VettedExe,
        env: &CodexEnv,
        home: &TransferHome,
        cwd: &str,
        cancel: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<AppServer<Box<dyn Write + Send>>, SpawnError> {
        exe.recheck().map_err(SpawnError::Other)?;
        let mut cmd = self.command(exe, env, home, &["app-server"]);
        cmd.current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        AppServer::spawn_command(cmd, env, cancel, deadline, self.taskkill.clone())
    }

    fn run_summary(
        &self,
        exe: &VettedExe,
        env: &CodexEnv,
        home: &TransferHome,
        cwd: &str,
        resume: Option<&str>,
    ) -> Result<HandoffSummary, String> {
        exe.recheck()?;
        let command = |args: &[&str]| self.command(exe, env, home, args);
        summarize_with(&home.scratch, cwd, resume, &command, &self.taskkill)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::transfer::{TransferPhase, EXTERNAL_AGENT_IMPORT_COMPLETED};

    // --- JSON-RPC framing classification round-trip -------------------------

    #[test]
    fn classify_response_success() {
        let v: Value = serde_json::from_str(r#"{"id":7,"result":{"ok":true}}"#).unwrap();
        assert_eq!(
            classify(&v),
            Frame::Response {
                id: 7,
                result: Some(json!({"ok": true})),
                error: None,
            }
        );
    }

    #[test]
    fn classify_response_error_carries_code() {
        let v: Value = serde_json::from_str(
            r#"{"id":9,"error":{"code":-32601,"message":"Method not found"}}"#,
        )
        .unwrap();
        assert_eq!(
            classify(&v),
            Frame::Response {
                id: 9,
                result: None,
                error: Some(RpcErrData {
                    code: -32601,
                    message: "Method not found".to_string(),
                }),
            }
        );
    }

    #[test]
    fn classify_notification_and_server_request() {
        let notif: Value = serde_json::from_str(
            r#"{"method":"externalAgentConfig/import/completed","params":{"x":1}}"#,
        )
        .unwrap();
        assert_eq!(
            classify(&notif),
            Frame::Notification {
                method: "externalAgentConfig/import/completed".to_string(),
                params: json!({"x": 1}),
            }
        );

        let server_req: Value =
            serde_json::from_str(r#"{"id":3,"method":"some/serverCall","params":{}}"#).unwrap();
        assert_eq!(
            classify(&server_req),
            Frame::ServerRequest {
                id: json!(3),
                method: "some/serverCall".to_string(),
            }
        );

        let junk: Value = serde_json::from_str(r#"{"hello":"world"}"#).unwrap();
        assert_eq!(classify(&junk), Frame::Junk);
    }

    #[test]
    fn classify_string_id_server_request() {
        let v = json!({"id": "srv-1", "method": "item/approval", "params": {}});
        assert_eq!(
            classify(&v),
            Frame::ServerRequest {
                id: json!("srv-1"),
                method: "item/approval".to_string(),
            }
        );
    }

    #[test]
    fn classify_response_with_string_id_is_junk() {
        let v = json!({"id": "7", "result": {"ok": true}});
        assert_eq!(classify(&v), Frame::Junk);
    }

    #[test]
    fn classify_null_id_is_a_notification() {
        let v = json!({"id": null, "method": "some/event", "params": {"a": 1}});
        assert_eq!(
            classify(&v),
            Frame::Notification {
                method: "some/event".to_string(),
                params: json!({"a": 1}),
            }
        );
        // Missing params default to null; a bare null id with no method is junk.
        assert_eq!(
            classify(&json!({"id": null, "method": "x"})),
            Frame::Notification {
                method: "x".to_string(),
                params: Value::Null,
            }
        );
        assert_eq!(classify(&json!({"id": null})), Frame::Junk);
    }

    // --- Stderr ring --------------------------------------------------------

    #[test]
    fn stderr_ring_keeps_newest_lines() {
        let ring = StderrRing::new();
        for i in 1..=250 {
            ring.push(&format!("line {i}"));
        }
        let tail = ring.tail();
        let lines: Vec<&str> = tail.split('\n').collect();
        assert_eq!(lines.len(), STDERR_RING_MAX_LINES);
        assert_eq!(lines[0], "line 51");
        assert_eq!(*lines.last().unwrap(), "line 250");
    }

    #[test]
    fn stderr_ring_caps_total_bytes() {
        let ring = StderrRing::new();
        for i in 0..40 {
            let mut line = format!("{i:04}-");
            line.push_str(&"x".repeat(1024 - line.len()));
            ring.push(&line);
        }
        let g = ring.lock();
        assert!(g.bytes <= STDERR_RING_MAX_BYTES, "bytes = {}", g.bytes);
        assert_eq!(g.bytes, g.lines.iter().map(String::len).sum::<usize>());
        assert!(g.lines.back().unwrap().starts_with("0039-"), "newest kept");
        assert!(
            !g.lines.iter().any(|l| l.starts_with("0000-")),
            "oldest dropped"
        );
    }

    #[test]
    fn stderr_ring_truncates_a_long_line() {
        let ring = StderrRing::new();
        // 3-byte chars, so a naive byte cut at the cap would split one.
        let long = "\u{20AC}".repeat(5 * 1024 / 3 + 1);
        assert!(long.len() >= 5 * 1024);
        ring.push(&long);
        let tail = ring.tail();
        assert!(tail.len() <= STDERR_LINE_MAX_BYTES, "len = {}", tail.len());
        assert!(tail.len() > STDERR_LINE_MAX_BYTES - 3);
        assert!(tail.chars().all(|c| c == '\u{20AC}'));
        assert!(long.starts_with(&tail));
    }

    #[test]
    fn stderr_pump_survives_invalid_utf8() {
        let ring = StderrRing::new();
        pump_stderr(
            std::io::Cursor::new(b"ok\n\xff\xfe\nnext\r\n\n".to_vec()),
            ring.clone(),
        );
        assert!(ring.done.load(Ordering::Acquire), "EOF marks the ring done");
        let tail = ring.tail();
        let lines: Vec<&str> = tail.split('\n').collect();
        assert_eq!(lines.first(), Some(&"ok"));
        assert_eq!(lines.last(), Some(&"next"), "CRLF trimmed, empty skipped");
        assert_eq!(lines.len(), 3, "the invalid line is kept lossily: {tail:?}");
    }

    // --- Stream-generic app-server client over the in-process fake ----------

    use crate::transfer::fake_app_server::{ChannelWriter, FakeHandle, FakeServer, Reply, Script};

    /// Build a client over a fake, with a fresh cancel flag.
    pub(crate) fn client_over(
        f: FakeServer,
        deadline: Duration,
    ) -> (AppServer<ChannelWriter>, FakeHandle, Arc<AtomicBool>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let handle = f.handle;
        let teardown = Some(handle.teardown());
        let server = AppServer::from_streams(
            f.reader,
            f.stderr,
            f.writer,
            cancel.clone(),
            Instant::now() + deadline,
            teardown,
        );
        (server, handle, cancel)
    }

    /// A thin import over the generic client: handshake, one import request, then
    /// the completion carrying our `importId`. Aborts on timeout or cancel, like
    /// the real import. Returns the first success target, or the failing phase.
    fn thin_import<W: Write>(server: &mut AppServer<W>) -> Result<String, (TransferPhase, ReqErr)> {
        fn fail<W: Write>(
            server: &mut AppServer<W>,
            phase: TransferPhase,
            err: ReqErr,
        ) -> (TransferPhase, ReqErr) {
            if matches!(err, ReqErr::TimedOut | ReqErr::Cancelled) {
                server.abort();
            }
            (phase, err)
        }
        if let Err(e) = server.handshake() {
            return Err(fail(server, TransferPhase::Initialize, e));
        }
        let resp = match server.request("externalAgentConfig/import", json!({})) {
            Ok(v) => v,
            Err(e) => return Err(fail(server, TransferPhase::Import, e)),
        };
        let import_id = resp.get("importId").cloned();
        let done = match server.wait_notification(
            EXTERNAL_AGENT_IMPORT_COMPLETED,
            |p| p.get("importId") == import_id.as_ref(),
            |_, _| {},
        ) {
            Ok(v) => v,
            Err(e) => return Err(fail(server, TransferPhase::Completion, e)),
        };
        Ok(done["itemTypeResults"][0]["successes"][0]["target"]
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    fn assert_times_out_in(script: Script, phase: TransferPhase) {
        let (mut server, handle, _cancel) =
            client_over(FakeServer::scripted(script), Duration::from_millis(300));
        let start = Instant::now();
        let res = thin_import(&mut server);
        let elapsed = start.elapsed();
        match res {
            Err((p, ReqErr::TimedOut)) => assert_eq!(p, phase),
            other => panic!("expected a timeout in {phase:?}, got {other:?}"),
        }
        assert!(elapsed < Duration::from_millis(1500), "took {elapsed:?}");
        drop(server);
        assert_eq!(
            handle.teardown_grace(),
            Some(Duration::ZERO),
            "a timeout kills immediately"
        );
    }

    #[test]
    fn thin_harness_deadline_in_initialize_is_timeout_initialize() {
        let mut script = Script::default_success("imp-1", "thread-a");
        script.initialize = Reply::Silent;
        assert_times_out_in(script, TransferPhase::Initialize);
    }

    #[test]
    fn thin_harness_deadline_in_import_is_timeout_import() {
        let mut script = Script::default_success("imp-1", "thread-a");
        script.import = Reply::Silent;
        assert_times_out_in(script, TransferPhase::Import);
    }

    #[test]
    fn thin_harness_deadline_in_completion_is_timeout_completion() {
        let mut script = Script::default_success("imp-1", "thread-a");
        script.after_import_response.clear();
        assert_times_out_in(script, TransferPhase::Completion);
    }

    #[test]
    fn thin_harness_completion_before_response_and_for_other_ids() {
        let mut script = Script::default_success("imp-1", "thread-a");
        let completed = script.after_import_response.remove(0);
        script.before_import_response = vec![
            (
                EXTERNAL_AGENT_IMPORT_COMPLETED.to_string(),
                json!({
                    "importId": "imp-other",
                    "itemTypeResults": [{
                        "itemType": "SESSIONS",
                        "successes": [{"target": "thread-other"}],
                        "failures": []
                    }]
                }),
            ),
            completed,
        ];
        let (mut server, _handle, _cancel) =
            client_over(FakeServer::scripted(script), Duration::from_secs(10));
        assert_eq!(thin_import(&mut server).unwrap(), "thread-a");
    }

    #[test]
    fn thin_harness_string_id_server_request_gets_a_32601_reply() {
        let f = FakeServer::new(|msg, out| {
            let id = msg.get("id").cloned().unwrap_or(Value::Null);
            match msg.get("method").and_then(Value::as_str) {
                Some("initialize") => out.respond(&id, json!({})),
                Some("externalAgentConfig/import") => {
                    out.server_request(json!("srv-1"), "item/approval");
                    out.respond(&id, json!({"importId": "imp-1"}));
                    out.notify(
                        EXTERNAL_AGENT_IMPORT_COMPLETED,
                        json!({
                            "importId": "imp-1",
                            "itemTypeResults": [{
                                "itemType": "SESSIONS",
                                "successes": [{"target": "thread-a"}],
                                "failures": []
                            }]
                        }),
                    );
                }
                _ => {}
            }
        });
        let (mut server, handle, _cancel) = client_over(f, Duration::from_secs(10));
        assert_eq!(thin_import(&mut server).unwrap(), "thread-a");
        // The fake records lines on its own thread; wait for the reply to land.
        let until = Instant::now() + Duration::from_secs(2);
        while !handle
            .received()
            .iter()
            .any(|v| v.get("id") == Some(&json!("srv-1")))
            && Instant::now() < until
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        let received = handle.received();
        let methods: Vec<&str> = received
            .iter()
            .filter_map(|v| v.get("method").and_then(Value::as_str))
            .collect();
        assert_eq!(
            methods,
            ["initialize", "initialized", "externalAgentConfig/import"]
        );
        let reply = received
            .iter()
            .find(|v| v.get("id") == Some(&json!("srv-1")))
            .expect("a reply to the string-id server request");
        assert_eq!(reply["error"]["code"], json!(-32601));
        assert!(reply.get("method").is_none());
        drop(server);
        assert_eq!(handle.teardown_grace(), Some(TEARDOWN_GRACE));
    }

    #[test]
    fn thin_harness_cancel_while_waiting_returns_cancelled_and_tears_down() {
        let mut script = Script::default_success("imp-1", "thread-a");
        script.after_import_response.clear();
        let (mut server, handle, cancel) =
            client_over(FakeServer::scripted(script), Duration::from_secs(10));
        let flag = cancel.clone();
        let setter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            flag.store(true, Ordering::Release);
        });
        let start = Instant::now();
        let res = thin_import(&mut server);
        let elapsed = start.elapsed();
        setter.join().unwrap();
        assert!(
            matches!(res, Err((TransferPhase::Completion, ReqErr::Cancelled))),
            "got {res:?}"
        );
        assert!(elapsed < Duration::from_secs(1), "took {elapsed:?}");
        drop(server);
        assert_eq!(handle.teardown_grace(), Some(Duration::ZERO));
    }

    #[test]
    fn thin_harness_rpc_error_keeps_code_and_live_stderr() {
        let mut script = Script::default_success("imp-1", "thread-a");
        script.import = Reply::Error(-32000, "boom");
        script.stderr_at_start = Some("boom: bad auth".to_string());
        let (mut server, _handle, _cancel) =
            client_over(FakeServer::scripted(script), Duration::from_secs(10));
        match thin_import(&mut server) {
            Err((TransferPhase::Import, ReqErr::Rpc { code, message })) => {
                assert_eq!(code, -32000);
                assert_eq!(message, "boom");
            }
            other => panic!("expected an rpc error on import, got {other:?}"),
        }
        // The fake is still open: the tail is captured while it is alive.
        let until = Instant::now() + Duration::from_secs(2);
        while server.stderr_tail().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(server.stderr_tail(), "boom: bad auth");
    }

    #[test]
    fn closed_stdout_is_closed_and_the_settled_tail_has_the_last_words() {
        let mut server = AppServer::from_streams(
            std::io::Cursor::new(Vec::new()),
            std::io::Cursor::new(b"crash: x\n".to_vec()),
            std::io::sink(),
            Arc::new(AtomicBool::new(false)),
            Instant::now() + Duration::from_secs(5),
            None,
        );
        assert!(matches!(server.handshake(), Err(ReqErr::Closed)));
        assert_eq!(server.stderr_tail_settled(), "crash: x");
    }

    fn launcher() -> SystemLauncher {
        SystemLauncher {
            taskkill: PathBuf::from("taskkill"),
            version: Arc::new(|_: &str, _: Option<&str>| Some("9.9.9".to_string())),
        }
    }

    fn launcher_home(child_env: ChildEnv) -> TransferHome {
        TransferHome::new(
            PathBuf::from("r"),
            PathBuf::from("p"),
            None,
            PathBuf::from("s"),
            child_env,
        )
    }

    fn launcher_env() -> CodexEnv {
        CodexEnv {
            exe: "codex".into(),
            exe_source: crate::transfer::codex_env::ExeSource::BareName,
            path: Some("/resolved/bin".into()),
            codex_home: PathBuf::from("/h/.codex"),
            codex_home_source: CodexHomeSource::EnvVar,
            version: None,
        }
    }

    #[test]
    fn an_inheriting_launcher_runs_codex_as_the_app_always_did() {
        let exe = VettedExe::host_trusted(PathBuf::from("codex"));
        let home = launcher_home(ChildEnv::Inherit);
        let env = launcher_env();
        let got = launcher().command(&exe, &env, &home, &["app-server"]);
        let mut want = codex_command("codex", &["app-server"]);
        apply_codex_env(&mut want, &env);
        assert_eq!(got.get_program(), want.get_program());
        assert_eq!(
            got.get_args().collect::<Vec<_>>(),
            want.get_args().collect::<Vec<_>>()
        );
        assert_eq!(
            got.get_envs().collect::<Vec<_>>(),
            want.get_envs().collect::<Vec<_>>()
        );
        // The version is the host's probe.
        assert_eq!(
            launcher().version(&exe, &env, &home),
            Some("9.9.9".to_string())
        );
    }

    /// An executable that changed after its vet is never run: each would write a marker.
    #[cfg(unix)]
    #[test]
    fn a_launcher_runs_nothing_once_the_executable_changed() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("codex");
        crate::hooks::claude::write_executable(&exe, "#!/bin/sh\necho x > \"$0.ran\"\n");
        let changed = VettedExe::host_trusted(exe).with_recheck(Arc::new(|| {
            Err("codex changed after it was checked".into())
        }));
        let env = launcher_env();
        let cwd = tmp.path().to_string_lossy().into_owned();
        for child_env in [ChildEnv::Inherit, ChildEnv::Exact(Vec::new())] {
            let mut home = launcher_home(child_env);
            home.scratch = tmp.path().join("scratch");
            assert_eq!(launcher().version(&changed, &env, &home), None);
            let spawned = launcher().spawn_app_server(
                &changed,
                &env,
                &home,
                &cwd,
                Arc::new(AtomicBool::new(false)),
                Instant::now() + Duration::from_secs(5),
            );
            match spawned.err() {
                Some(SpawnError::Other(why)) => {
                    assert_eq!(why, "codex changed after it was checked");
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(
                launcher()
                    .run_summary(&changed, &env, &home, &cwd, None)
                    .err()
                    .as_deref(),
                Some("codex changed after it was checked")
            );
        }
        assert!(!tmp.path().join("codex.ran").exists());
    }

    #[test]
    fn an_exact_launcher_runs_the_vetted_file_directly_with_only_its_env() {
        let exe = VettedExe::host_trusted(PathBuf::from("/sb/bin/codex.exe"));
        let home = launcher_home(ChildEnv::Exact(vec![(
            "HOME".to_string(),
            std::ffi::OsString::from("/sb/user"),
        )]));
        let cmd = launcher().command(&exe, &launcher_env(), &home, &["app-server"]);
        assert_eq!(cmd.get_program(), std::ffi::OsStr::new("/sb/bin/codex.exe"));
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            vec![std::ffi::OsStr::new("app-server")]
        );
        let envs: Vec<_> = cmd.get_envs().collect();
        assert_eq!(
            envs,
            vec![(
                std::ffi::OsStr::new("HOME"),
                Some(std::ffi::OsStr::new("/sb/user"))
            )]
        );
    }

    /// An npm-installed Codex (a `.cmd` shim) under an exact env is still its own program,
    /// never a shell the launcher names: std's batch-file spawn runs it.
    #[test]
    fn an_exact_launcher_runs_a_cmd_codex_as_its_own_program() {
        let exe = VettedExe::host_trusted(PathBuf::from(r"D:\tools\npm\codex.cmd"));
        let home = launcher_home(ChildEnv::Exact(Vec::new()));
        let cmd = launcher().command(&exe, &launcher_env(), &home, &["--version"]);
        assert_eq!(
            cmd.get_program(),
            std::ffi::OsStr::new(r"D:\tools\npm\codex.cmd")
        );
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            vec![std::ffi::OsStr::new("--version")]
        );
        assert_eq!(cmd.get_envs().count(), 0);
    }
}
