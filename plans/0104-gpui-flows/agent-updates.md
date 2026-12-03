# 0104 agent updates: the pane half, run guard, live sessions and the update prompt

Binding design after refine cycles 1 and 2. `UpdatePane`, the guard, `PaneIo` and the fake binary are in
`seams-and-guard.md` (**SG**); transfer is `transfer.md`; drive is `drive.md`. Paths are repo-relative;
line numbers are at HEAD (`b571ba86`). "0103:" marks a path on the unmerged branch
`llm/andrew/keitora/0103-gpui-real-terminals`. Research: `research/agent-updates.md` (*au §n*).

Out of scope here: the update dialog (`UiStub::AgentUpdate`, `gpui/app/src/banners.rs:208`,
`gpui/app/src/focus/mod.rs:1480`), which belongs to the settings drawer (#95, P4).

## 1. Core: `keitora_core::agent_updates::pane` (stage 4)

New file `crates/keitora-core/src/agent_updates/pane.rs`; add `pub mod pane;` to
`crates/keitora-core/src/agent_updates/mod.rs`. As a child module of `agent_updates`, it reads
`RunTicket`'s private fields (`gen`, `exe`, `before`, `command`). `UpdatePane` is defined here (text in SG
§1.6) and re-exported from `agent_updates`.

### 1.1 Types
```rust
pub enum RunRefusal {
    NoCommand(CliKind),      // Display: "Keitora can't update {title} here; run the suggested command in your own terminal"
    NoHome,                  // Display: "could not resolve the home directory"
    Refused(String),         // the host's run guard said no; Display = the text
    Pane(String),            // everything after begin_run: pane open, shell, typing; Display = the text
}
impl std::fmt::Display for RunRefusal { /* as the comments */ }
pub const HOST_SHELLS: [ShellFamily; 3] = [ShellFamily::PowerShell, ShellFamily::Posix, ShellFamily::Fish];
pub const SANDBOX_SHELLS: [ShellFamily; 1] = [ShellFamily::Cmd];
```
`{title}` is `model::cli_title(cli)` (`Claude`, `Codex`, `Antigravity`).
`AgentUpdates::begin_run` (`mod.rs:360`) now returns `Result<RunTicket, RunRefusal>` (`NoCommand`, `NoHome`
with today's exact text). The core tests that call it (`mod.rs:730` and the `.unwrap()`s) keep their
assertions, using `err.to_string()` where they inspected the text.

### 1.2 `start_run`
```rust
impl AgentUpdates {
    pub fn start_run(&self, pane: &dyn UpdatePane, cli: CliKind, windows: bool, allowed: &[ShellFamily],
        vet: &dyn Fn(&UpdateCommand) -> Result<(), String>) -> Result<RunTicket, RunRefusal>;
    pub fn watch_pane(&self, ticket: &RunTicket, pane: &dyn UpdatePane) -> WatchEnd;
    pub fn stop_with(&self, cli: CliKind, keys: &[SessionKey],
        kill: impl Fn(&SessionKey) -> Result<(), String>) -> Vec<UpdateSession>;
}
```
`start_run` is `StartRun::start_run` (`src-tauri/src/agent_updates/mod.rs:41-87`) over `UpdatePane`, with
the same order:
1. `let _serial = self.run_serial();` then `let ticket = self.begin_run(cli)?;`.
2. **New:** `if let Err(e) = vet(ticket.command()) { return Err(RunRefusal::Refused(self.abandon(cli, e))) }`
   (the run ends and `running` clears; nothing was opened or typed). Tauri passes `&|_| Ok(())`.
3. `pane.close_existing()` (an `Err` is logged: `[agent-updates] closing an earlier update pane: {e}`).
4. `pane.open(&ticket.plan.cwd)`: `Err(e)` -> `RunRefusal::Pane(self.abandon(cli, format!("couldn't open the
   update pane: {e}")))`.
5. From here a failure first calls `pane.kill(gen)` (an `Err` logged: `[agent-updates] closing the unused
   update pane: {kill}`), then `abandon`:
   `pane_shell_family(pane, windows, allowed)?`; then `render_run_line(ticket.command(), family, windows)`;
   if `!self.is_current(&ticket)` -> `"the update was closed before it started"`; else
   `pane.type_line(gen, &line)` mapping `Err(e)` to `format!("couldn't start the update: {e}")`.
6. `Ok(ticket)`.
`pane_shell_family(pane, windows, allowed) -> Result<ShellFamily, String>` is `pane_shell_family`
(`mod.rs:91-116`) over `pane.shell()`: `Ok(Some(name))` -> the family is
`ShellFamily::classify(&name)`, else `ShellFamily::classify_cmd(&name)` when `allowed` contains `Cmd`;
`Some(f)` with `allowed.contains(&f)` is `Ok(f)` (log `[agent-updates] update pane shell: {name} ({family:?})`);
anything else is the unknown-shell `Err` below. `Ok(None)` -> `why = "its shell could not be told"`; `Err(e)`
-> `why = format!("its shell could not be read ({e})")`; both fall back to `ShellFamily::fallback(windows)` if
`allowed` contains it, else `allowed[0]` (log `[agent-updates] update pane: {why}; writing the update for
{fallback:?}`).

**The unknown-shell string (R-fc16), byte for byte.** Copy the literal out of
`src-tauri/src/agent_updates/mod.rs:106` with the file's own bytes (copy-paste from `git show`, never
retype): `the update pane runs {name}, which Keitora can't run the update in;` followed by the run of ASCII
spaces that sits in the source (22 at HEAD, measured with a script; the earlier notes said 21), then
`run the suggested command in your own terminal`. A new core test `the_unknown_shell_message_is_byte_exact`
asserts equality with the expected string assembled as
`format!("... in;{}run the suggested ...", " ".repeat(22))`. Fixing the text is out of scope (P2).

`watch_pane` = `self.watch(ticket, || pane.history(WATCH_LINES), |d| self.wait_unless_superseded(ticket, d),
WATCH_MAX)` (`mod.rs:131-148`'s closure body). `stop_with` = `self.stop(cli, keys)` (emits
`agent-updates://stop` first), then for each key `kill(key)`, logging an `Err` as `[agent-updates] couldn't
stop {key}: {e}` and continuing, then returns `keys.iter().map(UpdateSession::from).collect()`
(`commands.rs:125-139`).

### 1.3 Shell family `Cmd` (R-B2, N11) in `model.rs`
- `ShellFamily` gains `Cmd`. `ShellFamily::classify` (`model.rs:366`) is **unchanged** (`cmd`/`cmd.exe` stay
  `None`, so Tauri still refuses a cmd pane with the same text). New
  `pub fn classify_cmd(name: &str) -> Option<ShellFamily>`: the lower-cased base name (path and `.exe`
  stripped, as `classify` does) equal to `cmd` -> `Some(Cmd)`.
- `render_run_line` (`model.rs:517`) gains the arm `ShellFamily::Cmd`, which doesn't use the
  `(quote, prefix, exit)` triple; it returns
  `format!("{prog} {args} & call echo {SENTINEL}%^ERRORLEVEL%")` (no `args` -> `format!("{prog} & call echo
  ...")`), where `prog` is the program wrapped in double quotes with `/` turned into `\` when
  `program_is_path`, and bare otherwise. (`call echo X:%^ERRORLEVEL%` makes cmd expand the code after the
  program ran, not when the line was parsed.) `parse_sentinel` is unchanged: the echoed command line begins
  with the prompt, so it never starts with the marker.
- `pub const CMD_METACHARS: [char; 10] = ['"', '%', '^', '&', '|', '<', '>', '!', '(', ')'];` and
  `pub fn cmd_safe(cmd: &UpdateCommand) -> bool`: neither `program` nor `args` holds a `CMD_METACHARS`
  character or a control character. `start_run` doesn't call it; the sandbox run guard does (§2.1), and a
  `Cmd` render is only ever reached through it.
- Core tests: `cmd_line_reports_the_exit_code_after_a_call_echo` (exact string for a path program with and
  without args), `classify_cmd_reads_cmd_and_cmd_exe_only`, `classify_still_refuses_cmd`,
  `cmd_safe_refuses_each_metacharacter_and_percent`, `a_cmd_pane_is_refused_when_cmd_is_not_allowed` (the
  byte-exact text above), `a_cmd_pane_is_accepted_when_allowed`, `an_unreadable_shell_falls_back_to_the_first_allowed`.

### 1.4 The prompt detector and event name
- `pub const PROMPT_EVENT: &str = "agent-updates://prompt";` in `agent_updates/mod.rs` beside
  `STATUS_EVENT`. `src-tauri/src/backend/herdr/mod.rs:120` becomes `use
  keitora_core::agent_updates::PROMPT_EVENT as UPDATE_PROMPT_EVENT;` (the test at `:8626` keeps working).
- `pub fn is_codex_update_screen(screen: &str) -> bool` moves verbatim to `agent_updates/model.rs`
  (`src-tauri/src/backend/herdr/agent.rs:141`), with its test (`agent.rs:~560-580`, the case table at
  `:577`). `agent.rs` re-exports it: `pub use keitora_core::agent_updates::model::is_codex_update_screen;`.
- The payload struct is **not** in core (Tauri builds its JSON inline at `herdr/mod.rs:1046-1058`):
  `{project, worktree, cli}` with `cli` the herdr kind (`"codex"`).

### 1.5 Fakes and tests
- `FakePane` in `crates/keitora-core/src/agent_updates/fakes.rs` (already `test-support`/`cfg(test)`):
  records every call in order (`Call::{CloseExisting, Open(cwd), Shell, TypeLine(gen, line), Kill(gen),
  History(lines)}`), with scriptable results: `open: Vec<Result<u64, String>>`, `shell: Result<Option<String>,
  String>`, `type_line: Result<(), String>`, `history: Box<dyn FnMut() -> Option<String>>`.
- Nine of `agent_updates/mod.rs`'s ten pane tests (`src-tauri/src/agent_updates/mod.rs:193-476`) move to
  `pane.rs`'s test module over `FakePane`, names unchanged (the ones that asserted `FakeBackend` calls assert
  `FakePane` calls). **One stays in `src-tauri`**: `start_run_opens_a_plain_shell_then_types_once_at_its_generation`
  (`:217`), which keeps pinning the exact `FakeBackend` sequence `ListSessions, Spawn, PaneShell, RunLine`
  and the PowerShell line through the new adapter.
- Count proof (as `transfer.md` §1.3): `keitora` lib tests 9 lower, `keitora-core` 9 higher plus the new core
  tests listed in §1.2-1.4 and the `FakePane` tests below; record the numbers in the commit.
- New core tests: `start_run_vets_before_anything_opens` (a refusing `vet` leaves `FakePane` untouched and
  `running == None`), `a_run_refusal_displays_todays_text`, `watch_pane_reads_history_at_watch_lines`,
  `stop_with_emits_first_then_kills_each_and_survives_a_failed_kill`.

### 1.6 Tauri adapter (`src-tauri/src/agent_updates/mod.rs`, `commands.rs`)
- `struct HerdrUpdatePane<'a>(&'a dyn PtyBackend)` (new), `UpdatePane` over the reserved key
  `SessionKey::agent_update()`: `close_existing` = `kill_live(&key, None)`; `open(cwd)` = `spawn(key, cwd.into(),
  String::new(), None, None)`; `shell` = `pane_shell(&key)`; `type_line(gen, line)` = `run_line(&key, gen, line)`;
  `kill(gen)` = `kill(&key, gen)`; `history(n)` = `read_history(&key, n).ok()`; every error through
  `to_string()` (Display), so the texts are identical to today's.
- `StartRun` and `pane_shell_family` are deleted; `agent_update_run` calls
  `updates.start_run(&HerdrUpdatePane(&*backend), cli, cfg!(windows), &HOST_SHELLS, &|_| Ok(()))
  .map_err(|e| e.to_string())`; `spawn_watcher` calls `updates.watch_pane(&ticket, &HerdrUpdatePane(&*backend))`;
  `agent_update_stop` calls `stop_with(cli, &keys, |k| backend.kill_live(k, None).map_err(|e| e.to_string()))`.
  `agent_update_close` keeps `updates.close()` then `kill_live`. The wire is unchanged (P2).

## 2. GPUI (`gpui/backend-real`)

### 2.1 Run guard: `FlowGuard::update_program(&UpdateCommand) -> Result<(), String>` (R-B2, N4, N11)
Passed to `start_run` as `vet`. Order, returning the first failure (each is shown as `Refused`):
1. `cmd.program_is_path`, else `"<display> runs a program found on PATH; a sandbox run only runs the sandbox's own fakes"`.
2. `FlowGuard::vet_exe(Path::new(&cmd.program))` (SG §3.2): inside `<sb>\bin`, `.exe`, canonical, hash equal to
   the build's fake. Brew, native and bare-name updaters, a program outside the sandbox, and an unlisted
   program all fail here; nothing is typed.
3. `cmd_safe(cmd)` (§1.3), else `"the update command can't be typed into cmd.exe"`.
The `VettedExe` from step 2 is dropped at the end of the vet (the pane re-vets at type time, §2.2).

### 2.2 `SandboxUpdatePane` (`gpui/backend-real/src/flows/agent_update.rs`, stage 7)
```rust
pub(crate) struct SandboxUpdatePane { host: Arc<dyn SessionHost>, io: Arc<dyn PaneIo>, guard: Arc<FlowGuard>,
    env: Vec<(String, OsString)>, state: Mutex<Option<(HostPane, u64)>>, gen: AtomicU64 }
```
It owns its own pane and generation for the reserved key, which `SessionMap` never holds (R-fc3). It is an
`UpdatePane`:
- `close_existing`: take `state`; `Some((pane, _))` -> `host.close(&pane)` (`HostError` text on `Err`).
- `open(cwd)`: `host.create(Path::new(cwd), &self.env)` where `env` is the shared pane env
  (`pane_env(&SessionPaths)`, which stage 7 changes from a method of `Sessions` to a `pub(crate) fn` in
  `sessions/mod.rs`); `gen = self.gen.fetch_add(1) + 1`; store `(pane, gen)`; return `gen`. `cwd` is the
  tracker's `home`, the sandbox user home `<sb>\user` (inside the sandbox; `Sandbox::build` creates it).
- `shell()`: `io.processes(pane)`, then `io.image_of(shell_pid)`; the file name of its `image` (for example
  `cmd.exe`); `Ok(None)` when either is absent.
- `type_line(gen, line)`: the stored generation must equal `gen` (else `Err("the update pane was replaced")`);
  `guard.update_line(line)` must pass: it reads the program between the first pair of double quotes,
  `vet_exe`s it (holding its handle), and requires the whole line to equal
  `"<prog>"( <args>)? & call echo __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%` with the program and args
  passing `cmd_safe`-style character rules; then `io.send_text(pane, line)`, sleep 60 ms,
  `io.send_keys(pane, PaneKey::Enter)`; then hold the handle until `io.processes(pane)` shows a pid whose
  image equals the vetted path, polling every 100 ms for at most 5 s (a child that already exited is fine),
  then drop it. This is the second caller of `PaneIo::send_*` besides `SessionPanes` (SG §2.2); the line check
  replaces the agent check because the target is the shell, by design.
- `kill(gen)`: if the generation matches, `host.close(&pane)` and clear `state`.
- `history(lines)`: `io.read(pane, lines.clamp(1, 2000)).ok()`.
The update line is the only thing ever typed into it. A pane that isn't ours is refused by `SandboxServer`'s
own check.

### 2.3 Settings changes (`gpui/backend-real/src/settings.rs`)
- `SettingsParts` gains `pub pane: Arc<OnceLock<Arc<dyn UpdatePane>>>` (R-fc23); `production()` gives an empty
  cell; tests set a `FakePane`. `Settings` keeps a clone as `pane`, and `RealBackend::with_parts` (stage 7)
  sets it to a `SandboxUpdatePane` once it has a `SessionHost` and a `PaneIo` (`with_sessions` takes both: the
  app passes the same `SandboxHost` as each).
- `Settings::agent_update_run(cli)` (replaces the `not_yet` at `real.rs:946`), on the settings worker:
  `guard.require_sandbox("running an agent update")`; `pane.get()` else
  `Unavailable("running an agent update needs the sandbox's herdr server")`; if
  `updates.snapshot().checked_at.is_none()` then `updates.check(false)`;
  `updates.start_run(&**pane, cli, cfg!(windows), &SANDBOX_SHELLS, &|c| guard.update_program(c))`; map
  `NoCommand`/`NoHome` -> `BackendError::Invalid(text)`, `Refused` -> `Unavailable`, `Pane` -> `Failed`;
  on `Ok(ticket)`: `spawn_watch(Arc::downgrade(&updates), pane.clone(), ticket.clone())` and return
  `map(&ticket.plan)`. `spawn_watch` runs `std::thread` `keitora-agent-update-watch`: upgrade the `Weak`,
  then `updates.watch_pane(&ticket, &*pane)`.
- `impl Drop for Settings`: `self.updates.close()` (bumps the generation so a watch returns `Cancelled`) and
  `pane.close_existing()` if set.
- `agent_update_close()`: `updates.close()`, then `pane.close_existing()` (`Failed` on `Err`); no pane: only
  `close()`. Idempotent. No sandbox check (nothing runs).
- `agent_update_live_sessions(cli)`: `Ok(vec![])` with no sessions; with them, `SessionMap::all()` keys
  `SessionKey { project: binding.resolved, worktree }`, filtered by
  `model::sessions_of(keys, cli, |k| cli of the worktree in the registry)`, where the CLI is
  `keitora_core::transfer::source_cli(&user, &config, wt)` from `State::load()` (no reserved key can appear);
  mapped to `UpdateSession`. Departure: no engine "every live pane when there is no fresh snapshot" fallback.
- `agent_update_stop(cli)`: `require_sandbox`; `keys` = live sessions; `updates.stop_with(cli, &keys, |k|
  panes.live_gen(k).and_then(|g| g.map_or(Ok(()), |g| panes.kill(k, g))))` over `SessionPanes` (SG §2.2: close
  the pane and clear the live flag, never set `terminated`); the keys come back mapped.
- `agent_update_restart(cli)` (`settings.rs:690`): passes the live list instead of `&[]`.
- `SettingsSink` (`settings.rs`) becomes `pub(crate)` and gains the arm
  `au::PROMPT_EVENT => decode::<PromptPayload>(..)` that builds `Event::AgentUpdatePrompt { project, worktree, cli }`,
  with `struct PromptPayload { project: String, worktree: String, cli: keitora_ui_model::CliKind }` (`Deserialize`;
  the model's `CliKind` is `lowercase`, so `"codex"` reads) because the event is a struct variant (R-fc19).
- The four `not_yet(AGENT_UPDATES)` stubs and the const go; the test `the_update_pane_flows_are_unavailable`
  (`real_tests.rs:108`) is rewritten (no pane: `run`, `stop` -> `Unavailable`; `close` -> `Ok`; `live_sessions`
  -> `Ok(vec![])`).

### 2.4 Prompt watch (R-m8, stage 7)
After a successful launch of a worktree whose registry CLI is Codex (`Sessions::launch_steps`, after `map.bind`),
`flows::agent_update::watch_prompt(Weak<State>, Arc<dyn PaneIo>, Binding, project: resolved, worktree)` starts a
thread `keitora-real-prompt-watch` holding `Weak`s only (never on the session worker, so a launch isn't
delayed). It reads `io.read(&binding.pane(), 40)` at 0.5 s and then every 1 s, six reads in all (5.5 s), and
stops when: the `State` is gone; `SessionMap::get(key, wt)` is `None` or its `gen != binding.gen`; the
terminated flag is set; or a read fails. A read that satisfies `is_codex_update_screen` emits
`SettingsSink.emit(PROMPT_EVENT, json!({"project": project, "worktree": worktree, "cli": "codex"}))` once and
stops. Tests (over `fake.rs`'s `PaneIo`): emits once on the screen; stops on a new generation; stops on
terminate; stops on a failed read; a non-Codex launch starts no thread; the sink decode test (`PromptPayload`).
Departure: the `AgentUpdatePrompt: <cli>` spawn-error path (`herdr/mod.rs:1077-1083`) isn't modelled, because
#103's launch has no `agent start` NotReady step.

## 3. Mock fixes (`gpui/backend/src/mock.rs`, stage 6)
- `run_agent` (`:2333`): the refusal text becomes exactly the core's, `Keitora can't update {title} here; run
  the suggested command in your own terminal`, with `title` from a new local `fn cli_title(CliKind) ->
  &'static str` (`Claude`, `Codex`, `Antigravity`); the variant stays `BackendError::Invalid`.
- `finish_agent_run` (`:3231`): also sets `agent.running = None` (when it equals `cli`) and calls `emit_agent()`
  **after** the `AgentUpdateRun` event, as core's `finish_run` does (event, then the status).
- The mock has no `windows` notion; nothing else changes.

## 4. Contract cases (`gpui/backend/src/contract_flows.rs`; `FlowsSubject` in `transfer.md` §7)
`finish_run(cli, code)`: the mock calls `finish_agent_run(cli, outcome)` with `RunOutcome::Unchanged`
(0) or `Failed{code, hint: None}`; the real subject sets the `FakePane`'s history to answer
`__KEITORA_AGENT_UPDATE_DONE:<code>` (stage 6) or runs the fake npm for real (stage 7 smoke). The subject
prepares an `Available{command: Some}` entry for Codex (mock: `set_agent_update`; real: `FixedVersions("1.0.0")`
with the fetch answering `1.1.0`, `[codex] path` in the sandbox registry pointing at the fake, §5).
- `a_run_needs_a_command`: Claude's entry `NotInstalled`/no command -> `Invalid`, text equal to the core's
  (compare `message()`), `running == None`.
- `a_run_reports_running_then_its_outcome`: `agent_update_run(Codex)` -> `RunPlan.command` mentions `codex`;
  status `running == Some(Codex)`; after `finish_run(Codex, 0)`, an `AgentUpdateRun` event for Codex arrives and
  `running == None`.
- `close_ends_the_run_and_is_idempotent`: a second close is `Ok` and `running` stays `None`.
- `stop_emits_first_and_restart_hands_back_the_stopped`: `agent_update_stop(Codex)` returns keys K; an
  `AgentUpdateStop` event with `keys == K` is seen; `agent_update_restart(Codex)` returns a set containing K and
  emits `AgentUpdateRestart` with it.
Real-only (`flows/tests.rs`): the three refusals leave `FakePane` untouched (a bare name, a program outside the
sandbox, an unlisted program: a copy of a different binary under `bin`); `a_cmd_pane_runs_the_update_line`
(`FakePane` shell `cmd.exe`, the typed line equals the N11 string); `a_wrong_shell_is_refused`; the late-bound pane
(`OnceLock` empty -> `Unavailable`, then set -> runs); the prompt watch tests (§2.4);
`#[ignore = "needs the sandbox herdr server and the built fake; run by the human smoke"]`
`the_fake_npm_exits_3_and_the_outcome_is_3` (and the fake records its argv in `<sb>\bin\npm.record`).

## 5. The sandbox's update entry
The install kind comes from the exe path (`model.rs:168-212`): `/npm/`, `/node_modules/`, `/nvm/` ... mark an
npm install, and the npm that updates it is found by `npm_candidates` (`model.rs:397`; `npm.cmd` beside the
exe on Windows). `Sandbox::install_fakes` (SG §5) therefore also installs the update tree
`<sb>\bin\npm\{codex.exe, npm.exe}` and writes `[codex] path = <sb>/bin/npm/codex.exe` to the sandbox
registry; and `npm_candidates` gains one trailing Windows candidate `<dir>/npm.exe` (after `npm.cmd`), which a
real Windows Node never ships, so Tauri's result is unchanged in practice; a core test pins the order. With
those, the Codex entry reads `Available{ command: "<sb>/bin/npm/npm.exe install -g @openai/codex@latest" }`.

## Assumptions
1. 0103's `SessionHost`, `SessionMap`, `Binding`, `FlagStore` and `SandboxServer` are as on the branch; stage 7
   makes `pane_env` a free function and gives `RealBackend::with_sessions` a second `io` argument.
2. `SessionKey` implements `Display` (used by the Tauri log line `couldn't stop {key}`).
3. Reads of 40 lines are enough to see Codex's update screen.
4. The `cmd.exe` forward/back slash rule: `render_run_line`'s `Cmd` arm turns `/` into `\` inside the quoted
   program.
5. `WATCH_LINES` is 50 and `WATCH_MAX` 15 minutes at HEAD.
6. The settings worker runs `agent_update_run` as it runs the other agent-update calls.

## Open issues for the orchestrator
1. **The sandbox entry layout (§5) is my resolution of a gap.** N4 says all three installed names are `.exe`
   copies, but the Windows npm candidate is `npm.cmd` and the install kind needs an `/npm/` path segment. I
   chose an `npm/` subtree under `bin`, a `[codex] path` registry entry and a trailing `npm.exe` candidate in
   core. The alternative is a `GpuiProber::is_file` override on a sandbox; this one changes core's
   `npm_candidates`.
2. **22 vs 21 spaces.** The factcheck says the unknown-shell run is 21 spaces; a script over the file at HEAD
   measures 22. The plan says copy the bytes, so either way the test is generated from the source literal.
3. **`vet` argument on `start_run`.** The proposal gave the run guard no hook in core; `start_run` needs one
   so a refused guard still ends the run (clears `running`) and nothing is opened. Tauri passes a no-op.
4. **`type_line` re-vet.** The update line is checked again at type time (`guard.update_line`) because the
   pane is not the strict agent check's subject; confirm that second `PaneIo::send_*` caller is acceptable
   (SG §6.5 says only `SessionPanes` sends; this is the one controlled exception).

### Orchestrator decisions (binding)
1. **No change to Tauri's npm candidates (P2).** The sandbox host supplies its own npm candidate list (`npm.exe` beside the install) through a host parameter on the core lookup, and Tauri's default list is unchanged. The `npm/` subtree under `bin` and the `[providers]` codex path stay as chosen.
2. The pinning test is generated from the source literal (byte-exact, whatever the count).
3. Accepted: `start_run` takes a `vet` hook; Tauri passes a no-op.
4. Accepted: the update pane's `type_line` is the one controlled second `PaneIo::send_*` caller, re-vetted at type time.

### Loss-check restorations (binding)
- **The fake npm's argv is asserted.** Contract case `a_run_types_the_vetted_command`: on the real backend
  the fake pane records the typed line, and stage 7's sandbox smoke reads the fake npm's recorded argv
  file (`install -g @openai/codex@latest`). The mock asserts the `RunPlan.command` text.
- **§5 (the sandbox's update entry) lands in stage 5:** the builder's `npm/` subtree and `[providers]`
  codex path. The host npm-candidate parameter lands in stage 4.
