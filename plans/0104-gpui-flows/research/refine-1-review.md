# Refine 1: adversarial review of the #104 proposal

Read-only review of `proposal.md` (with `research/transfer.md`, `drive.md`, `agent-updates.md`) against
the code at `330225a9` and the unmerged #103 branch (`git show <0103 branch>:<path>`, cited as *103:path*).
Labels: **B** blocker (must change before Implement), **M** major, **m** minor. Each ends with a binding
revision.

**Verdict.** The move plan is sound, but the safety model rests on two false premises: that a forced child
env contains a real Codex, and that "typed only into a sandbox pane" means "never runs on this machine".
The sandbox pane is a `cmd.exe` on this machine with the user's PATH tail and profile env. The
end-to-end requirement also quietly depends on #103 plus a launch shape #103 doesn't have.

## Blockers

**B1. The forced child env does not contain a real Codex, and the ledger home can be steered outside.**
- *Evidence.*
  - `apply_codex_env` sets only `PATH` and (if user-set) `CODEX_HOME`; everything else is inherited
    (`src-tauri/src/transfer.rs:3084-3090`). The proposal adds four forced vars on top of that
    inheritance (proposal:110-111). The GPUI process never sets `KEITORA_HOME` itself (0102 R1), so a child
    still inherits the user's `KEITORA_HOME`/`KEITORA_CONFIG_HOME`, `APPDATA`/`LOCALAPPDATA`, `XDG_*`,
    `HERDR_*` and API-key vars.
  - On Windows, a Rust Codex finds home through `dirs::home_dir()` (the known-folder API). That call
    ignores `USERPROFILE`, so forcing it does not redirect the "`$HOME/.claude/projects`" lookup that the
    code relies on (`transfer.rs:1827-1829`).
  - The ledger lookup follows the home that the server *reports* in `initialize`
    (`transfer.rs:1260-1279`, `with_initialize_home`). A real server reports the live `~/.codex`, and the
    flow then reads `~/.codex/external_agent_session_imports.json`.
  - The Codex exe runs (`codex_version`, `transfer.rs:808`) before the import spawns. A guard placed "at
    spawn" would come after that first execution.
- *Revision.*
  1. Before sign-off, the containment boundary is **exe identity, not env**. The sandbox builder writes
     `<sandbox>/bin/fakes.lock` (file name → SHA-256). Immediately before **any** execution (version
     probe, app-server, `exec resume`, `pane run`), the flow guard canonicalises the exe, refuses a
     reparse point anywhere under `bin`, hashes the file and refuses anything not in the lock. Order:
     guard → version probe → spawn.
  2. Children are spawned with `env_clear()` plus an exact allowlist: `SystemRoot`, `PATHEXT`,
     `TEMP`/`TMP` = `<sandbox>/tmp`, `PATH` = `<sandbox>/bin;%SystemRoot%\System32`, and `HOME`,
     `USERPROFILE`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `KEITORA_HOME`, `KEITORA_CONFIG_HOME` all pointing
     into the sandbox. Model this in core as `ChildEnv::{Inherit, Exact(Vec<…>)}`. Tauri passes `Inherit`,
     so its behaviour is unchanged.
  3. An `initialize` home outside the sandbox aborts the import as a `ProtocolError` before any ledger
     read. Add this as a `TransferHome::contain(&Path)` hook. Tauri's hook is a no-op.
  4. Tests:
     - an unregistered exe, a swapped file (hash mismatch) and a junction in `bin` are each refused, and
       nothing is spawned;
     - an `initialize` home outside the sandbox is refused;
     - the fake writes its received env to a file, and the test asserts that file holds exactly the
       allowlist.

**B2. An agent-update "run" can update the live machine, and it can't run at all on the sandbox shell.**
- *Evidence.*
  - `update_commands` falls back to a bare `npm`/`brew`/CLI name, "looked up on `PATH`"
    (`crates/keitora-core/src/agent_updates/model.rs:220-226`, `:272-276`).
  - `check_pane_env` pins only the **first** PATH entry to `<sandbox>\bin`. The rest is free (*103:
    gpui/terminal/src/sandbox_server.rs* `check_pane_env`, "PATH" arm).
  - The server inherits the process env apart from a few stripped vars (`gpui/terminal/src/herdr.rs:193-231`),
    so `APPDATA` still points at the live global npm prefix. A typed `npm install -g …` resolves the real
    npm and writes the live prefix. Proposal:171-173 ("a run never executes on this machine") is
    therefore false.
  - Separately, #103 makes every pane's shell `cmd.exe` (*103:sandbox_server.rs* `sandbox_config`).
    `ShellFamily::classify("cmd.exe")` is `None` (`model.rs:366-380`), so `start_run` refuses
    (`src-tauri/src/agent_updates/mod.rs:91-105`). The flow can never reach `running` on the real backend.
- *Revision.*
  1. A run guard in `flows/agent_update.rs`. The `UpdateCommand` must have `program_is_path`, and its
     program must lie inside the sandbox and be listed in `fakes.lock`. Refuse Brew, bare-name and native
     updaters before sign-off.
  2. Core `start_run` takes the host's allowed shell families. Tauri passes today's three (identical
     behaviour). Only the sandbox host adds a new `ShellFamily::Cmd` render arm
    (`<prog> <args> & echo __KEITORA_AGENT_UPDATE_DONE:%ERRORLEVEL%`), with core tests. `Cmd` is never
    enabled for Tauri.
  3. The fake npm records its argv to a sandbox file, which the contract asserts.
  4. Refusal tests: a bare-name command, a program outside the sandbox and an unlisted program are each
     refused, and nothing is typed.

**B3. Untrusted text is typed into a pane whose foreground may be `cmd.exe`.**
- *Evidence.*
  - #103 launches by typing the agent path into a `cmd.exe` pane (`pane run`, *103:sessions/host.rs*
    `run_agent`), so when the agent exits, the pane is a live `cmd`.
  - `inject` types `format_handoff_prompt(summary)` (Codex-produced text) with `write_line`
    (`transfer.rs:1117-1124`).
  - In Tauri the pane *is* the agent (`agent start`), so a dead agent has no pane to type into. Here the
    same call could execute model output as shell commands. Drive `send` and `read` inherit the same
    hazard later.
- *Revision.*
  1. `PaneIo::send_text` and `send_keys` succeed only when (a) the key's `SessionMap` binding is live
     with the expected generation, and (b) `process-info` shows the pane's foreground process is the
     registered fake agent exe, not the shell. Otherwise the answer is
     `Unavailable("the agent in @<wt> isn't running")`.
  2. Text has no control characters. Submit is a separate `send_keys Enter`, as with today's 60 ms
     delay. Length is capped.
  3. Refusal test: the agent has exited → inject is refused, nothing is sent, and the handoff file is kept.

**B4. "End to end on the real backend" is conditional, and the restart can't resume what was transferred.**
- *Evidence.*
  - Proposal:216-219 lets the flows stop at `NoPanes` if #103 hasn't landed (inject and restart answer
    `Unavailable`). That contradicts the brief's hard requirement.
  - Even with #103, `classify_sandbox` allows only `pane run <pane> "<abs>"` with no arguments, and
    `SessionHost::run_agent(pane, exe)` has no argument either (*103:sandbox_server.rs* `classify_sandbox`).
    The restarted Codex can't be given `resume <thread>`, and Claude can't be given `--resume <id>`.
    Tauri's launch builds those arguments from the persisted ids (`host.rs:1237`, `launch_for`).
  - So `Imported{thread_id}` changes nothing on real, which is not "the same behaviour as the Tauri app".
- *Revision.*
  1. Stack this branch on #103: rebase onto it once its review gate passes, and never land #104 ahead of
     it. Stages that need #103 are required for `review_gate`, not "follow-ups".
  2. Agree with #103's author a typed launch argument: `SessionHost::run_agent(pane, exe, resume:
     Option<ResumeArg>)`, with `ResumeArg` validated as a UUID/thread-id charset (`[0-9A-Za-z-]{1,64}`).
     The classify shapes are `pane run <pane> "<abs>" resume <id>` and `… --resume <id>`, still with no
     cmd metacharacters.
  3. The real launch reads the ids from the sandbox registry, exactly as `launch_for` does.
  4. Contract case: after a transfer, the restart runs the fake with the persisted id, which the fake
     echoes to a file.

## Majors

**M1. Reshaping Tauri's async bodies into a sync core orchestrator changes behaviour.**
- *Evidence.*
  - `persist_under_gate` awaits a tokio mutex, then runs `off_runtime` (`transfer.rs:709-715`). The
    proposed `persist: &dyn Fn(&mut dyn FnMut() …)` (proposal:130) doesn't fit, because the persist
    body is `FnOnce` (it moves `plan`).
  - The gate would have to become `blocking_lock` on a pool thread.
  - Order details that would be at risk:
    - `worktrees://changed` is emitted by the command *after* the recovery hold is released
      (`transfer.rs:517-524`);
    - `load_project` runs twice (`:497`, `:770`);
    - the cancel check comes after the import (`:848`);
    - `refuse_terminated` runs before load (`:494`).
  - The moved tests don't pin all of these.
- *Revision.*
  - No Tauri `async fn` is replaced by a call into a sync orchestrator in this task. Core exposes
    *steps*: `resolve_env`, `pick_transcript`, `run_import`, `persist_plan`, `commit_then_persist`,
    `release_session`, `summarize`, `write_handoff`.
  - Tauri's two bodies keep their structure line for line, calling each step inside the existing
    `spawn_blocking` / `persist_under_gate`.
  - GPUI composes the same steps in `keitora_core::transfer::flow` (sync).
  - Emits stay in each host at today's points.
  - A shared step-order test records the call sequence of both compositions over the same fakes.

**M2. The transfer thread's lifetime, the guard's lifetime and the recovery hold have no GPUI equivalent yet.**
- *Evidence.*
  - `TransferRegistry::begin` returns `TransferGuard<'_>`, which borrows the registry
    (`src-tauri/src/transfer_registry.rs:215-221`). A per-call thread can't carry it.
  - Nothing ends a running import when the backend drops. An import can run up to `IMPORT_DEADLINE` and
    then persist into a registry the test has already deleted.
  - #103's resume relaunches every live-flagged session when the server starts (*103:sessions/mod.rs*
    module doc). With no equivalent of `with_recovery_lock` (`transfer.rs:543-549`), a server restart in
    the middle of a transfer relaunches the old CLI and re-holds the Codex writer.
- *Revision.*
  - Use `Arc<TransferRegistry>` and an owned `begin_owned()` guard.
  - The thread holds `Weak<State>`. `RealBackend::drop` calls a new `request_cancel_all()`, and the
    commit step re-checks that the backend is still alive.
  - #103's launch, resume, restart and terminate refuse, or skip, keys that are `is_transferring`.
  - Ban `TransferRegistry::global`, `transfer_registry::trail` and `trail_warn` in
    `gpui/backend-real/clippy.toml`.
  - Tests: dropping the backend mid-import leaves nothing persisted and the thread ends; a resume during
    a transfer skips the key.

**M3. A `PaneControl` over raw `PaneIo` would bypass #103's session state, and the PaneIo shapes are unspecified.**
- *Evidence.*
  - Proposal:84 maps `kill`, `live_gen` and `is_live` onto "PaneIo + SessionMap/flags".
  - A kill that doesn't go through `Sessions` leaves the live flag and the binding behind. Resume then
    relaunches the old session, and the overlay's `session_restart` races a stale binding.
  - Proposal:93-95 promises "a classify_sandbox allowlist shape" for free text but doesn't name the argv
    shapes. The terminal allowlist has no `pane process-info` and no send-line verb
    (`gpui/terminal/src/allow.rs:73-101`).
- *Revision.*
  - GPUI `PaneControl` is implemented over `Sessions`: `kill` = close plus clearing the live flag
    *without* setting terminated, and `live_gen` comes from `SessionMap`. Only `write_line` goes to
    `PaneIo`, behind B3. `set_resume_record` is a documented `Ok(())` because GPUI has no ResumeStore.
  - Name the shapes:
    - `pane send-text <owned> <text>`: no control characters, not starting with `-`, at most 8 KiB, and
      chunked under the 32 767-character Windows command-line limit;
    - `pane send-keys <owned> <Enter|Escape|C-c>`;
    - `pane read <owned> --lines <1..=500>`;
    - `pane process-info <owned>`.
  - Prove the fork's verbs with a `/prototype` (P12) before the PaneIo stage.
  - Add tests that `LiveReadOnly` and `allow::classify` refuse every new shape.

**M4. Inject never fires on the real backend because no idle signal exists there.**
- *Evidence.* React waits for the engine-derived `idle` (`src/App.tsx:562-584`). The real backend's
  sessions are hook rows (`gpui/backend-real/src/real.rs:706-713`), and #103's fake agent installs no
  hooks (*103:proposal* D3). The ported 15 s wait therefore always times out and gives up quietly.
- *Revision.*
  - Define real idle as: the binding's generation is newer than the restart's, **and** the fake agent
    has written its ready marker (it runs `keitora session hook …` against the sandbox `KEITORA_HOME`, or
    prints a marker that `PaneIo::read` sees).
  - Port React's abort-if-the-project-changed check.
  - Contract case: inject happens only after idle, and a timeout keeps the handoff file.

**M5. Several contract cases can't pass identically on the mock and the real backend as written (P5).**
- *Evidence.*
  - Real happy path skips `ReadingLedger` (that phase belongs to the ledger fallback only,
    `transfer.rs:1375`) and repeats `AwaitingCompletion` (`:1309`, `:1322`). The mock always walks seven
    phases and carries `MOCK_IMPORT_MESSAGE` (`gpui/backend/src/mock.rs:466-475`).
  - The mock's `cancel_transfer` emits `Cancelling` itself. Tauri's only sets the flag
    (`transfer.rs:1134-1141`).
  - The second-transfer refusal text differs: "already running for {worktree}" in the mock, "already in
    progress for this worktree" in Tauri (`transfer.rs:491`).
  - Real keeps the marker after commit until `transfer_settled`. The mock drops it at the end
    (`mock.rs` `step_transfers` removes it).
  - Mock inject always answers `Ok(true)`. Real answers `Ok(false)` when there is no handoff file, and on
    a second inject (`transfer.rs:1112-1127`).
- *Revision.*
  - Assert a phase *subsequence* plus the terminal outcome variant.
  - Fix the mock:
    - cancel emits nothing;
    - use Tauri's refusal string;
    - keep the marker until settle;
    - inject answers `true` once after a Codex→Claude transfer, else `false`.
  - The fake Codex answers `mock-thread-1`.
  - Add these cases:
    - "blocked until settled";
    - "inject with no handoff → false";
    - "inject twice → true then false".
  - Deterministic cancel: `FakeCodexScript` gets a hold point (a barrier at `Importing`), and the
    subject's `tick` becomes "advance until phase X".

**M6. The drive runner deferral is only partly defensible, and it overclaims `wait`.**
- *Evidence.*
  - `wait` reports `TurnFinished` only from `drive_turns` rows, which the engine writes
    (`crates/keitora-cli/src/drive.rs:2005-2035`; `drive.md` §1.6 "for turns: engine"). Proposal:50-51
    says it "works today": it doesn't, beyond prompts and stalls.
  - `send` needs the engine's send gate, so deferring it is defensible.
  - `read`, however, is gate-free: `read_history` plus `tail_cap` (`src-tauri/src/drive.rs:2255-2260`).
- *Revision.*
  1. Serve `read` over `PaneIo::read`, with the ownership check.
  2. The GPUI poll resolves new pane-verb rows on the sandbox DB through `drive_request_resolve`
     (compare-and-set from pending) as `refused: "the GPUI app doesn't run <verb> yet"` (see Q5).
  3. Defer `send`, `reset`, `wake` and `swap`, each with its reason: the engine gate for `send`; the
     window confirm events, which the `Backend` trait lacks, for the other three.
  4. Correct the `wait` claim, and list every brief item that isn't served for the human at
     `review_gate`.

## Minors

- **m1.** `kill_process_tree_windows` runs a bare `taskkill` (`transfer.rs:3154`), which is a PATH
  lookup, and the sandbox PATH puts `<sandbox>\bin` first. *Revision:* make the killer path a launcher
  parameter. Tauri keeps `"taskkill"` (identical); GPUI passes `%SystemRoot%\System32\taskkill.exe`.
- **m2.** `LiveHomes` gains `~/.claude` and `~/.codex` but not the user's `CODEX_HOME` and
  `CLAUDE_CONFIG_DIR` values, which both CLIs honour (`gpui/backend-real/src/sandbox.rs:59-81`).
  *Revision:* add those values when they lie outside any sandbox. Also open the **canonical path that was
  checked**, not the registry's spelling: that closes the junction TOCTOU between the `inside` check and
  the open (`tasks.rs:96-103` shows the pattern).
- **m3.** #103's launch "picks `<sandbox>/bin/<cli>` when present" (proposal:141-142). Falling back to
  the generic fake hides a missing fake. *Revision:* refuse with a message naming the missing file.
- **m4.** `drives_revision`: a DB where the drive DDL never ran must read as revision 0, not as an
  error. Compute it in one read transaction, and include `forced_from` and `escalate_after` (the gap
  `drive.md` §3 names).
- **m5.** Mapping the core's `String` refusal to `Invalid` by matching text is brittle. *Revision:* a
  typed core `RunRefusal` whose `Display` is today's exact text, so the Tauri wire stays the same and GPUI
  maps by variant.
- **m6.** "Tests move unchanged" needs proof. *Revision:* the verbatim-move commit records `cargo test
  -- --list` counts before and after for `src-tauri` plus core. The totals must match, minus the tests
  listed as staying.
- **m7.** A core test that scans a GPUI source file crosses crates. *Revision:* keep the core test on
  core files, and add a sibling test in `gpui/backend-real` for `flows/`.
- **m8.** The prompt watch "on the session worker" (proposal:178-180) blocks launches for about 5 s.
  *Revision:* give it its own thread holding `Weak`, stop when the generation changes or the session is
  terminated, and add a `PaneIo::read` refusal test. Record the unmodelled
  `AgentUpdatePrompt: <cli>` spawn-error path (`src-tauri/src/backend/herdr/mod.rs:1077-1083`) as a
  departure.
- **m9.** If a `TransferOutcome` that fails `map_one` is "dropped with a log" (proposal:98-99), the
  overlay waits out the 120 s backstop. *Revision:* a reply that fails to map becomes
  `Failed("unreadable transfer outcome")`. Only *events* are dropped. Add a parity test over every
  `TransferOutcome` and `TransferFailure` variant.
- **m10.** Handoff files are keyed by the project string (`transfer.rs:2491-2497`). *Revision:* GPUI
  passes the resolved name on both write and inject, and the scratch lives at `<sandbox>/transfer`. Add a
  refusal test for a scratch dir outside the sandbox.
- **m11.** `AppServer<W: Write>` is generic, so `CodexLauncher` must return
  `AppServer<Box<dyn Write + Send>>`, or the trait can't be object-safe. State this now.

## Open questions: recommendations

1. **Move all the pure code?** Yes, as R2 says. Do it in one mechanical commit (verbatim plus
   re-exports, with the test-count proof from m6) before any reshaping. The flow needs nearly all of it
   anyway, and `src-tauri/src/transcript.rs` and `drive.rs` already import those helpers.
2. **`CodexLauncher`: trait or closures?** A trait. Its methods take a guard-issued `VettedExe` token
   (only `flows/guard.rs` can construct one, after the B1 hash check), so a test using a fake launcher
   still exercises the guard. Closures can't carry that type-level rule cleanly. See m11 for object
   safety.
3. **Drives refresh: a new revision or refetch on `SessionsChanged`?** A new `drives_revision` in
   `keitora-tasks`. It is additive, Tauri doesn't call it, and it covers a CLI `drive` on a worktree with
   no hook row and pause changes, which React's refetch misses. Don't also refetch on
   `SessionsChanged`.
4. **A runnable fake Codex, or scripts?** A Rust fake, but one binary with three roles: app-server
   (reusing `fake_app_server` under the `test-support` feature), `exec resume -o`, and an interactive
   agent that prints a ready marker, echoes typed input and records its argv and env (for B1, B4 and M4).
   `.cmd`/`.ps1` scripts can't do the interactive role reliably, and their hashes churn. Build it
   dev-only and keep it out of release bundles. List it in `fakes.lock`.
5. **Refuse pane verbs quickly instead of timing out?** Yes. Resolve the rows on the sandbox DB through
   the existing compare-and-set (M6), with an exact per-verb reason, and serve `read`. Never do this
   outside a sandbox, and never on a DB that another app could also serve.
