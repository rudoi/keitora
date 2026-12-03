# Refine 2: is the cycle-1 design implementable?

A read-only check of "Refine cycle 1: binding revisions" and `refine-1.md` against `gpui-poc@f9e9028c`
and the fork checkout `D:/repos/keitora-herdr@068a218` (the pinned commit). `fork:` marks fork paths.
Nothing was built or run. Verdict: **implementable, with 6 binding fixes (F1–F6) and 7 smaller
clarifications (C1–C7).** API proposals are in §4.
## 1. Fork facts (exact)

| Fact | Value | Source |
|---|---|---|
| Config file | `HERDR_CONFIG_PATH`, which ManagedHome sets to `<home>\config\keitora-herdr\config.toml` | `managed.rs:122-127` |
| Session dir | `XDG_CONFIG_HOME\keitora-herdr\`, which is `<home>\config\keitora-herdr\` (`HERDR_SESSION` is stripped, so never `sessions\<name>`) | `fork:src/session.rs:159-169`, `fork:src/config/io.rs:31-36`, `herdr.rs:151-156` |
| Session files | `session.json` (the only file restore reads; missing means no restore), `session-history.json`, `session-snapshots\` | `fork:src/persist/io.rs:11-16,94-104`, `fork:src/persist/writer.rs:82` |
| Restore switch | none: `AppPolicy::PRODUCTION.restore_session = true` is hard-coded | `fork:src/app/mod.rs:81-82,404` |
| Agent resume | `[session] resume_agents_on_restore = false` (it defaults to true) | `fork:src/config/model.rs:269-283` |
| Shell | `[terminal] default_shell = '<abs>'`. portable-pty checks it with `Path::exists`; no args | `fork:src/config/model.rs:256-260`, `fork:src/pane.rs:1904-1909,2177-2190` |
| Create | `workspace create --cwd <p> [--label L] [--focus\|--no-focus] [--env K=V]…` → `result.root_pane{workspace_id,pane_id,terminal_id,cwd}`, **no pid** | `fork:src/cli/workspace.rs:42-103`, `herdr.rs:690-695`, `fork:src/api/schema/panes.rs:449` |
| Type into a pane | `pane run <pane_id> <text…>` sends `args[1..].join(" ")` plus Enter as raw text | `fork:src/cli/pane.rs:1040-1053` |
| Stop | `server stop` (no args): connects to `HERDR_SOCKET_PATH`, sends `server.stop`, waits for both sockets to go away | `fork:src/cli/server.rs:33-49`, `fork:src/session.rs:175-183,245-254` |
| Pipes | `\\.\pipe\` + the socket path text; client = `<stem>-client.sock` in the same folder | `isolated/rules.rs:74-84` |
| Pane env order | strip agent vars → `--env` → `HERDR_ENV` → `HERDR_SOCKET_PATH`, PATH prepend of the server's folder, `HERDR_BIN_PATH` → `KEITORA_PANE_XDG_*` → `XDG_*` | `fork:src/pane.rs:187-205`, `fork:src/integration/env.rs:37-57` |
## 2. Binding fixes (the revisions won't work as written)

**F1. Orphan rule: "`SandboxServer` implements `SessionHost` in the app" can't compile.** The trait
(backend-real) and the type (terminal) are both foreign to the app. **Fix:** the app defines a local
newtype `struct SandboxHost(Arc<SandboxServer>)` in `gpui/app/src/focus/sandbox.rs`, which implements
`SessionHost`.

**F2. "Type-level: built only from a sandbox's checked home" can't cross crates.** The terminal
crate can't name `Sandbox`, and any type in a shared crate (core or model) can be built by anyone.
**Fix:** `SandboxHome::new` (terminal crate) re-checks at runtime: `root\keitora-gpui-sandbox.toml`
is a file; home = `root\herdr` exactly; `IsolatedTarget::new` passes (it refuses `.keitora`, `.herdr`
and `KEITORA_HOME`, `target.rs:28-61`); the bin folder and the home don't overlap (copy of
`managed.rs:107-118`); both pipe names are ≤ 240 characters and unlike the live ones. `MARKER` is
duplicated in the terminal crate, and an app-crate test asserts it equals backend-real's.
**Also:** `Launch` (`backend-real/src/launch.rs:25-29`) gains `pub sandbox: Option<Sandbox>`, set at
`:70-73`. Today `choose` drops the Sandbox, so the app has no root to build from.

**F3. Reusing isolated `pre_checks` wholesale refuses every real run.** `guards.rs:400-405` refuses
when *any* process runs the binary, and the preview's managed server or another lane runs the same
bundled or pinned build. **Fix:** the pre-start check is only that `pipe_probe` (`WaitNamedPipeW`, never
open) is `Absent` for both the api and client pipes. Otherwise it answers `Unavailable("a server
already runs in this sandbox")`. No image scan, no adopt, no stop.

**F4. Ownership by "pipe PID = the handle's" needs a no-handoff check.** managed accepts a
detached-daemon handoff (`managed.rs:367-368`), and a handed-off server sits outside the Job.
**Fix, after spawn:** mirror `verify_start` (`guards.rs:608-645`) without the live and evidence parts:
both markers name the child's pid, status `socket` equals our api path, and
`capabilities.detached_server_daemon == Some(false)`. **Fix, per call:** `check_ours()` requires
`try_wait() == None`, `pipe_server_pid(api) == child.pid()` (`isolated/win.rs:43`), that pid in
`job_pids()` (`isolated/mod.rs:249`; this replaces `IsProcessInJob`, no new Win32 call), and the
process image equal to the bin. Any `None`/`Err` refuses before a process is built. `SessionHost`
has **no `instance_ok()`**: the check runs inside every mutating call, so a caller can't skip it.

**F5. `pane run <pane> <abs>` is typed text, so a path with spaces breaks it.** `%TEMP%` sits under
the profile and `pane run` joins its args with spaces. **Fix:** type `"<abs>"`, quoted. Refuse a path
that isn't `X:\…` under `<sandbox>\bin`, or that contains `" % ^ & | < > ! ( )` or a control character.
The allowlist shape is `["pane","run",<owned pane>,<quoted abs>]`.

**F6. "`SessionPaneSource` sends `Ready` on the first Snapshot" is impossible.** A source never sees
the stream (`source/mod.rs:9-12`). **Fix:** queue `PaneEvent::Ready` in the handle's channel before
returning it, with `Readiness::Reported`. This is safe because the stream holds input until its first
Snapshot (`focus/pane.rs:931`). Nothing is typed.
## 3. Clarifications (underspecified; resolve this way)

**C1. Write the config on every start; never keep an old one.** `ManagedHome::write_config` keeps an
existing file (`managed.rs:171-180`), so a stale one would undo B1. After writing, delete the three
session paths (NotFound is fine). Deleting `session.json` is what actually stops a restore; the key
only stops agent resume. The config (`signoff.md` notes cmd without `/d` still runs a user's
`HKCU\…\Command Processor\AutoRun`):
```toml
onboarding = false
[update]
version_check = false
manifest_check = false
[terminal]
default_shell = 'C:\Windows\System32\cmd.exe'   # built from %SystemRoot%, TOML literal string
[session]
resume_agents_on_restore = false
```

**C2. The server's env and the pane's env are different lists.** **Server:** ManagedHome-style env,
plus `shell_env()` (`KEITORA_HOME`, `KEITORA_CONFIG_HOME`) as a second line of defence, plus the
carriers `KEITORA_PANE_XDG_CONFIG_HOME=<sb>\user\.config` and `…_STATE_HOME=<sb>\user\.local\state`
(the fork reads carriers on the server, not through `--env`). **`--env`:** exactly `KEITORA_HOME`,
`KEITORA_CONFIG_HOME` (equal to `shell_env()`) and `PATH=<sb>\bin;%SystemRoot%\System32;%SystemRoot%`.
**Refused in `--env`:** every `HERDR_*` (`HERDR_BIN_PATH` too; the fork sets it), `KEITORA_PERF_*`,
`KEITORA_PANE_XDG_*` and `XDG_*`. This supersedes "no `HERDR_*` but `HERDR_BIN_PATH`".

**C3. The fake agent must exist.** `Sandbox::build` (`sandbox.rs:175-190`) writes
`bin\keitora-fake-agent.cmd`: it prints `KEITORA_HOME=%KEITORA_HOME%`, then loops `set /p l=` /
`echo echo:%l%`. `Sandbox::fake_agent()` returns it; when it's missing, launch refuses with "rebuild
the sandbox". In this slice, launch ignores the lane's CLI kind.

**C4. Who starts the server, and when.** backend-real calls `host.start()` as the **first job on a
second worker** (`Worker::spawn("keitora-real-sessions")`, `real.rs:287`), then runs resume; the app
runs no boot thread. The app builds the host only after `shell::startup` (`main.rs:287`), so a second
launch hands off and exits before anything spawns. With `opts.backend == Real`, skip `managed` and
`managed_boot` (`main.rs:228-235`), and set `UpdateQuit.server` (`:439`) to `NoManagedServer`.

**C5. CLI.** The sandbox may come from `KEITORA_GPUI_SANDBOX`, so `cli.rs` can't see "sandbox".
`real_backend_rules` (`cli.rs:1036-1037`) allows `real × {mock, managed}`; it refuses
`managed && live_home`, and isolated-patched. `main.rs` exits 2 on managed with `Launch.sandbox ==
None`. Test that real+managed never calls `focus::managed::home_for`.

**C6. The flag store holds no pane ids.** A new server always starts empty (C1), so pane ids never
carry over. Launch sets `live`, clears `terminated`; terminate clears `live`, sets `terminated`;
stop-all clears `live`; `daemon_shutdown` and app exit keep both. Resume (and `daemon_restart`)
relaunches every `live && !terminated` entry once `start()` returns. Writes are atomic (temp, then
rename). Restarting a terminated lane answers `BackendError::Invalid`, as the mock does
(`mock.rs:1152-1157`).

**C7. Where the overlay plugs in, and the lane parse.** The overlay implements core's
`SessionSource` (`keitora-core/src/projects/mod.rs:33-46`) in place of `HookRows` at `real.rs:609-617`
(overview) and `:620-631` (`worktrees`; terminated flows through `worktree_views`,
`worktrees.rs:75-88`). `sessions_list` (`real.rs:705-713`, via `hook_sessions` `:409`) applies it
**even when the DB is missing**: core calls `sessions()` only once a DB opens (`overview.rs:59-63`).
While connected, every row gets `stale=false` (`stale_iff_no_server`, `contract.rs:233-245`); `pid`
stays `None`, since herdr reports none. `SessionSource` is keyed by **resolved** name, so `session_*`
refuses a resolved name two registry keys share (M7). A lane is `"<key>/<wt>"` (`store.rs:577-583`):
parse it with `rsplit_once('/')`, since worktree names can't contain `/` (`model/src/dialogs.rs:86`).
## 4. Proposed API

**Terminal crate: `gpui/terminal/src/sandbox_server.rs`**
```rust
pub const SANDBOX_MARKER: &str = "keitora-gpui-sandbox.toml";
pub fn sandbox_config(cmd_exe: &Path) -> String;                       // C1
pub enum SandboxError { Refused(String), AlreadyRunning, NotOurs(String), Down(String),
                        Isolation(IsolationError), Herdr(HerdrError) }
pub struct SandboxHome { env: HerdrEnv, sockets: SocketPaths, root: PathBuf, agent_bin: PathBuf }
impl SandboxHome {
    pub fn new(bin: PathBuf, sandbox_root: &Path, shell_env: &[(&str, OsString)],
               vars: &[(OsString, OsString)]) -> Result<Self, SandboxError>;     // F2, C2
    pub fn config_path(&self) -> PathBuf; pub fn session_paths(&self) -> [PathBuf; 3]; /* sockets, agent_bin */ }
pub enum SandboxCall<'a> { Status, List, Close { pane: &'a str }, /* own allowlist (m6) */ Create { cwd: &'a str, env: Vec<(&'a str, &'a str)> }, Run { pane: &'a str, typed: &'a str } }
pub fn classify_sandbox<'a>(args: &[&'a str]) -> Result<SandboxCall<'a>, HerdrError>;
pub trait SandboxOps: Send + Sync {                    // RealSandboxOps wraps isolated::RealOs
    fn pipe_probe(&self, name: &str) -> PipeProbe; fn pipe_server_pid(&self, name: &str) -> Option<u32>;
    fn process(&self, pid: u32) -> Option<ProcessFacts>; fn read_file(&self, p: &Path) -> io::Result<String>;
    fn write_file(&self, p: &Path, text: &str) -> io::Result<()>;
    fn remove(&self, p: &Path) -> io::Result<()>;      // file or dir; NotFound = Ok
    fn spawn_in_job(&self, cmd: Command, log_dir: &Path) -> Result<Box<dyn ServerProcess>, IsolationError>;
    fn run(&self, env: &HerdrEnv, args: &[String], deadline: Duration) -> Result<RawOutput, HerdrError>;
}
pub struct SandboxServer { home: SandboxHome, ops: Arc<dyn SandboxOps>, owned: OwnedPanes,
                           running: Mutex<Option<Box<dyn ServerProcess>>> }
impl SandboxServer {
    pub fn new(home: SandboxHome, ops: Arc<dyn SandboxOps>) -> Self;
    pub fn start(&self) -> Result<u32, SandboxError>;  // F3, C1, Job spawn, F4 verify
    pub fn stop(&self) -> Result<(), SandboxError>;    // check_ours, `server stop` ≤3 s, terminate_job, job empty
    pub fn status(&self) -> Result<ServerStatus, SandboxError>; pub fn list(&self) -> Result<Vec<PaneInfo>, SandboxError>;
    pub fn create(&self, cwd: &Path, env: &[(String, OsString)]) -> Result<PaneInfo, SandboxError>;
    pub fn run_agent(&self, pane_id: &str, exe: &Path) -> Result<(), SandboxError>;   // F5
    pub fn close(&self, pane_id: &str) -> Result<(), SandboxError>;
    pub fn stream_port(&self) -> Arc<dyn StreamPort>;  // OwnedPort(PipePort(client), owned)
    pub fn exit_signal(&self) -> Result<async_channel::Receiver<Option<i32>>, SandboxError>;
    fn check_ours(&self) -> Result<u32, SandboxError>; // F4
}
```
`allow.rs` gains `pub(crate) fn admit_pair(&self, pane, terminal)` beside `admit` (`:214-228`). Each
call builds its `Command` with `HerdrEnv::apply` + `configure_command`, never `HerdrEnv::command`
(that one runs `check_argv`, `herdr.rs:258-275`).

**backend-real: `src/sessions/{host,flags,map,overlay}.rs`**
```rust
pub struct HostPane { pub pane_id: String, pub terminal_id: String }   pub struct HostStatus { pub running: bool, pub pid: Option<u32>, pub version: Option<String> }
pub enum HostError { Refused(String), Down(String), Failed(String) }   // Unavailable/Unavailable/Failed
pub trait SessionHost: Send + Sync {
    fn start(&self) -> Result<HostStatus, HostError>; fn status(&self) -> Result<HostStatus, HostError>;
    fn create(&self, cwd: &Path, env: &[(String, OsString)]) -> Result<HostPane, HostError>;
    fn run_agent(&self, pane: &HostPane, exe: &Path) -> Result<(), HostError>;
    fn close(&self, pane: &HostPane) -> Result<(), HostError>; fn list(&self) -> Result<Vec<HostPane>, HostError>;
    fn stop(&self) -> Result<(), HostError>;
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)] pub struct Flag { pub live: bool, pub terminated: bool }
#[derive(Default, Serialize, Deserialize)] pub struct SessionFlags { pub version: u32, pub entries: Vec<FlagEntry /* {key, worktree, flag} */> }
impl SessionFlags { pub fn get(&self, key: &str, wt: &str) -> Flag;
    pub fn set(&mut self, key: &str, wt: &str, f: Flag); pub fn to_resume(&self) -> Vec<(String, String)>; }
pub struct FlagStore { path: PathBuf }                                 // <sandbox>\herdr\sessions.json
impl FlagStore { pub fn at(herdr_home: &Path) -> Self; pub fn load(&self) -> Result<SessionFlags, String>;
    pub fn update(&self, f: impl FnOnce(&mut SessionFlags)) -> Result<SessionFlags, String>; }
pub struct Binding { pub pane_id: String, pub terminal_id: String, pub gen: u64, pub cwd: PathBuf }
#[derive(Clone, Default)] pub struct SessionMap(Arc<Mutex<MapInner>>);   // (registry key, worktree)
impl SessionMap { pub fn get(&self, key: &str, wt: &str) -> Option<Binding>; pub fn pending(&self, key: &str, wt: &str) -> bool;
    pub fn subscribe(&self) -> futures::channel::mpsc::UnboundedReceiver<(String, String)>; }
impl Sandbox { pub fn herdr_home(&self) -> PathBuf; pub fn fake_agent(&self) -> PathBuf; }
impl RealBackend {                                                     // `new` unchanged for tests
    pub fn with_sessions(home: Home, opener: Arc<dyn Opener>, host: Arc<dyn SessionHost>) -> RealBackend;
    pub fn session_map(&self) -> Option<SessionMap>; }
```
- `Home::sandbox` (`real.rs:83-97`) gains `sessions: Option<SessionPaths { herdr_home, agent, bin }>`;
  `with_sessions` drops the host when it is `None`, so live and unsandboxed homes keep
  `no_private_server` (`real.rs:801-808`). `daemon_shutdown`: new trait method; only two impls
  (`mock.rs:3455`, `real.rs:601`).
- The contract needs **no `Subject` change**. `real` (`real_tests.rs:11-14`) attaches a test
  `FakeHost` when `world.server`. New contracts (state, stale, gen, terminated; never pid):
  `launch_terminate_restart_follow_the_mock`, `stop_all_takes_every_session_offline`,
  `daemon_shutdown_then_restart`.

**App: `gpui/app/src/focus/session_source.rs`**
```rust
pub struct SessionPaneSource { map: SessionMap, port: Arc<dyn StreamPort>,
                               attached: Mutex<HashMap<String, u64>>, wait: Duration /* 15 s */ }
impl SessionPaneSource { pub fn new(map: SessionMap, port: Arc<dyn StreamPort>) -> Self; }
// open: binding with gen > attached[lane] now; if pending(), await subscribe() ≤ wait; else
//   Err(Create("no session: launch it")) → PaneHandle(Ready queued (F6), StreamTarget{port,
//   PaneId(terminal_id)}, Readiness::Reported).with_cwd(cwd). close/restart: detach only.
```
**Wiring.**
- `Terminals::Isolated { source: SessionPaneSource, server: IsolatedHandle(SandboxRun) }`, where
  `SandboxRun: IsolatedRun` wraps `exit_signal`.
- `TerminalSource` gains `fn session_backed(&self) -> bool { false }`; when true, `pane.rs:823` emits a
  new `PaneRequest::Restart { fresh }`, then `relaunch`es; `focus/mod.rs:1178` routes it to
  `lane_action(.., PendingAction::Restart { fresh })` (`rail.rs:1068-1070`). Mock/Scratch unchanged.
- m1: `live_homes()` (`main.rs:203-209`) also adds the default `Local { dir, legacy }`, resolved
  with `KEITORA_GPUI_DATA_DIR` hidden.

**Line drift in refine-1:** the managed boot is `main.rs:228-235`, `choose` is `:262`, the terminated
close is `pane.rs:862`; every other citation still matches.
