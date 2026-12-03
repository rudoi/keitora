# 0177 / 03 — GPUI resume: store, observation, launch grammar, early exit, quit, the fake

Source: `proposal.md` revision 5, sections 4 and 5.
Paths are repo-relative. `be/` means `gpui/backend-real/src/`, `app/` means `gpui/app/src/`,
`term/` means `gpui/terminal/src/`. Line numbers were checked against the rebased tree (`a964a585`, #167 landed): `SessionMode::LiveShell` is now
`{ lanes, scope }` and `SessionPaths.bin` is an `Option<PathBuf>` (`None` on the real-projects live home).

## Goal

Make the GPUI real backend's `session_launch` / `session_restart` resume the worktree's conversation
(`fresh=false`) or start a new one and forget the old (`fresh=true`), the way the Tauri app does, on the
sandbox home, with the sandbox's own fake agents:

1. A resume store (`resume.db`) remembering each worktree's conversation and CLI.
2. Claude ids observed from its transcripts; Codex ids from transfers.
3. `fresh` threaded from `real.rs` down to the launch.
4. A typed command-line tail with an exact per-CLI grammar (replacing `ResumeArg`).
5. Early-exit detection and the resume -> continue -> fresh fallback on a fresh pane, with a notice.
6. Noticing an agent the user quit.
7. The sandbox fake and the test host (`FakeHost`) behaving like real Claude over a transcript folder.

## Context it depends on

- `01-shared-extractions.md`: `keitora_core::resume::{ResumeDecision, ResolveInput, resolve,
  resume_words, next_fallback, ResumeOutcome}` (all new).
- `02-backend-surface-and-contract.md`: `Event::ResumeNotice` and its emission rule (a notice is sent
  when `fell_back || outcome != Fresh`), the contract cases that exercise this doc through `FakeHost`.
- `04-gpui-recovery.md`: boot and recovery call the same launch path; the runner's `AlreadyRunning` and
  generation rules; `Sessions::server_gone` and the epoch. Recovery decides which sessions are launched;
  this doc decides how one is launched.
- `06-live-and-managed.md`: on a live lane, `agent_for` refuses (pointer to #184); the store lives in the
  live home's `herdr_home` too.

Verified current behaviour (the starting point):
- `be/real.rs:1585-1601`: `session_launch` and `session_restart` ignore `_fresh` and call
  `Sessions::launch(s, &p, &w, false|true)`.
- `be/sessions/pane_io.rs:286-289` and `be/flows/mod.rs:143-146`: `set_resume_record` is a no-op.
- `be/sessions/mod.rs:571-602` (`agent_for`) builds a `ResumeArg` only from the registry id
  (`State::agent_target`, `be/real.rs:481-496`).
- The typed line is `"<exe>"[ <word> <id>] & exit` (`term/sandbox_server.rs:810` suffix,
  `:1526-1552` `run_agent`, `:814-831` `quoted`). The agent exiting closes its pane.
- `be/sessions/mod.rs:607-636` `run_agent` waits at most `SEEN_CAP` (5 s, `be/sessions/pane_io.rs:32`)
  for the pane's process list to name the vetted exe, else closes the pane and fails with "the pane
  never ran ...".
- `term/sandbox_server.rs:781-786` (`resume_id`) accepts `[A-Za-z0-9-]{1,64}` including a leading `-`;
  `be/sessions/host.rs:57-97` (`ResumeArg`) does the same.
- `be/sessions/fake.rs` (`FakeHost`) records an image on `run_agent` (`:219-242`), reports pid 4242 for
  every start (`:75`, `:177`), and writes no transcript. `FakeHost` is `#[cfg(test)]` and `pub(crate)`
  (`be/sessions/mod.rs:55-56`).
- `crates/keitora-sandbox-fake/src/main.rs`: `agent()` (`:431-470`) prints a banner and a prompt and
  exits on `exit`; it never reads a home folder (module doc, `:21-22`) and depends on `serde_json` only
  (`Cargo.toml`).
- `be/clippy.toml` bans `keitora_tasks::LocalStore::open` and `dirs::home_dir` in this crate; an
  `#[allow(clippy::disallowed_methods)]` with a reason is the established way (`be/sessions/mod.rs:710-721`
  `reset_hook`).

## Files

Create:
- `be/sessions/resume.rs` (new): the store.

Edit (`be/` = `gpui/backend-real/src/`):
- `be/sessions/mod.rs`: `mod resume;`, `Sessions` (store field), `Agent`, `launch`, `launch_target`,
  `agent_for`, `run_agent`, `launch_steps`, a new quit job; the module doc (`:1-47`).
- `be/sessions/host.rs`: replace `ResumeArg` with `AgentArgs`; `SessionHost::run_agent` signature.
- `be/sessions/pane_io.rs`: `Seen::Gone`, `wait_seen`, `wait_runs`, `SessionPanes::set_resume_record`,
  the early-exit window constants.
- `be/sessions/fake.rs`: `FakeHost` changes; `be/sessions/mod.rs:55-56`, `be/lib.rs` and `be/real.rs` for the test-support gating below.
- `be/sessions/tests.rs`, `be/flows/tests.rs` (tests that pin resume behaviour: `be/sessions/tests.rs:288`,
  `:341`, `:435`, `:457`, `:469`, `:705`, `:897`; `be/flows/tests.rs:1448`, `:1536`).
- `be/flows/agent_update.rs`: the `wait_runs` caller (`:207`).
- `be/real.rs`: `session_launch`, `session_restart` (`:1585-1601`); `Home` constructors (`:100-203`: `sandbox` `:103`, `live_smoke` `:143`, `live_projects` `:178`) set the
  Claude projects dir; the quit tick wiring (`:1140-1160`).
- `be/poll.rs`: the post-tick hook for the quit job (`Poller::spawn`, `run_once` `:153-191`).
- `app/focus/sandbox.rs`: `SandboxHost::run_agent` (`:305-316`) and the `ResumeArg` import (`:29`).
- `term/sandbox_server.rs`: `RESUME_WORDS`, `RESUME_ID_MAX` (`:130-132`), `quoted`, `resume_id`
  (`:814-838`), `SandboxCall::Run` doc (`:736`), `run_agent` (`:1526-1552`).
- `term/sandbox_server/tests.rs`: `:771-790` allowlist test and `:1189` `run_agent_types_a_resume_id_after_the_path`.
- `crates/keitora-sandbox-fake/src/main.rs`, `crates/keitora-sandbox-fake/tests/roles.rs`,
  `crates/keitora-sandbox-fake/tests/real_server.rs`.

## Design

### 1. The store: `be/sessions/resume.rs` (new)

```rust
pub(crate) struct ResumeStore {
    db: Mutex<Option<LocalStore>>,   // None: no DB could be opened at all
    now_ms: Box<dyn Fn() -> i64 + Send + Sync>,
}
```

- `ResumeStore::open(herdr_home: &Path) -> (ResumeStore, Option<String>)`: opens
  `<herdr_home>/resume.db` with `LocalStore::open` (add `#[allow(clippy::disallowed_methods)] // the
  Preview's own resume DB under its herdr home`). On failure falls back to `LocalStore::open(":memory:")`
  (same allow), and if that fails too, `None`. The second value is a note for `eprintln!`, in the style of
  `FlagStore::open` (`be/sessions/flags.rs:97`, called at `be/sessions/mod.rs:188-193`).
- The folder is the home's `herdr_home`: `<sandbox>\herdr\resume.db` on a sandbox; `<data>\live-herdr\herdr\resume.db`
  on the live home (`gpui/model/src/signoff.rs:41-65`, `LiveShellLayout::herdr_home`). It is the Preview's own
  file, never the user's `KEITORA_HOME`. Created on demand.
- Key: `SessionKey { project: <resolved project name>, worktree }` (the flag store, by contrast, is keyed by
  registry key; do not mix the two). `Sessions::target_in` already refuses two projects that resolve to the
  same name (`be/sessions/mod.rs:437-447`), and a renamed project orphans its rows, as in Tauri.
- Methods (all swallow and `eprintln!` DB errors like Tauri's best-effort store, `tauri/resume.rs:172-192`):
  - `row(&SessionKey) -> Option<ResumeRow>`: `resume_get`.
  - `observe_claude(&SessionKey, cwd: &Path, projects: &Path)`: see section 2.
  - `replace(&SessionKey, CliKind, id: &str) -> Result<(), String>`: `resume_replace(.., "keitora:transfer",
    now_ms())`.
  - `clear(&SessionKey)`: `resume_clear`.
  - `resolve(&SessionKey, cwd, cli, registry_id, projects, fresh) -> ResumeDecision`: builds
    `keitora_core::resume::ResolveInput { fresh, cli, cwd, row: row.as_ref(), registry_id,
    projects_dir: Some(projects), antigravity_dir: None }` and calls `resolve`. It clears nothing.
- `Sessions` gains a field `resume: ResumeStore` and `pub(crate) fn resume_store(&self) -> &ResumeStore`.

### 2. How ids get in

**Claude: observed from its transcripts at resolve time.** Before every resolve **of a Claude session**
(Restart, Launch, recovery resume and boot resume; never before a Codex resolve, where it would reset a
Codex row and its cleared id), `observe_claude` does:

1. `encoded = keitora_core::transfer::transcript::encoded_cwd_dir_name(cwd)`; on `Err` return.
2. `path = pick_jsonl(&projects.join(encoded))?` (newest `*.jsonl` by mtime, skipping `agent-*`); then
   `id = session_id_from_jsonl(&path)?` (the file stem, only if `is_safe_session_id`).
3. `mtime_ms`: a second `std::fs::metadata(&path)?.modified()` as milliseconds since the epoch (`pick_jsonl`
   returns only the path).
4. `db.resume_observe(project, worktree, CliKind::Claude, Some(&id), "transcript:claude", true, mtime_ms)`.

`resume_observe` (`crates/keitora-tasks/src/local_store.rs:407-460`) keeps the newest observation, never
re-accepts a row's `cleared_id`, and resets the row when the CLI changed. So a transfer's `resume_replace`
(stamped now, `local_store.rs:462-490`) beats older transcripts but not a later conversation.

Why not an id written at launch: it goes stale after `/clear`, a forking resume or a new conversation in
the pane (`crates/keitora-core/src/transfer/transcript.rs:153-155`); the newest transcript in the worktree
is GPUI's equivalent of Tauri's live `agent_session` observation. It needs no hooks and works on both homes.
On live, #167's gate keeps any worktree the Tauri app runs out of the Preview's lanes, so the newest
transcript there is the Preview's own conversation.

Known edge (same as Tauri): after Fresh, until the new conversation has written its transcript, the old id
is cleared and never re-accepted, so `resolve` lands on `Continue`; real Claude's `--continue` then picks the
newest transcript, which may be the old conversation. A unit test pins the decision.

The Claude projects dir (`projects`) comes from `SessionPaths` (new field
`claude_projects: Option<PathBuf>`, `be/sessions/mod.rs:68-80`), set by the `Home` constructors
(`be/real.rs:100-203`):
- sandbox: `<sandbox user home>\.claude\projects`, the sandbox's own `CLAUDE_CONFIG_DIR/projects`
  (`term/sandbox_server.rs:706-717` sets `CLAUDE_CONFIG_DIR = <root>\user\.claude`; the flow guard uses
  `sb.user_home().join(".claude").join("projects")`, `be/flows/guard.rs:211`): the same folder the fake writes.
- live: `None`. A live lane refuses agent launches until #184 (see `06-live-and-managed.md`), so no
  projects dir is needed; #184 supplies the user's (`Tools::Live { user_home }`, `be/real.rs`, is where the live
  home's user home already lives).
- `real_account` runs (decided): the same sandbox folder. The fake writes no transcript there because
  `CLAUDE_CONFIG_DIR` is unset in that mode, so Restart reads `Fresh` in `real_account` runs (nothing is recorded,
  nothing is resumed). The fake never touches a real home.

**Transfers:** `SessionPanes::set_resume_record` (`be/sessions/pane_io.rs:286-289`) now writes, as Tauri's
`set_resume_record` does (`tauri/mod.rs:3066-3081`): `ResumeRecord::Codex { thread_id }` ->
`store.replace(key, Codex, &thread_id)`; `ResumeRecord::Cleared` -> `store.clear(key)`. `key` is already the
resolved-name key. The store is reached through `self.sessions.resume_store()`. `NoPanes::set_resume_record`
(`be/flows/mod.rs:143-146`, no host) stays a no-op. The transfer thread calls this from its own thread; the
store sits behind a `Mutex` (see `04-gpui-recovery.md` for the thread rules).

**Fresh:** in `agent_for`, for a Claude session: first `observe_claude`, then (when `fresh`) `store.clear`,
then `resolve` with `fresh = true` (which returns `Fresh`). The id cleared is therefore the conversation the
user saw last (after a `/clear` too) and is never re-accepted. A unit test pins the `/clear`-then-Fresh case.

**Store writes happen in `agent_for`, before the pane exists (decided, as in Tauri).** The observation and a Fresh's clear
are written when the decision is made, as Tauri's `resolve` clears before its spawn. If the pane's create or the launch then
fails, those writes stand: the observation reflects the transcripts as they are, and a Fresh the user asked for stays
asked for. No in-memory preview of the store is needed. On a live lane `agent_for` asks the `LiveAgentLauncher` (06)
for the exe instead of using `<sandbox>\bin`; its refusal comes before the observation and the clear, so a refused
launch writes nothing.

**Codex:** transfer ids only. A Codex session resumes a transfer's id or `resume --last` (`Continue`).
Capturing Codex ids from hook payloads is out of scope (proposal "Out").

### 3. How a launch reads it

`Sessions::launch(s, resolved, wt, restart)` gains `fresh: bool`:
`launch(.., restart, fresh)` -> `launch_target(.., restart, fresh)` -> `agent_for(.., fresh)`
(`be/sessions/mod.rs:517`, `:538`, `:571`). `be/real.rs:1585-1601` passes the `fresh` it receives
(`session_launch`: `se.launch(s, &p, &w, false, fresh)`; `session_restart`: `se.launch(s, &p, &w, true, fresh)`).
`Sessions::resume` (boot, `be/sessions/mod.rs:322-336`) and the recovery runner (04) call `launch_target` with
`restart = false` and `fresh = (mode == ResumeMode::Fresh)`.

`agent_for` now returns an `Agent` with a decision. New `Agent` (replacing `be/sessions/mod.rs:158-162`):

```rust
struct Agent {
    vetted: keitora_core::transfer::VettedExe,
    exe: PathBuf,               // kept so a fallback can vet the exe again (the handle is consumed)
    cli: CliKind,
    decision: ResumeDecision,   // what this attempt runs
    first: ResumeDecision,      // what the launch started with, to tell a fallback
}
```

Steps in `agent_for` (Antigravity keeps today's refusal `be/sessions/mod.rs:575-581`):
1. `(cli, registry_id) = s.agent_target(&t.key, wt)`; `key = session_key(t, wt)`.
2. The projects dir from `self.paths.claude_projects`; none -> proceed with an empty path set only for
   Codex; for Claude without a dir, resolve with `projects_dir: None` (so `Fresh`).
3. Claude: `observe_claude`; then if `fresh`: `clear`. Codex: if `fresh`: `clear`.
4. `decision = store.resolve(.., fresh)`.
5. `decision = degrade(decision)`: a `Resume` id the exact grammar of section 4 refuses (longer than
   `RESUME_ID_MAX`) becomes `Continue`, as Tauri degrades an unsafe id (`tauri/agent.rs:55-64`).
6. Exe path and vet exactly as today (`pane_io::cli_exe`, `fake_not_built`, `s.guard.vet_exe`).

The typed tail for an attempt is `AgentArgs::from_decision(cli, &decision)` (section 4).

### 4. `AgentArgs` and the exact grammar

`ResumeArg` (`be/sessions/host.rs:57-97`) is replaced by:

```rust
/// What follows the agent's path on the typed line, as separate words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentArgs { words: Vec<String> }
impl AgentArgs {
    pub fn none() -> AgentArgs;
    /// `keitora_core::resume::resume_words(cli, d)` (Claude and Codex only).
    pub fn from_decision(cli: CliKind, d: &ResumeDecision) -> AgentArgs;
    pub fn words(&self) -> &[String];
}
```

`SessionHost::run_agent(&self, pane: &HostPane, exe: &Path, args: AgentArgs)` (`be/sessions/host.rs:107-112`);
`app/focus/sandbox.rs:305-316` passes `args.words()` as `&[&str]`; `FakeHost` (section 8) takes the same.
The sandbox **uses `resume_words`, not `agent_args`**: `agent_args` for Codex always starts with
`-c check_for_update_on_startup=false` (see Findings, item 1), which the grammar below does not allow.

The server parses the typed tail against an **exact grammar per CLI**, keyed on the stem of the quoted exe
path (case-insensitive, without `.exe`). In `term/sandbox_server.rs`:

- `SandboxServer::run_agent(&self, pane_id, exe, tail: &[&str])` builds `"<exe>"` + (`" " + word` for each tail
  word) + `AGENT_EXIT_SUFFIX`, after `check_agent_path` and after checking `tail` with the same function
  `quoted` uses (`fn tail_ok(stem: &str, rest: &[&str]) -> bool`).
- `quoted()` (`:814-831`) parses `"<path>"` then the words (split on a single space; an empty word fails) then
  exactly `AGENT_EXIT_SUFFIX`, and applies `tail_ok`.
- Grammar (`tail_ok`): stem `claude`: `[]`, `["--continue"]`, `["--resume", id]`. Stem `codex`: `[]`,
  `["resume", "--last"]`, `["resume", id]`. Any other stem: `[]` only (today any exe under `<sandbox>\bin`
  passes with an optional resume tail; a tail on an unknown stem is now refused).
- `id` is `resume_id(id)` (kept, same name): the one id rule of the whole plan, `keitora_tasks::is_safe_session_id`
  (ASCII letters, digits, `-` or `_`, the first character a letter or digit, which that function already
  requires) plus a 64-byte cap in GPUI (`RESUME_ID_MAX`). A longer stored id is degraded to `Continue` by
  `agent_for` (decided). `RESUME_WORDS` is removed (the words are in the grammar).
  `keitora-terminal` has no `keitora-tasks` dependency (`gpui/terminal/Cargo.toml`), so `resume_id` stays a
  local function implementing the same rule as `keitora_tasks::is_safe_session_id`
  (`crates/keitora-tasks/src/config.rs:209-215`) with the 64-byte cap; widening the set to `_` is safe for
  `cmd.exe` (it is not in `AGENT_METACHARS`, `term/sandbox_server.rs:122`).
- Everything else is refused: a leading `-` in the id, any `cmd.exe` metacharacter (`" % ^ & | < > ! ( )`),
  any control character, a space, an empty id, a doubled space, a word from the other CLI, `--resume` on a
  Codex path, `resume` on a Claude path.

### 5. Early exit and the fallback

The pane's shell ends when the agent exits (`& exit`). A `real_server.rs` test first proves that herdr then
drops the pane from `pane list` (section 9); that test **gates** this design.

`pane_io.rs` changes:
- `Seen` (`be/sessions/pane_io.rs:121-128`) gains `Gone`: `host.list()` succeeded and does not contain the pane.
- `wait_seen(io, host: Option<&dyn SessionHost>, pane, exe, cap)`: each poll first, when `host` is `Some`, calls
  `host.list()`; `Ok` without the pane returns `Seen::Gone` at once (so a never-seen pane returns immediately
  instead of waiting out `SEEN_CAP`); an `Err` is "unknown" and falls through to `seen(io, pane, exe)`.
  `wait_runs` (`:153-155`, used by `be/flows/agent_update.rs:207`) passes `None` and counts `Gone` as not running.
- `pub(crate) const EARLY_EXIT_WINDOW: Duration = if cfg!(test) { Duration::from_millis(200) } else {
  Duration::from_secs(2) };`
- `fn watch_window(host, pane, window) -> bool` (true: the pane vanished within the window): polls
  `host.list()` every `SEEN_POLL` (100 ms) until `window` ends; a `list()` error counts as "unknown" (keep
  polling), never as an exit.

An early exit is: (a) the pane was seen running the agent (`Seen::Runs`), then is missing from `host.list()`
within `EARLY_EXIT_WINDOW`; or (b) `wait_seen` returned `Seen::Gone`. The window applies **only after a Resume
or Continue decision**, never after a Fresh launch, so an ordinary launch pays nothing. (Claude's `Resume` is
pre-checked by `resolve` -- the transcript exists -- so in practice the window mostly guards `Continue` and
Codex ids.)

`Sessions::run_agent` (`be/sessions/mod.rs:607-636`) returns `Result<Ran, BackendError>` with `enum Ran {
Up(Launched), Exited }`: `Exited` for (a) or (b) when the decision is not `Fresh`. For a `Fresh` decision (b)
keeps today's error (`"the pane never ran <exe>"`, now returned at once), and `Seen::NoPids | Seen::Others`
keep their current handling (`LaunchSeen`).

`launch_steps` (`be/sessions/mod.rs:638-708`) becomes a loop over attempts. On `Ran::Exited`:
1. `let _ = self.host.close(&pane)` (the pane is normally already gone; ignore the result).
2. `next = keitora_core::resume::next_fallback(&agent.decision)`; `None` -> return the launch error
   `"the pane never ran <exe>"` (as today).
3. The next attempt runs on a **fresh pane**: `close` (the map binding, if any) -> `reset_hook` (sandbox only,
   `be/sessions/mod.rs:659-662`; on a live lane the retry is close -> create) -> `host.create` -> re-vet the exe
   (`s.guard.vet_exe(&agent.exe)`, the `VettedExe` was consumed) -> `run_agent` with the weaker decision.
4. The stored id is **not** cleared on this path (as Tauri, `tauri/mod.rs:1076-1095`), so a slow start never bans
   a good conversation.
5. `fell_back = decision != first`.

Codex's update screen: it parks interactively and does not exit, so it is never an early exit here and the
existing `watch_prompt` (`be/flows/agent_update.rs`, started at `be/sessions/mod.rs:691-703`) handles it; there
is no fallback to skip.

After the final `Ran::Up`, once `SessionsChanged` and `WorktreesChanged` have been sent, send
`Event::ResumeNotice { project: t.resolved, worktree, outcome: ResumeOutcome::of(&decision) mapped to the model
type, fell_back }` when `fell_back || outcome != Fresh` (rule in `02-backend-surface-and-contract.md`).

`launch_steps` (and so `launch_target`) now returns `LaunchResult { gen: u64, outcome:
keitora_core::resume::ResumeOutcome, fell_back: bool }` instead of the bare generation; `Sessions::launch`
returns `.gen` to the Backend, and the recovery runner (04) maps the rest to its `ResumeReport`.

Every other failure keeps today's errors.

### 6. Agent quit

A **session-worker job** `Sessions::check_quit(self: &Arc<Self>, s: &Arc<State>)` (new) notices a bound pane
missing from `host.list()` that the layer did not close:

1. Return if `!self.connected()`.
2. For each `((key, wt), b)` in `self.map.all()` with `!self.map.pending(&key, &wt)`: capture
   `(b.gen, epoch)` (`epoch` is `lock(&self.server).epoch`).
3. `host.list()`; on `Err` change nothing ("unknown", never "quit"). On `Ok(panes)`, a binding whose pane is
   absent counts as a quit **only if** `map.get(key, wt)` still has the same `gen` and the server `epoch` is
   unchanged since step 2.
4. A quit: `self.map.unbind(&key, &wt)` and `write_flags(.. live = false ..)` keeping `terminated`, then
   `s.send(Event::SessionsChanged)`. So neither recovery nor boot resumes it (04 filters on `live`). A later
   Restart still resumes its conversation (the store row is untouched), as in Tauri.

Scheduling: the overlay poll (`be/poll.rs`, period 2.5 s, `PERIOD` `:26`) runs on the **general** worker
(`be/real.rs:1303-1310` `job`), which cannot reach the session worker today (see Findings, item 2). Add to
`Poller::spawn` (`be/real.rs:1150`) an optional hook `after_tick: Option<Arc<dyn Fn() + Send + Sync>>` called at
the end of each tick; `RealBackend` builds it, when it has sessions, from a clone of the session worker's sender:
it queues `check_quit` on the session worker unless one is already queued (an `AtomicBool` guards against a
backlog). This wiring is new and accepted. `poll_sessions_once` (`be/real.rs:1201-1208`) does not call the hook; tests call
`Sessions::check_quit` directly through the existing `sessions_for_test` (`be/real.rs:1209-1213`).

### 7. The sandbox fake (`crates/keitora-sandbox-fake`)

Works over `<claude projects>/<encoded cwd>/` in its sandbox's own Claude home, never a real home. In
`agent()` (`src/main.rs:431-470`), for the role `claude` only, before the banner:

- `args` -> `enum ClaudeStart { Fresh, Resume(String), Continue, Other }`: `[]` is `Fresh`,
  `["--resume", id]` is `Resume`, `["--continue"]` is `Continue`, anything else `Other` (runs as today).
- Transcript dir: `CLAUDE_CONFIG_DIR` from the environment (set to `<root>\user\.claude` by the sandbox,
  `term/sandbox_server.rs:714`), `/projects/<encoded cwd>`, where `encoded cwd` is `std::env::current_dir()`
  canonicalized, with a leading `\\?\` stripped, every non-alphanumeric character replaced by `-`
  (the five-line `encode_project_dir`, `crates/keitora-core/src/transfer/transcript.rs:50-56`, copied here:
  the fake never depends on `keitora-core`). The dir is used **only** if `CLAUDE_CONFIG_DIR` is set and lies
  under the sandbox root (`sandbox_root(dir)` of the exe, compared with `same_path`/`norm`); otherwise the
  start is `Other` (no file is read or written).
- `Fresh`: create the dir, write a new `<id>.jsonl` (one JSON line, `{"type":"summary","sessionId":"<id>"}`) and
  run. This is a documented simplification: real Claude may write the file only after the first message; the
  "Fresh before any message" edge is pinned by a `resolve` unit test instead. `<id>` is UUID-shaped
  (`8-4-4-4-12` lowercase hex) built from `std::time::SystemTime` nanoseconds and `std::process::id()` (std only).
- `Resume(id)`: if `<dir>/<id>.jsonl` is missing, print `No conversation found with session ID: <id>` to stderr
  and exit with a new code `EXIT_NO_CONVERSATION = 1`; else run.
- `Continue`: exit 1 (message `No conversation found to continue`) when the dir has no `*.jsonl`; else run.
- Codex `resume <id>` and `resume --last` keep running (Codex ids are always usable in Tauri). Codex needs no
  change except that its existing leading `-c` skip stays.

### 8. `FakeHost` (`be/sessions/fake.rs`)

So the real backend's contract cases (02) and the unit tests are deterministic without a process:

- `FakeHost` gets a Claude projects dir: `FakeHost::with_claude_projects(dir: PathBuf) -> FakeHost` (the
  `Default` host has none and behaves as today: no files, every agent runs). Tests that need transcripts build
  the host with `sandbox.user_home().join(".claude").join("projects")`.
- It records each pane's cwd at `create` (`be/sessions/fake.rs:201-217`; new `cwds: Mutex<BTreeMap<String,
  PathBuf>>`).
- `run_agent(pane, exe, args)` (`:219-242`), for a Claude exe (file stem `claude`) when a projects dir is set,
  with `dir = <projects>/<encoded_cwd_dir_name(cwd of pane)>`:
  - `[]`: write `<fake id>.jsonl` into `dir` (create it), where the fake id is
    `format!("00000000-0000-4000-8000-{:012}", n)` from a per-host counter (deterministic), with the file's
    mtime set to now, bumped to one second after the dir's newest existing transcript if that is not older
    (so `pick_jsonl` is deterministic), then run as today.
  - `["--resume", id]`: missing `<dir>/<id>.jsonl` -> **early exit**: remove the pane from `panes`, `agents`,
    `images` right away (the call itself still returns `Ok`, the typed line was accepted); else run.
  - `["--continue"]`: no `*.jsonl` in `dir` -> early exit; else run.
  - Codex or no projects dir: runs as today.
- `pub(crate) fn remove_pane(&self, pane: &HostPane)` (new): a test call that removes a pane as if the user
  quit the agent.
- Each start reports a new pid: `HostStatus.pid = Some(PID + n)` with `n` the number of starts (`start()`
  `:184-194`, and `status()` `:196-199` reports the current one; replace `up()` `:174-180` with a stored pid).
  The first start still reports `PID` (4242).
- `crash(why)` (`:107-115`) stays.
- **Test-support gating (decided).** `sessions::fake` (`be/sessions/mod.rs:55-56`), `RealBackend::with_parts` and
  `with_flow_parts` (`be/real.rs:1091`, `:1101`) and `SessionTuning` (04) are gated under
  `#[cfg(any(test, feature = "test-support"))]` and re-exported from `be/lib.rs` (`pub use sessions::fake::FakeHost`,
  `pub use real::SessionTuning`), so the app's test (05) can run the recovery banner over the fake host. The
  app already enables the feature (`gpui/app/Cargo.toml:95`). `FakeHost` then loses `pub(crate)`-only items it
  uses from `cfg(test)` code; it needs `tempfile`-free code only.

### 9. `real_server.rs` (`crates/keitora-sandbox-fake/tests/real_server.rs`)

Runs only when `KEITORA_TEST_HERDR_BIN` names a built fork (`:130`, helper `herdr_bin`), in a temp sandbox with
`HERDR_*` cleared and the server stopped before the test ends (module doc `:1-11`). Add:
1. `a_pane_leaves_the_list_once_its_agent_exits`: rig, create a pane, run `claude.exe --resume <missing id>`
   through `SandboxServer::run_agent`, poll `server.list()` (up to 10 s, every 100 ms) until the pane is absent;
   assert it is absent. **This gates the early-exit design.** If it fails, early exit falls back to case (b) only (decided; implemented from that test's result).
2. `a_missing_resume_falls_back_to_a_fresh_pane_end_to_end`: the sequence the layer performs, by hand: pane 1
   runs `claude --resume <missing>` and disappears; pane 2 is created and runs `claude` (fresh), and is seen
   running; a transcript exists in the sandbox's Claude folder for the pane's cwd.

## Tests

Unit tests (backend-real, `be/sessions/tests.rs`, `be/sessions/resume.rs`; Windows-gated where the existing
launch tests are):
- Store: open creates `resume.db` in `herdr_home`; `observe_claude` picks the newest non-`agent-*` transcript;
  a `/clear` (a newer transcript) replaces the id; an older transcript does not replace a transfer's
  `replace`d id; a cleared id is never re-accepted; a CLI change resets the row.
- Decision: Restart of a launched Claude session resumes its transcript id; Fresh clears then launches `Fresh`
  and the next Restart (after the new transcript appears) resumes the new id; `/clear` then Fresh clears the
  newest id; Fresh before the new conversation wrote a transcript lands on `Continue` (pins the known edge).
- Transfer: a Claude->Codex transfer's `ResumeRecord::Codex` writes the row; `Cleared` clears it; the next
  Codex launch resumes the thread id; `NoPanes` stays a no-op.
- Fallback: with `FakeHost` projects dir set and a registry id whose transcript is missing, `--continue`
  with no transcript exits early -> relaunch `Fresh` on a new pane (`fell_back = true`, notice
  `(Fresh, true)` emitted, stored id untouched); a `Resume` whose id was removed after resolve falls back to
  `Continue` then `Fresh`; an ordinary Fresh launch waits no window (assert elapsed under `EARLY_EXIT_WINDOW`).
- Quit: `FakeHost::remove_pane` then `check_quit` clears `live`, unbinds, sends `SessionsChanged`; a `list()`
  error changes nothing; a rebound pane (gen changed) is not a quit; a quit session is not in
  `FlagStore::flags().to_resume()`; a later Restart still resumes.
- `Seen::Gone` returns without waiting `SEEN_CAP`.
- Existing tests updated for the new `launch` signature and `AgentArgs` (`be/sessions/tests.rs:288`, `:341`,
  `:435`, `:457`, `:469`, `:705`, `:897`; `be/flows/tests.rs:1448`, `:1536`).

Terminal tests (`term/sandbox_server/tests.rs`): the exact grammar: accepted `claude`, `claude --continue`,
`claude --resume <id>`, `codex`, `codex resume --last`, `codex resume <id>`; refused: each of those with a
wrong-CLI word, `--resume -x`, `--resume` with each `cmd.exe` metacharacter in the id, a control character, a
space, a 65-byte id (a 64-byte id is accepted), an empty id, a leading `-` or `_` id, a doubled space, an
unknown stem with a tail. Update `:771-790` and `:1189` (use `claude.exe` with `--resume`).

Fake tests (`crates/keitora-sandbox-fake/tests/roles.rs`): `claude` fresh writes one transcript; `claude
--resume <existing>` runs; `claude --resume <missing>` exits 1 with the message; `claude --continue` exits 1 on
an empty dir and runs otherwise; `CLAUDE_CONFIG_DIR` outside the sandbox or unset -> no file is touched and the
fake runs as today.

`real_server.rs`: the two tests in section 9 (they run only with `KEITORA_TEST_HERDR_BIN`).

## Out of scope

- Codex id capture from hook payloads; Antigravity (today's refusal stays); the real-CLI launch on live lanes
  (#184); reading the Tauri app's `resume.db`.
- Recovery, boot ordering, the gate and `AlreadyRunning` (04); the notice's rendering (05).

## Open items

None. Decided as chosen in the first draft: `real_account` runs read `Fresh` (sandbox folder, no transcript); the
64-byte cap stays and a longer stored id degrades to `Continue`; if herdr keeps a pane after its shell exits (the
`real_server.rs` test 1 fails), early exit falls back to case (b) only, decided at implementation from that test;
`EARLY_EXIT_WINDOW` is 200 ms under `cfg(test)`; `check_quit` is hooked through `after_tick` on `Poller::spawn`.

## Findings for the planner

All resolved.

1. Resolved: the sandbox uses `resume_words`; `agent_args` (whose Codex output starts with
   `-c check_for_update_on_startup=false`, `src-tauri/src/backend/herdr/agent.rs:82`) is for Tauri and #184.
2. Resolved: the poll wiring (`after_tick` on `Poller::spawn`, queued on the session worker, guarded by an
   `AtomicBool`) is new and accepted. The poll's `run_once` takes only `&State` (`be/poll.rs:153`); the session `Worker`
   is in `RealBackend.sessions` (`be/real.rs:1043`).
3. Resolved: there is one id rule, `is_safe_session_id` (which already requires an alphanumeric first byte,
   `crates/keitora-tasks/src/config.rs:211`), plus the 64-byte cap in GPUI. The proposal's section 1 and the R3 log line
   that called the first-character rule "GPUI-only" are corrected.
4. Resolved: `sessions::fake`, `with_parts` / `with_flow_parts` and `SessionTuning` are gated under
   `cfg(any(test, feature = "test-support"))` and re-exported (Design 8).
5. Resolved: in `real_account` mode the fake writes nothing (it uses its Claude folder only when `CLAUDE_CONFIG_DIR` is set
   and inside the sandbox); the proposal's "app's own home" is not followed.
6. Citation drift corrected against the rebased tree: `term/sandbox_server.rs` `quoted` `:814-831`, `resume_id`
   `:833-838`, `run_agent` `:1526-1552`, `create` `:1478-1510`; `be/sessions/mod.rs` `launch` `:517`, `launch_target`
   `:538`, `agent_for` `:571`, `run_agent` `:607`, `launch_steps` `:638`, the live refusal `:554-558`; `be/real.rs`
   `session_launch`/`session_restart` `:1585-1601`; `gpui/model/src/signoff.rs:48-70`. `SessionPaths.bin` is now an
   `Option` (`be/sessions/mod.rs:584` and `:852`, `be/sessions/pane_io.rs:227` read it with `let Some(bin) = ..`); `agent_for`
   keeps working because a sandbox always has one.
