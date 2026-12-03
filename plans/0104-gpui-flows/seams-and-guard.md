# 0104 seams and guard: the shared design

Binding design after refine cycles 1 and 2 (`proposal.md`). Read with `transfer.md`, `drive.md` and
`agent-updates.md`; this file owns every type and rule two or more of them use. Nothing here is
superseded text. Paths are repo-relative. "0103:" marks a path that exists only on the unmerged branch
`llm/andrew/keitora/0103-gpui-real-terminals` (called #103); everything else exists at HEAD.

**Boundary in one line.** Before sign-off, no flow runs anything that isn't a copy of the build's own
`keitora-sandbox-fake.exe`, run with an exact env, on paths inside the sandbox. Exe identity is the
boundary; env and path rules are defence in depth.

## 1. Core seams (`crates/keitora-core`)

All live in `keitora_core::transfer::seams` (new file `crates/keitora-core/src/transfer/seams.rs`)
except `UpdatePane`, which lives in `keitora_core::agent_updates::pane` (§1.6). `keitora_core::transfer`
re-exports each name.

### 1.1 `TransferHome`
```rust
pub type ContainFn = std::sync::Arc<dyn Fn(&std::path::Path) -> bool + Send + Sync>;
pub struct TransferHome {
    pub registry: PathBuf,                // the user registry file (persist + project load)
    pub claude_projects: PathBuf,         // the dir holding <encoded-cwd>/<id>.jsonl
    pub user_home: Option<PathBuf>,       // import check: jsonl must lie under <user_home>/.claude/projects
    pub scratch: PathBuf,                 // schema/out files and the handoff file
    pub child_env: ChildEnv,
    contain: Option<ContainFn>,           // None = no containment (Tauri)
}
impl TransferHome {
    pub fn new(registry: PathBuf, claude_projects: PathBuf, user_home: Option<PathBuf>,
               scratch: PathBuf, child_env: ChildEnv) -> TransferHome;   // contain = None
    pub fn contained_by(self, f: ContainFn) -> TransferHome;
    /// Ok when there is no containment or `f(reported)` is true; Err(text) otherwise.
    pub fn contain(&self, reported: &Path) -> Result<(), String>;
}
```
- `import_over` calls `home.contain(info.codex_home)` right after the handshake, before any ledger
  read. An `Err(message)` calls `server.abort()` and returns
  `ImportResult::Failed(TransferFailure::ProtocolError { message, stderr_tail: String::new() })`.
  Tauri's `contain` is a no-op (R-B1c).
- Tauri builds it in `src-tauri/src/transfer.rs::tauri_home()` (new, stays in src-tauri) from today's
  resolvers: `keitora_tasks::user_config_path()`, `claude_projects_dir()`, `dirs::home_dir()`,
  `std::env::temp_dir().join("keitora-transfer")` (created on use), `ChildEnv::Inherit`.
- The real backend builds it only in `gpui/backend-real/src/flows/guard.rs::FlowGuard::transfer_home()`:
  `registry = Home.registry`, `claude_projects = <sb>/user/.claude/projects`, `user_home = <sb>/user`,
  `scratch = <sb>/transfer`, `child_env = guard.spawned_env()` (§3.3), `contained_by(inside <sb>)`.

### 1.2 `ChildEnv`
```rust
pub enum ChildEnv { Inherit, Exact(Vec<(String, std::ffi::OsString)>) }
impl ChildEnv { pub fn apply(&self, cmd: &mut std::process::Command, env: &CodexEnv); }
```
`apply`: `Inherit` calls today's `apply_codex_env(cmd, env)` (sets `PATH`, and `CODEX_HOME` only when the
user set it). `Exact(v)` calls `cmd.env_clear()` then `cmd.envs(v)`; `CodexEnv.path` and
`CodexEnv.codex_home` are ignored. A `Command` is always built, then `apply` runs last.

### 1.3 `VettedExe`
```rust
pub struct VettedExe { path: PathBuf, hold: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>> }
impl VettedExe {
    pub fn host_trusted(path: PathBuf) -> VettedExe;                  // Tauri; no hold
    pub fn with_hold(self, hold: Arc<dyn Any + Send + Sync>) -> VettedExe;
    pub fn path(&self) -> &Path;
}
```
`host_trusted` is the only constructor. `gpui/backend-real/clippy.toml` bans it
(`keitora_core::transfer::seams::VettedExe::host_trusted`); `flows/guard.rs` carries the single
`#[allow(clippy::disallowed_methods)]`. The guard attaches the open file handle (§3.2) with `with_hold`,
so the handle lives as long as the token, which `CodexLauncher` borrows across `spawn`.

### 1.4 `CodexLauncher` and `SystemLauncher`
```rust
pub trait CodexLauncher: Send + Sync {
    fn version(&self, exe: &VettedExe, env: &CodexEnv, home: &TransferHome) -> Option<String>;
    fn spawn_app_server(&self, exe: &VettedExe, env: &CodexEnv, home: &TransferHome, cwd: &str,
        cancel: Arc<AtomicBool>, deadline: Instant)
        -> Result<AppServer<Box<dyn std::io::Write + Send>>, SpawnError>;      // object-safe (m11)
    fn run_summary(&self, exe: &VettedExe, env: &CodexEnv, home: &TransferHome, cwd: &str,
        resume: Option<&str>) -> Result<HandoffSummary, String>;
}
pub struct SystemLauncher { pub taskkill: PathBuf, pub version: VersionProbe }
pub type VersionProbe = Arc<dyn Fn(&str, Option<&str>) -> Option<String> + Send + Sync>;
```
- `SystemLauncher` is the one production impl, in `transfer/app_server.rs`. `taskkill` is the tree killer
  (R-m1): Tauri passes `PathBuf::from("taskkill")` (today's behaviour); the sandbox passes
  `%SystemRoot%\System32\taskkill.exe`.
- `version`: Tauri passes `Arc::new(codex_env::codex_version)` (its cache, in src-tauri). The sandbox
  passes `None`-equivalent: `SystemLauncher::version` with `ChildEnv::Exact` ignores the closure and runs
  the exe directly (below).
- With `ChildEnv::Exact`, every spawn runs `exe.path()` directly as `Command::new(path)` (the guard only
  vets `.exe` files), never `cmd /C` (whose `cmd` would resolve through the sandbox `PATH`). With
  `Inherit`, spawns use `codex_command` as today. `version` with `Exact` is `<exe> --version`, bounded 5 s,
  parsed by `parse_codex_version_output`.
- `AppServer::from_streams` is generic over `W`; `spawn_app_server` boxes the writer.
- Tests pass `FakeLauncher` (`gpui/backend-real/src/flows/fakes.rs`, `#[cfg(test)]`) built on
  `keitora_core::transfer::fake_app_server::{FakeServer, Script}` (made `pub` under `test-support`). It
  still receives a `VettedExe` from the guard, so every test exercises the guard (OQ2).

### 1.5 `PaneControl` and `PaneError`
```rust
pub enum PaneError { Refused(String), Failed(String) }   // Display = the inner text, verbatim
pub trait PaneControl: Send + Sync {
    fn is_terminated(&self, key: &SessionKey) -> bool;
    fn live_gen(&self, key: &SessionKey) -> Result<Option<u64>, PaneError>;
    fn kill(&self, key: &SessionKey, gen: u64) -> Result<(), PaneError>;
    fn is_live(&self, key: &SessionKey) -> bool;
    fn write_line(&self, key: &SessionKey, text: &str, submit_delay_ms: u32) -> Result<(), PaneError>;
    fn set_resume_record(&self, key: &SessionKey, rec: ResumeRecord) -> Result<(), PaneError>;
}
```
`SessionKey` is `keitora_core::session::SessionKey`; its `project` is the resolved project name.
- Tauri: `TauriPanes<'a>(pub &'a dyn PtyBackend)` in `src-tauri/src/transfer.rs`. `is_terminated` =
  `terminated_keys(&key.project).contains(&key.worktree)`; `live_gen` = `list_sessions()` then the
  matching `gen`; `kill`, `is_live`, `write_line`, `set_resume_record` map 1:1; every
  `PtyBackendError` becomes `PaneError::Failed(e.to_string())`. Call order stays
  `ListSessions -> Kill -> IsLive*` (N7).
- GPUI: `SessionPanes` (§2.2). `set_resume_record` is a documented `Ok(())`: GPUI has no resume store;
  the registry's persisted ids drive the relaunch (R-B4).

### 1.6 `UpdatePane`
```rust
pub trait UpdatePane: Send + Sync {
    fn close_existing(&self) -> Result<(), String>;               // close the reserved pane, if any
    fn open(&self, cwd: &str) -> Result<u64, String>;             // plain shell on the reserved key -> gen
    fn shell(&self) -> Result<Option<String>, String>;            // the pane's shell process name
    fn type_line(&self, gen: u64, line: &str) -> Result<(), String>;
    fn kill(&self, gen: u64) -> Result<(), String>;
    fn history(&self, lines: u32) -> Option<String>;              // None while unreadable
}
```
Strings are the host error's `Display`; core prefixes them ("couldn't open the update pane: {e}"). Use,
Tauri adapter and GPUI impl: `agent-updates.md`.

## 2. GPUI-side seams (`gpui/backend-real`, stage 7 unless noted)

### 2.1 `PaneIo` (`gpui/backend-real/src/sessions/pane_io.rs`, new)
```rust
pub enum PaneKey { Enter, Escape, CtrlC }                        // wire: "Enter" "Escape" "C-c"
pub struct PaneProcesses { pub shell_pid: Option<u32>, pub pids: Vec<u32> }   // pids = foreground
pub trait PaneIo: Send + Sync {
    fn send_text(&self, pane: &HostPane, text: &str) -> Result<(), HostError>;
    fn send_keys(&self, pane: &HostPane, key: PaneKey) -> Result<(), HostError>;
    fn read(&self, pane: &HostPane, lines: u32) -> Result<String, HostError>;
    fn processes(&self, pane: &HostPane) -> Result<PaneProcesses, HostError>;
    fn image_of(&self, pid: u32) -> Option<ProcessImage>;          // SandboxOps::process(pid)
}
pub struct ProcessImage { pub image: String }
```
`HostPane`/`HostError` are 0103's (`gpui/backend-real/src/sessions/host.rs`). `shell name` for
`UpdatePane::shell` = file name of `image_of(processes().shell_pid)`.
The four herdr argv shapes, each with its own `SandboxServer` method (beside `run_agent`/`close`) that
first checks `owned.owns_pane(pane)` and a `SandboxCall` arm in `classify_sandbox` (0103:
`gpui/terminal/src/sandbox_server.rs`):
1. `pane send-text <owned> <text>`: text has no control character, doesn't start with `-`, at most 8 KiB.
2. `pane send-keys <owned> <Enter|Escape|C-c>`.
3. `pane read <owned> --source recent --format text --lines <1..=2000>`; `read` is capped by callers: the
   update watch asks 50, the drive read up to 2000 (N10).
4. `pane process-info <owned>`.

Tests: `LiveReadOnly` and `allow::classify` (0103: `gpui/terminal/src/allow.rs`) refuse all four; each
`SandboxServer` method refuses a pane it didn't create. The implementer is `SandboxHost`
(0103: `gpui/app/src/focus/sandbox.rs`), plus fakes in `sessions/fake.rs`. Stock herdr 0.9.5 takes the
same verbs (`src-tauri/src/backend/herdr/input.rs`, `cli.rs`); the fork is pinned by
`scripts/herdr-fork.json`.

### 2.2 `SessionPanes` and the send rule (N2, N3)
`gpui/backend-real/src/sessions/pane_io.rs` also holds `SessionPanes { sessions: Arc<Sessions>, io:
Arc<dyn PaneIo>, guard: Arc<FlowGuard> }`. It is the only caller of `PaneIo::send_text`/`send_keys` and
the GPUI impl of `PaneControl`:
- `is_terminated`: the session flag (`FlagStore::get(key, wt).terminated`, 0103: `sessions/flags.rs`).
- `live_gen`/`is_live`: `SessionMap` (0103: `sessions/map.rs`; keyed by registry key, so map the
  resolved name through `Sessions::target`).
- `kill`: `host.close(&binding.pane())` then `map.unbind`, and `write_flags` with `live = false`, leaving
  `terminated` untouched (R-M3). No `set terminated`.
- `write_line(key, text, delay)`: (1) the binding must exist and be live; (2) the strict check below;
  (3) text rules; (4) `send_text`, sleep `delay` ms, `send_keys(Enter)`. Any refusal returns
  `PaneError::Refused("the agent in @<wt> isn't running")` (text rule violations return
  `Refused("the handoff text can't be typed")`; over 8 KiB, `Refused("the handoff summary is over 8
  KiB")`, N15) and sends nothing.
- **Strict check.** `io.processes(pane)`; take `pids`; for each, `io.image_of(pid)`; pass only when some
  pid's canonical image equals the canonical `<sb>\bin\<cli>.exe` for the worktree's registry CLI (the
  vetted per-CLI fake) (no ancestor walk: see orchestrator decision 1). An empty or
  missing list, or any lookup failure, refuses (fail closed). A binding running #103's generic
  `keitora-fake-agent.cmd` therefore never passes; the handoff file is kept.
- Fork smoke at stage 7's exit: if the fork reports no foreground list on Windows, inject and send are
  recorded as unavailable (a departure) until it does.

### 2.3 `EmitSink` mappings (`gpui/backend-real/src/flows/mod.rs::FlowSink(Weak<State>)`)
Each decodes the core JSON into the model type with `serde_json::from_value`; an event that doesn't map
is dropped with `eprintln!("keitora-gpui: …")` (the #102 rule). Replies are never dropped (§transfer).

| Core event name (const) | Model |
|---|---|
| `keitora_core::transfer::TRANSFER_PROGRESS` = `"transfer://progress"` | `Event::TransferProgress(TransferProgress)` |
| `keitora_core::transfer::WORKTREES_CHANGED` = `"worktrees://changed"` | `Event::WorktreesChanged` |
| `keitora_core::agent_updates::PROMPT_EVENT` = `"agent-updates://prompt"` | `Event::AgentUpdatePrompt { project, worktree, cli }` via `PromptPayload` |

The existing `SettingsSink` (`gpui/backend-real/src/settings.rs`) keeps the four other
`agent-updates://*` events and gains the prompt arm.

## 3. The flow guard (`gpui/backend-real/src/flows/guard.rs`)

One struct, `FlowGuard`, built once in `RealBackend::with_parts` from the `Home`
(`gpui/backend-real/src/real.rs`) and held as `State.guard: Arc<FlowGuard>`.
```rust
impl FlowGuard {
    pub(crate) fn new(sandbox: Option<PathBuf>, fake_source: Option<PathBuf>) -> FlowGuard;
    pub(crate) fn require_sandbox(&self) -> Result<&Path, BackendError>;          // root, canonical
    pub(crate) fn inside(&self, p: &Path) -> Result<PathBuf, BackendError>;       // canonical checked path
    pub(crate) fn vet_exe(&self, exe: &Path) -> Result<VettedExe, BackendError>;
    pub(crate) fn spawned_env(&self) -> ChildEnv;
    pub(crate) fn transfer_home(&self) -> Result<TransferHome, BackendError>;
    pub(crate) fn drive_db(&self, db: &Path) -> Result<PathBuf, BackendError>;    // drive.md
    pub(crate) fn update_program(&self, cmd: &UpdateCommand) -> Result<(), BackendError>;  // agent-updates.md
}
```
- `require_sandbox`: `None` (a `--live-home` run) answers
  `Unavailable("<flow> needs a sandbox until sign-off")`, where `<flow>` is each method's own noun
  ("transferring a session", "driving a worktree", "running an agent update", …). Every flow method
  starts here, before it reads anything. The one exception is `drives_list`, a read like every other read
  (`drive.md` §0).
- `inside(p)`: `sandbox::inside(root, p)` (`gpui/backend-real/src/sandbox.rs`, `pub(crate)`) on the
  canonical `p`; the returned path is the canonical one and is the one opened (closes the junction
  TOCTOU, R-m2). Refusals are `Unavailable("<path> lies outside the sandbox")`.
- The root itself is checked by `Sandbox::open` against `LiveHomes` (below); the guard doesn't re-check.
- Every path a flow reads, writes or runs goes through `inside`: worktree cwd, confirmed `jsonl`,
  task DB, registry, scratch (`<sb>/transfer`), Claude projects dir, Codex home, the Codex exe.

### 3.1 Platform
`flows/` compiles on every OS, but the guard's exe vetting and the sandbox paths are `#[cfg(windows)]`;
on other OSes `FlowGuard::require_sandbox` answers `Unavailable("sandbox flows are Windows-only")`, as
#103's sessions do. The sandbox server (0103) is Windows-only by construction (`\bin`, drive paths, cmd
metacharacters, Job, named pipes). Unix code moved into core (`kill_group_kill`, `nix`) can't be compiled
here and is owed to CI.

### 3.2 Exe identity (N4, N5)
`FlowGuard::new(sandbox, fake_source)`: `fake_source` is the app's sibling `keitora-sandbox-fake.exe`
(`std::env::current_exe()?.with_file_name("keitora-sandbox-fake.exe")`) in production, or a path tests
inject. At construction the guard hashes it once with SHA-256 (add `sha2 = "0.10"` to
`gpui/backend-real/Cargo.toml`) into `expected: Option<[u8; 32]>`. A missing source leaves `None` and every
`vet_exe` refuses: `Unavailable("the sandbox fake isn't built: run cargo build -p keitora-sandbox-fake")`.
No lock file exists in `bin`.

`vet_exe(exe)` runs, in this order, right before any execution (version probe, app-server, `exec resume`,
pane launch, update line):
1. `exe` is absolute, ends `.exe`, and `inside(bin)` (canonical), where `bin = <sb>\bin`.
2. Open with `OpenOptionsExt::share_mode(FILE_SHARE_READ)` and `custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)`
   (add `windows = { version = "0.58", features = ["Win32_Foundation", "Win32_Storage_FileSystem"] }`
   under `[target.'cfg(windows)'.dependencies]`).
3. Resolve the final path by handle (`GetFinalPathNameByHandleW`); it must equal the checked canonical
   path, and a reparse point refuses.
4. Hash from that same handle; it must equal `expected`.
5. Return `VettedExe::host_trusted(canonical).with_hold(Arc::new(file))`.

The handle is held across `spawn`. For a pane launch the caller keeps the `VettedExe` until
`SessionPanes`' strict check sees the child running that image (5 s cap, else the pane is closed). While
held, Windows refuses overwrite, rename or delete of the file and its parent folders.
Tests: a swapped file (hash mismatch), a reparse point, a name outside `bin`, a bare name, and a missing
fake each refuse and spawn nothing; a held file can't be overwritten or renamed.
Order is always guard -> version probe -> spawn.

### 3.3 Spawned env (R-B1b, N5)
`FlowGuard::spawned_env()` returns `ChildEnv::Exact` with exactly these names, in this order:
`SystemRoot`, `PATHEXT`, `ComSpec`, `SystemDrive`, `windir` (each read from the app's own env at
construction; refuse construction of the launcher if `SystemRoot` is absent); `TEMP` and `TMP` =
`<sb>\tmp`; `PATH` = `<sb>\bin;%SystemRoot%\System32;%SystemRoot%` expanded, backslashes; `HOME` and
`USERPROFILE` = `<sb>\user`; `APPDATA` = `<sb>\user\AppData\Roaming`; `LOCALAPPDATA` =
`<sb>\user\AppData\Local`; `CODEX_HOME` = `<sb>\user\.codex`; `CLAUDE_CONFIG_DIR` = `<sb>\user\.claude`;
`KEITORA_HOME` = `Sandbox::keitora_home()`; `KEITORA_CONFIG_HOME` = `Sandbox::config_home()`.
`<sb>\tmp` is created by `Sandbox::build` (new). The fake asserts this list exactly (§5). Pane roles
inherit the herdr server's env and rest on exe identity alone; their fake asserts only #103's three pane
keys (`PANE_ENV_KEYS`, 0103).

### 3.4 `LiveHomes` (R-m2, fc 24)
`LiveHomes::from_env` (`gpui/backend-real/src/sandbox.rs`) gains `~/.claude`, `~/.codex`, and the values
of `CODEX_HOME` and `CLAUDE_CONFIG_DIR` when set and not inside a sandbox (the existing `in_a_sandbox`
rule). `LiveHomes` is not plumbed into `Home`; `Sandbox::open` runs `LiveHomes::check(root)` and the guard
relies on `inside`.

### 3.5 Clippy bans and scans (R-M2c, N6, N13)
`gpui/backend-real/clippy.toml` gains (clippy ignores unknown paths until they exist; check output for
"does not refer to"):
`keitora_core::transfer::registry::TransferRegistry::global`, `keitora_core::transfer::registry::trail`,
`keitora_core::transfer::registry::trail_warn`, `keitora_core::transfer::seams::VettedExe::host_trusted`.
Core's public surface keeps only path-taking forms: no `codex_version` and no `persist_worktree_cli`
(resolving) in core; the resolving wrappers and `persist_worktree_cli`/`claude_projects_dir`/
`codex_version` stay in `src-tauri/src/transfer.rs` and `codex_env.rs`.

Two scans (plain `#[test]`s over `include_str!` of each file, production half = text before
`#[cfg(test)]`):
- core: `keitora_core::transfer::tests::transfer_code_never_resolves_the_active_project` covers every
  file under `crates/keitora-core/src/transfer/` and forbids `resolve_active`, `dirs::`, `temp_dir(`,
  `env::var`, `user_config_path` and `global()`. `registry.rs` alone may contain `global()` (its
  definition, `trail`, `trail_warn`).
- backend-real: `flows::tests::flow_code_never_resolves_the_active_project` covers `flows/*.rs` and
  `sessions/pane_io.rs` for the same words plus `host_trusted` (except in `guard.rs`); a second
  test, `flows::tests::only_two_files_send_to_panes`, fails when `send_text(` or `send_keys(` appears in any
  `backend-real/src` file other than `sessions/pane_io.rs`, `sessions/fake.rs` and `flows/agent_update.rs`.

## 4. Transfer-body hold and cancel-on-drop (N1, R-M2)
- `State` (`gpui/backend-real/src/real.rs`) gains `holds: Holds` (new, `flows/mod.rs`):
  `Holds(Mutex<HashSet<(String, String)>>)` keyed by (resolved project, worktree), with `fn hold(self:
  &Arc<Holds>, key) -> HoldGuard` (inserts; `Drop` removes) and `fn held(&self, key) -> bool`. The
  transfer thread takes `hold` at its start and keeps the guard for the whole body (mirrors
  `with_recovery_lock`).
- Stage 7 changes in #103's `sessions/mod.rs`: `Sessions::resume` skips a held key; `launch` (rail
  launch) and `terminate` refuse one with `Unavailable("a transfer is running for @<wt>")`. The overlay's
  `session_restart` (`launch(.., restart = true)` called by the overlay) and the flow's own
  `SessionPanes` calls are exempt. `is_transferring` stays only for the second-transfer refusal and dispatch's check (`src-tauri/src/dispatch.rs:693`; on GPUI, `tasks::dispatch` refuses a transferring worktree too).
- `TransferRegistry` (already a cloneable `Arc` handle) gains `begin_owned(&self, p, w) ->
  Result<OwnedTransferGuard, AlreadyTransferring>` (same methods and `Drop` as `TransferGuard`, holding a
  registry clone) and `request_cancel_all(&self)` (sets the cancel flag of every live, uncommitted
  entry). The transfer thread holds `Weak<State>`; `RealBackend::drop` calls `request_cancel_all()`; the
  commit step re-checks `Weak::upgrade` and persists nothing when the backend is gone.

## 5. The fake binary (`crates/keitora-sandbox-fake`, N14)
New workspace member (add to the root `Cargo.toml` `members`); one `[[bin]]` named
`keitora-sandbox-fake`; depends on `serde_json` only (no `keitora-core`, so `test-support` never unifies
into app builds); keeps its own copy of the app-server replies. `Sandbox::install_fakes(&self,
fake_exe: &Path) -> Result<(), String>` (new, `gpui/backend-real/src/sandbox.rs`) copies it to
`<sb>\bin\codex.exe`, `claude.exe`, `npm.exe`; the `gpui-sandbox` binary calls it with the sibling path
(optional `--fake <path>`). The role is the file stem it was started as:
- `codex`, argv `app-server`: the handshake and import replies (thread id `mock-thread-1`); asserts its env
  equals §3.3's list exactly and exits non-zero otherwise; on `--version` prints `codex-cli 0.166.0`.
- `codex`, argv `exec resume … -o <file>`: writes a valid `HandoffSummary` JSON to `<file>`.
- `codex` or `claude` with any other argv (a pane launch): prints `keitora fake agent: <name> ready`, echoes each
  typed line, appends `{argv, env keys}` to `<sb>\bin\<name>.record`, exits on `exit`.
- `npm`: appends its argv to `<sb>\bin\npm.record`, exits with the code in `KEITORA_FAKE_NPM_EXIT` (default
  0) or 3 when argv contains `--exit-3` (the N11 test).
It never calls `dirs::home_dir`. Its integration tests (`crates/keitora-sandbox-fake/tests/roles.rs`) run
the built binary through `env!("CARGO_BIN_EXE_keitora-sandbox-fake")`. It is a dev tool, never bundled.

## 6. Assumptions
1. 0103's `SessionHost`, `SessionMap`, `FlagStore`, `Sessions`, `SandboxServer`, `SandboxOps`,
   `ProcessFacts` are as on the branch today. `ProcessFacts` has no parent pid; stage 7 adds
   `parent_pid: Option<u32>` to it and to `SandboxOps::process` in 0103's
   `gpui/terminal/src/isolated/mod.rs` (see open issue 1).
2. `Sandbox::build` creates `<sb>\tmp` and `<sb>\transfer` in addition to #103's folders.
3. `cli_command` (Windows `cmd /C <short path>`) is kept for Tauri only.
4. `--live-home` leaves `FlowGuard.sandbox = None`.
5. The strict agent check lives in `SessionPanes`, not inside `PaneIo` implementations, because the binding
   and the registry CLI are `backend-real` knowledge. `SessionPanes` and `SandboxUpdatePane`
   (`agent-updates.md` §2.2, which checks the typed line instead, its target being a shell) are the only
   callers of `PaneIo::send_text`/`send_keys`; both are in `backend-real`, and the guard scan (§3.5) fails
   a third.
6. #103's append of a fixed `& exit` suffix to the typed launch (tibs-b0) is not on the branch tip I
   inspected; stage 7 rebases onto whatever tip exists.

## Open issues for the orchestrator
1. **Ancestry data.** N3 needs `shell_pid` as an ancestor, but 0103's `ProcessFacts` carries only
   `alive`, `image`, `start_time`. Needs tibs-b0's agreement to add `parent_pid` (a #103 file), or N3's
   ancestor clause is dropped (then only the foreground list is trusted).
2. **Version probe under `Exact` env.** `SystemLauncher` runs `<exe> --version` directly rather than
   through `probe_cli_version` (which uses `cmd /C` and inherits env). This is a small new core function;
   confirm that skipping the version cache on the sandbox is acceptable.
3. **`PaneError` vs the proposal's `String`.** The proposal types `PaneControl` errors as `String`; this
   design uses a two-variant `PaneError` so GPUI maps refusals to `Unavailable` without text matching
   (R-m5's reasoning). Tauri behaviour is unchanged.

### Orchestrator decisions (binding)
1. **Ancestry:** the ancestor clause is dropped (no `parent_pid` in #103's `ProcessFacts`, and adding one would change a #103 file now). The rule is now: one of the pids that `pane process-info` reports for **this owned pane** has a canonical image equal to the vetted per-CLI fake. An empty or missing list refuses. herdr scopes the list to the pane, which stands in for ancestry.
2. **Version probe under `Exact`:** accepted. The sandbox runs `<exe> --version` directly through `SystemLauncher`, with no cache. Tauri keeps `codex_version` and its cache.
3. **`PaneError`:** accepted (R-m5's reasoning). Tauri's strings are unchanged.

### Loss-check restorations (binding)
- **Fakes for `PaneIo`:** `sessions/fake.rs` (`FakePaneIo`, recording every call and scripted
  process-info) **and** the terminal crate's fake ops gain the four shapes (tibs' answer 2).
- **Send-rule tests (stage 7):**
  - `generic_fake_binding_is_never_sendable`: inject and send answer `Unavailable`, nothing is sent,
    and the handoff file is kept;
  - `empty_process_list_refuses` and `missing_process_info_refuses` (fail closed);
  - `generic_fake_outside_a_sandbox_is_never_sendable`.
- **Hold tests (stage 7):** `boot_resume_skips_a_held_key` (a transfer in flight, then a server start,
  doesn't relaunch the key) and `restart_before_settle_succeeds` (N1).
- §2.2 and §6's ancestor text is superseded by decision 1 and has been edited to match.
