# 0177 — GPUI real backend: resume and recovery

Base: `gpui-poc` at `a964a585` (rebased from `40a4ab91` after #167 landed). Branch: `llm/andrew/keitora/0177-gpui-resume-recovery`.
Paths are repo-relative. `be/` means `gpui/backend-real/src/`, `app/` means `gpui/app/src/`, `term/`
means `gpui/terminal/src/`, and `tauri/` means `src-tauri/src/backend/herdr/`.

Revision 5 folds in three adversarial refine rounds, the orchestrator's decisions and its scope additions (see "Refinement log" at
the end).

## Goal

Make the GPUI real backend resume and recover sessions the way the Tauri app does. The human wants the
Preview as their daily driver, and today every restart or reboot loses the conversations
(audit `plans/0109-gpui-cutover-audit/audit.md`, row #177, "Must").

1. **Restart resumes, Fresh starts new.** `session_restart(p, w, fresh=false)` resumes the worktree's
   conversation; `fresh=true` starts a new one and forgets the old one. Launch follows the same rule.
2. **A resume store.** It remembers each worktree's conversation and CLI.
3. **Recovery that reports and resumes.** When the session server dies, recovery restarts it (with the
   memory gate and backoff), relaunches the sessions that were live (each one resuming), and reports
   every phase through `daemon_recovery()` and `Event::DaemonRecovery`. Boot resume is reported the same
   way. `recovery_resume_now` does what the banner's button promises.
4. **A resume notice.** After a launch the pane shows whether it resumed, continued or started fresh,
   and whether it fell back.
5. **The live home, built and switched off.** The Settings toggle `live_agents` (off by default, behind
   its own confirm) lets Restart, Fresh and recovery launch agents in the user's real worktrees. It
   always refuses a lane the Tauri app has a live session in. The real-CLI launch itself (discovery,
   flags) is #184, which consumes this work.
6. **The per-pane recovery UI** at parity with React: the recovering and suspended overlays with React's
   copy, click-to-resume, and the Resume and Start fresh buttons, over two new per-pane Backend calls.
7. **The managed server restarts after a crash** (mock runs with `--terminals managed`, the only runs
   that use it).

All tests run on the sandbox.

## Where things stand (research, 2026-11-30)

**Tauri** (the parity target):
- `tauri/resume.rs` `ResumeStore::resolve` (`:258-327`) picks, in order:
  1. Fresh: clear the record, start fresh. The caller clears only when `fresh` is asked; a Fresh that
     the fallbacks reach clears nothing.
  2. The stored id, if it is for the same CLI and usable: the Claude transcript
     `<projects>/<encoded cwd>/<id>.jsonl` exists, an Antigravity `brain/<id>` exists, a Codex id is
     always usable, and every id passes `is_safe_session_id`.
  3. The registry id, unless the store has cleared that exact id.
  4. `Continue`: Claude only if the worktree has a transcript, Codex always, Antigravity never.
- `tauri/agent.rs` `build_agent_args_opts` (`:48-107`) builds the whole command line: Codex's `-c`
  update override, the autonomy flags, Codex's hook-trust flag, and the resume words:

  | CLI | Resume | Continue |
  |---|---|---|
  | Claude | `--resume <id>` | `--continue` |
  | Codex | `resume <id>` | `resume --last` |
  | Antigravity | `--conversation <id>` | `-c` |

- `next_fallback` (`:110-121`) steps down resume → continue → fresh when herdr's `agent.start` reports
  an early exit (`is_early_exit`). The stored id is **not** cleared on that path (`mod.rs:1076-1094`), and
  a Codex update screen skips the fallbacks (`:1077-1081`).
- The store is `keitora_tasks::LocalStore`'s `resume_sessions` table (`resume_observe` / `replace` /
  `get` / `clear`, `crates/keitora-tasks/src/local_store.rs:407-520`), at `<KEITORA_HOME>/herdr/resume.db`,
  keyed by (resolved project name, worktree). Ids come from herdr's integration hooks (`pane list`
  `agent_session`), transfers and Fresh.
- Recovery: `keitora_core::recovery::{machine, payload}` are shared. The driver (`tauri/recovery/driver.rs`)
  and the handle and gate (`tauri/recovery/mod.rs`) are Tauri-only. Skips: an agent the user quit or a
  terminated session is never resumed (`resume.rs:125-126`, `:167-168`; `reconcile.rs:452`).

**GPUI** (`be/`):
- `real.rs:1495-1511` drops `fresh`. Restart and Fresh both resume only a registry id (one a transfer
  imported, `real.rs:391-406`) and start fresh otherwise.
- There is no store: `set_resume_record` is a no-op (`sessions/pane_io.rs:282-285`, `flows/mod.rs:143-146`).
- **Nothing in the sandbox records a session id.** The fake agent writes no hook row and no transcript
  (`crates/keitora-sandbox-fake/src/main.rs`). GPUI installs no hooks. `reset_hook` blanks the row's
  `session_id` (`sessions/mod.rs:699-710`).
- The typed line is `"<sandbox>\bin\<cli>.exe"[ <word> <id>] & exit` (`term/sandbox_server.rs:758`,
  `:1418-1438`), so **an agent that exits closes its pane**.
  - `run_agent` waits up to 5 s for the pane to show the vetted fake (`pane_io.rs:32`, `:141-150`), else
    closes it: "the pane never ran …" (`sessions/mod.rs:612-618`).
  - `SessionHost` has `list()` but no process query, and `exited()` is server-level only
    (`sessions/host.rs:101-127`).
- The server's resume check (`resume_id`, `term/sandbox_server.rs:780-784`) accepts any
  `[A-Za-z0-9-]{1,64}` word, **including a leading `-`**.
- Every session action runs on one session worker (`real.rs:1097-1106`), so there are no per-key locks.
- `daemon_recovery` always reads healthy (`real.rs:1454-1457`), and `recovery_resume_now` is a no-op
  (`:1731-1733`). The server's exit only marks it down (`sessions/mod.rs:296-310`). Boot resume runs on
  the sandbox only, unreported (`:244-271`, `:323-336`).
- A pane the user's agent closed (`/exit`) goes unnoticed: `live` stays set, so it would be resumed.
- **Live:**
  - Live lanes refuse Restart and Fresh (`sessions/mod.rs:545-550`) and are never resumed (`:266-269`).
  - The terminal crate refuses agents on live outright (`term/sandbox_server.rs:1418-1424`), and
    `check_agent_path` requires `<sandbox>\bin` (`:917-938`).
- The mock records `fresh` but ignores it (`gpui/backend/src/mock.rs:4013-4035`). The contract doesn't
  test it (`contract.rs:354-417`). Nothing emits the model's `TransferEvent::ResumeNotice`
  (`gpui/model/src/transfer.rs:167-168`, `:369-378`), which only acts on a Codex transfer anyway.

## Scope

**In:**
- Extract the resume decision, the resume words and the fallback order from `tauri/` into keitora-core.
- Extract the recovery driver into keitora-core.
- The Tauri app moves onto both extractions with its behaviour unchanged.
- The backend surface: `Event::ResumeNotice`, the mock's resume semantics, and contract cases (resume vs
  fresh, recovery with a server).
- GPUI resume: the store, Claude ids observed from its transcripts, transfers recorded, Restart and
  Fresh, the early-exit fallback, noticing a quit agent, and the hardened per-CLI command-line grammar.
- GPUI recovery over `RecoveryMachine` on the session worker, with its gate; reported boot resume;
  `recovery_resume_now`.
- The app: the pane's resume line, and the recovery banner live on the real backend.
- The sandbox fake: Claude's fresh start / `--resume` / `--continue` behave like the real CLI over a
  sandbox transcript folder.
- Live agents: the Settings toggle and confirm, and the Tauri-lane refusal through #167's gate (tested).
  Built off by default. Until #184 lands, "on" still refuses agent launches with a pointer to it.
- The per-pane recovery UI and `recovery_focus` / `recovery_start_fresh` on the Backend (mock, real,
  contract). This is a second commit series.
- Restarting the managed server after a crash (mock + managed runs).

**Out (follow-ups, named in the report):**
- Antigravity: there is no sandbox fake, and today's refusal stays. The extracted args support it.
- The real-CLI launch on live lanes (#184): CLI discovery and vetting, `.cmd` shims, autonomy and
  Codex hook-trust flags on the typed line, the CLI dir on the pane's PATH. #184 is blocked on #167
  and #177.
- Capturing **Codex** ids from hook payloads. Nothing in the repo shows that a hook payload's
  `session_id` is what `codex resume <id>` accepts, so this waits until it is verified. Until then a
  Codex session resumes a transfer's id or `resume --last`. That is Tauri's Continue path, and it picks
  the newest Codex conversation in the worktree.
- Reading the Tauri app's `resume.db` on the live home. `--continue` / `resume --last` cover the gap
  (orchestrator).
- herdr's integration install in the sandbox.
- Tauri's keymap, reconcile and watchdog; GPUI keeps its flags, exit watch and `host.list()`.

## Architecture

```
            keitora-core (shared, host-agnostic)
  ┌──────────────────────────────────────────────────────────────┐
  │ resume::{ResumeDecision, ResolveInput, resolve, resume_words,│
  │          next_fallback, ResumeOutcome}                       │
  │ recovery::machine, payload (exist) + recovery::driver (moved)│
  │   Driver, Executor, ResumeRunner, GateView, Recorder         │
  └──────────┬────────────────────────────────┬──────────────────┘
             │                                │
    src-tauri (adapts,             gpui/backend-real (new)
    behaviour unchanged)             sessions/resume.rs    store, resolve, words
                                     sessions/recovery.rs  Executor + ResumeRunner (worker jobs), gate
                                     sessions/mod.rs       launch(fresh), fallback, quit, notices
                                     real.rs               trait wiring, live_agents
                                              │
                                     gpui/terminal sandbox_server.rs
                                       per-CLI grammar; live real-CLI vetting
```

## Technical design

### 1. Shared resume logic (keitora-core `resume`)

Move into a new `keitora_core::resume`:
- `ResumeDecision { Resume { cli, id }, Continue, Fresh }`;
- the pure core of `ResumeStore::resolve`, as `resolve(&ResolveInput) -> ResumeDecision`;
- `next_fallback`;
- `resume_words(cli, &decision) -> Vec<String>` (the table above).

`ResolveInput` holds `fresh`, `cli`, `cwd`, the stored `ResumeRow`, the registry id, and the Claude
projects dir and Antigravity brain dir (injected; the transcript helpers already live in
`keitora_core::transfer::transcript`). `resolve` does not clear anything: the caller clears the store
only when `fresh` was asked.

`build_agent_args_opts` moves whole, as `keitora_core::resume::agent_args(cli, &decision, &opts)`. It is
pure over the CLI, the decision, autonomy and hook trust. Tauri calls it unchanged, GPUI's sandbox uses `resume_words` only (Codex's `agent_args` output always begins with `-c check_for_update_on_startup=false`, which its grammar does not allow), and #184 calls `agent_args` for live lanes. Tauri's `ResumeStore` keeps its wrapper (observe, skip filter, degraded open),
calls the shared functions, and keeps its tests.

`ResumeOutcome { Resumed, Continued, Fresh }` plus `fell_back` is the notice payload.

The id rule: one rule everywhere, `is_safe_session_id` (keitora-tasks), which already requires an alphanumeric first character, so an id can never read as a flag and the Tauri app's behaviour is unchanged. GPUI's grammar (section 5) adds only a 64-byte cap; a longer stored id degrades to Continue.

### 2. Shared recovery driver (keitora-core `recovery::driver`)

Move `tauri/recovery/driver.rs` (`Driver`, the `Executor` and `ResumeRunner` traits, `ResumeReport`,
`ResumeDispatch`) and `GateView` (`tauri/recovery/mod.rs:37-51`, host-neutral) into
`keitora_core::recovery::driver`. The supporting types are already in keitora-core (`Generation`,
`ServerInstance`, `ReconcileOutcome`, `ServerStartHow`, `DeathEvent`, `SessionKey`, `HeadroomSnapshot`),
and keitora-core depends only on keitora-tasks, so there is no cycle.

What the move needs besides imports:
- A `Recorder` trait for the two lifecycle records the driver writes (`RecoveryPhase`,
  `RecoveryTiming`, `driver.rs:229`, `:243`). Tauri implements it over `lifecycle::record`.
- `FakeHeadroom` (cfg(test) in `src-tauri/src/headroom.rs`) moves to keitora-core's `test-support`.
- The driver tests that use `RecoveryGate`/`ServerGate` or `lifecycle::with_capture` stay in Tauri; the
  rest move.
- `Executor` stays a trait object.

The fallback, if the move needs more than this (recorded at sequencing after a dry read), is a GPUI
loop over `RecoveryMachine::step` / `next_deadline` with the same behaviour.

### 3. Backend surface

- A new `Event::ResumeNotice { project, worktree, outcome, fell_back }` (`gpui/backend`).
  - The app's `route_event` (`app/store.rs:265-302`) matches events exhaustively, so it gains an arm;
    pane events are routed in `app/pane_overlay_store.rs:147`, which carries the notice to the pane.
  - A new pane line renders the notice dim, with React's text (`src/lib/resumeNotice.ts:88-94`).
  - The model's `TransferEvent::ResumeNotice` keeps its Codex-transfer role and gets fed from the same
    event.
- **The mock** tracks one conversation per worktree:
  - a launch or restart with `fresh=false` resumes it (`Resumed`, or `Fresh` with no notice the first
    time);
  - `fresh=true` replaces it (`Fresh`).

  A notice is emitted only when `fell_back || outcome != Fresh` (Tauri's rule, `mod.rs:1155-1160`): a plain Fresh start emits none, as React shows no line for it.

  The mock tests that pin a restart's exact events (`mock_tests.rs:545`, and any others found at
  sequencing) are updated.
- **Contract `Subject`** (`contract.rs:60-71`) gains an optional `crash_server` capability:
  - the mock's flips its server down;
  - the real backend's calls the sandbox `FakeHost::crash`, with the zero-backoff `RecoveryParams` and
    fixed headroom injected through `RealBackend::with_parts` (section 6).

  Every `Subject::new` caller is updated.
- **`FakeHost` grows to model what the cases need** (`be/sessions/fake.rs`). Today `run_agent` only
  records an image (`:219-245`) and every start reports pid 4242 (`:75`, `:177`). With this change:
  - a fresh Claude run writes a new `<uuid>.jsonl` into the sandbox's Claude projects folder for the
    pane's cwd;
  - a `--resume <id>` whose transcript is missing, or a `--continue` with none, removes the pane
    (early exit);
  - a test call can remove a pane (agent quit);
  - each start reports a new pid.
- **On a real sandbox server** (`crates/keitora-sandbox-fake/tests/real_server.rs`, which runs only when
  `KEITORA_TEST_HERDR_BIN` names a built fork, in a temp sandbox with `HERDR_*` cleared):
  - herdr drops a pane once its `& exit` shell ends (this gates the early-exit design);
  - a real early exit and fallback, end to end.
- **New contract cases.** On the real backend they run under `launches: #[cfg(windows)]` and are met
  with the Claude fake:
  1. A launch, then a Restart, resumes the launch's conversation (`ResumeNotice` `Resumed`).
  2. Fresh starts a new one, and the next Restart resumes the new one.
  3. Restarting a terminated session is refused (exists) and isn't resumed by recovery.
  4. With a server, a crash walks Down → Restarting → Resuming → Healthy. The live sessions are
     resumed, `resumed` is counted, and it is reported through both `daemon_recovery` and
     `Event::DaemonRecovery`.
  5. `recovery_resume_now` ends a wait: the injected headroom starts starved, so the machine waits in
     AwaitHeadroom until `UserResumeNow` (`machine.rs:1403-1407`). The mock's `crash_server` takes
     the same "starved" knob into its existing waiting phase.
  6. A launch right after boot is admitted (the boot episode has settled; section 6).
- `recovery_is_quiet_without_a_server` and `launch_terminate_restart_follow_the_mock` keep passing.

### 4. GPUI resume store and capture

`be/sessions/resume.rs` wraps a `keitora_tasks::LocalStore` on `resume.db` in the home's `herdr_home`,
the folder `sessions.json` already lives in (`FlagStore::open`):
- sandbox: `<sandbox>\herdr\resume.db`;
- live: `<data>\live-herdr\herdr\resume.db` (`signoff.rs:49`, `:62`). This is the Preview's own file,
  never the user's `KEITORA_HOME`.

It is created on demand. The key is (resolved project name, worktree), as in Tauri: `target_in` already
refuses two projects that resolve to the same name (`sessions/mod.rs:432-441`), and a renamed project
orphans its rows, as in Tauri.

How ids get in:
- **Claude: observed from its transcripts at resolve time.**
  - Before every resolve **of a Claude session** (Restart, Launch, recovery and boot resume; never before a
    Codex resolve, where it would reset a Codex row and its cleared id), the layer reads the newest
    non-`agent-*` transcript in the pane's Claude projects folder for the worktree's cwd, using
    `keitora_core::transfer::transcript::pick_jsonl` and `session_id_from_jsonl`.
  - It feeds that id to `resume_observe`, tagged Claude, with `agent_present = true`, `source =
    "transcript:claude"`, and the file's mtime in milliseconds (a second `stat`; `pick_jsonl` returns
    only the path) as `observed_at_ms`. Newest wins (`local_store.rs:431`), so a transfer's
    `resume_replace` (stamped now) beats older transcripts but not a later conversation.
  - `resume_observe` already keeps the newest, never re-accepts a cleared id, and resets the row on a
    CLI change.
  - Why: a Claude id written once at launch goes stale after `/clear`, a resume that forks, or a new
    conversation in the pane. `transcript.rs:153-155` says exactly this, and Tauri avoids it by always
    observing herdr's live `agent_session`. The newest transcript in the worktree is GPUI's equivalent
    of that observation.
  - It needs no hooks and works the same on both homes. On live, #167's gate keeps a worktree the Tauri
    app runs out, so the newest transcript there is the Preview's own.
  - Known edge (same as Tauri): after Fresh, until the new conversation has written its transcript,
    the old id is cleared and so never re-accepted, and `resolve` lands on Continue. Real Claude's
    `--continue` then picks the newest transcript, which may be the old conversation. A unit test pins
    the decision.
- **Transfers:** `PaneControl::set_resume_record` (both no-ops today) writes `resume_replace` /
  `resume_clear`, as Tauri's `set_resume_record` does.
- **Fresh:** first the transcript observation, then `resume_clear`, then the launch, so the id cleared is
  the conversation the user saw last (after a `/clear` too), and it is never re-accepted. A unit test
  pins the `/clear`-then-Fresh case.
- **Codex:** transfer ids only (see Out).

How a launch reads it:
- `launch_target` → `agent_for` builds a `ResolveInput` from the store row, the registry id
  (`State::agent_target`, read-only), the cwd, and the Claude projects dir of the pane's own agent home.
  - On the sandbox that is `<sandbox>`'s Claude home: the same folder the fake writes.
  - On live it is the user's.
  - In `real_account` mode it is the app's own home (`term/sandbox_server.rs:663-700`), named
    explicitly at sequencing.
- It asks `resolve`; the decision becomes `resume_words`.

### 5. Launch, Restart, Fresh, fallback, quit

**Fresh is threaded through.** `real.rs` passes `fresh` down through `Sessions::launch(.., restart,
fresh)` → `launch_target` → `agent_for`.

**`ResumeArg` becomes `AgentArgs`.** It is a typed tail per CLI, built from `resume_words` and, on live,
the user's launch flags (section 7).
- The server parses the typed tail against an **exact grammar per CLI**, keyed on the exe's stem. Both
  `run_agent`'s line builder and the typed-line check `quoted()` (`term/sandbox_server.rs:762-779`,
  used at `:813`, tests at `sandbox_server/tests.rs:773-783`) change:
  - Claude: `[--resume <id> | --continue]`
  - Codex: `[resume <id> | resume --last]`
- On live, the user's allowed launch flags come first (section 7).
- Anything else is refused. Every id passes the shared id rule, so a leading `-` is refused. That is
  pinned by a test, along with every `cmd.exe` metacharacter. Widening the character set to `_` is safe
  for `cmd.exe`.

**Early exit**, defined against what the host can see. The pane's shell ends when the agent exits
(`& exit`); a `real_server.rs` test first proves that herdr then drops the pane from `pane list`, and
that test gates this design. The two cases:
- (a) the pane was seen running the agent, then is missing from `host.list()` within
  `EARLY_EXIT_WINDOW` (2 s; shorter under `cfg(test)`); or
- (b) it was never seen, and the pane is gone. `wait_seen` gains a `Seen::Gone` result (a
  `host.list()` without the pane), so (b) returns at once instead of waiting out `SEEN_CAP`.

The window applies only after a Resume or Continue, never after a Fresh launch, so an ordinary launch
pays nothing. Claude's Resume is already pre-checked by `resolve` (the transcript exists), so in
practice the window mostly guards Continue and Codex ids.

On live, `reset_hook` is sandbox-only (`sessions/mod.rs:649-651`), so the retry there is close → create.

On an early exit after a Resume or Continue:
- the layer relaunches one step weaker (`next_fallback`) on a **fresh pane**, going back through
  `close` → `reset_hook` → `create` → re-vet the exe (the `VettedExe` is consumed);
- the notice carries `fell_back`;
- the stored id is **not** cleared, as in Tauri, so a slow start never bans a good conversation;
- a Codex update screen (the existing `watch_prompt`) skips the fallbacks, as in Tauri.

Every other failure keeps today's errors.

**Agent quit.** A session-worker job (scheduled by the overlay poll, which itself runs on the general
worker, `real.rs:1112-1116`) notices a bound pane missing from `host.list()` that the layer didn't
close.
- It counts as a quit only if the binding's generation and the server epoch are unchanged since the
  launch.
- A `list()` error counts as "unknown", never as "quit". It clears the flag's `live`, as an "agent quit", so neither recovery nor boot resumes it. A later
Restart still resumes its conversation, as in Tauri.

**The sandbox fake** (`crates/keitora-sandbox-fake`) works over `<claude projects>/<encoded cwd>/` in its
sandbox's own Claude home (never a real home):
- a fresh `claude` creates a new `<uuid>.jsonl` and runs. This is a documented simplification: real
  Claude may write it only after the first message. The "Fresh before any message" edge is pinned by a
  `resolve` unit test instead;
- `claude --resume <id>` exits 1 at once with "No conversation found with session ID: <id>" when the
  file is missing, else runs;
- `claude --continue` exits 1 when the folder has no transcript, else runs;
- Codex `resume <id>` / `resume --last` keep running (Tauri: Codex ids are always usable).

This makes resume, fallback and recovery deterministic on the sandbox.

### 6. Recovery on the session server

`be/sessions/recovery.rs` implements the shared `Executor` and `ResumeRunner`.

**Threads.** Host calls that recovery makes run as jobs on the session worker (a single FIFO thread,
`real.rs:745-783`), so they are serialized with the user's session actions. The driver uses
`ResumeDispatch::Inline`, and each `Executor`/`ResumeRunner` call submits a worker job and waits for it.

Rules that keep this deadlock-free:
- **No worker job ever waits on the driver.** Worker jobs only *send* events to it.
- `daemon_restart` doesn't run as a worker job. It sends `UserRestart` from the calling thread and
  awaits the driver's reply. During Restarting, Reconciling or Resuming the machine ignores
  `UserRestart` (`machine.rs:647-653`), so `daemon_restart` returns a refusal then ("the session server
  is recovering") rather than waiting.
- **Exceptions, called out:** transfer threads close panes through `PaneControl::kill` →
  `Sessions::release` (`sessions/pane_io.rs:247-258`, `flows/transfer.rs:84-103`), and write the store
  through `set_resume_record` (`keitora-core/src/transfer/flow.rs:94-100`). The store sits behind a
  `Mutex`; the transfer's pane close stays as it is today, under the transfer hold that recovery
  respects (`TransferLock`).

| Executor method | GPUI implementation |
|---|---|
| `sample_headroom` | `SystemHeadroom`; injected in tests |
| `start_server` | worker job. With `stop_first` (a `UserRestart`, `machine.rs:247-250`): `host.stop()`, clear the map, mark stopped. Then `host.start()` and the existing exit watch. `ServerInstance` is the host's pid with `start_time` set to a per-`Sessions` start counter, so two starts never compare equal even when a fake host reuses a pid (`machine.rs:765-767` drops a death equal to `last_dead`) |
| `reconcile(generation, ..)` | worker job: `host.list()` against the flags. A restarted server keeps no panes, so it returns `NewGeneration { to_resume }`, sorted (`server.rs:106-112`): every flag that is live, not terminated and not quit, **and** on the sandbox home, or on the live home only with `live_agents` on. This one filter serves boot and every death |
| `resume_runner` | worker job, porting Tauri's runner contract (`tauri/mod.rs:1679-1730`) |
| `emit` | stores the snapshot `daemon_recovery()` returns, and emits `Event::DaemonRecovery` |
| `notify` | a no-op: backend-real has no notification path, and the banner carries it. Named as a follow-up |

The runner contract, ported from Tauri:
- skip a key whose generation moved on;
- `Cancelled` for a terminated or quit key;
- `AlreadyRunning` when the key is already bound in this server generation (so a user Launch that ran
  first is never closed and replaced);
- `ResumeMode::Fresh` clears the row first;
- the outcome is reported as `Resumed`, `Continued`, `StartedFresh` or `Failed`
  (`machine.rs:126-141`), with `load_related = fell_back || timed_out`.

**Generation.** The machine copies the generation from the death or user-restart event and stamps the
queue with it (`machine.rs:769`, `:972`, `:1462`); `ServerStarted` carries none. So, as in Tauri
(`tauri/mod.rs:391`, `:3226-3232`), `Sessions` bumps its server generation **when the server goes**:
in `server_gone`, on a user restart, and at boot, before sending the event. (`Server.epoch` also bumps
on stop and isn't reused.)

The machine's inputs:

| Input | GPUI source |
|---|---|
| boot | `host.start()` stays the worker's first job. Then `BootRecovery { generation: <bumped>, live: Some(instance), bypass_gate: true, owed: 0 }` goes straight to reconcile (`machine.rs:1508-1528`); the owed keys come from `reconcile`. `boot()` no longer calls `self.resume(s)` (`sessions/mod.rs:267-269`), or boot would resume twice. If `host.start()` fails, `BootRecovery { live: None, bypass_gate: true }` hands the retries to the machine. `wait_for_sessions()` now waits until the boot episode settles (Healthy, AwaitHeadroom or Paused, read from the published `GateView`), so a launch right after it is admitted (`real.rs:1088-1094`, `real_tests.rs:32-33`) |
| server death | `watch_exit` → `server_gone`: bump the generation, then a `DeathEvent` |
| Settings → Restart | `UserRestart` (above) |
| `daemon_shutdown` | `ExplicitStop` (`machine.rs:663`, `:1535-1547`); `stop_all` sends no machine event (it closes panes and the server keeps running; the runner answers `Cancelled` for keys whose `live` flag it cleared) |
| `recovery_resume_now` | `UserResumeNow` |
| `session_terminate` | `Cancel(key)` |
| a project's removal | `CancelProject` |
| a transfer hold | `TransferLock`, sent from `Holds::hold` and its `Drop` (`flows/mod.rs:96-117`) |

`UserFocus` and `UserStartFresh` are fed by the new Backend calls (section 9). `Observed` is not fed.

**The gate** follows Tauri's admit rules (`tauri/recovery/mod.rs:83-118`), over the `GateView` the driver
publishes (phase, `inflight`, `settled`, `driver.rs:176-179`):
- Outside Healthy, a user launch or restart is refused with "the session server is recovering". In
  Paused it gets Tauri's distinct `GateRefusal::Paused` text.
- A user launch or restart has no exceptions (Tauri's `admit(None)`). The settled-key exception applies only to actions on a live session such as closing a pane (`admit_session`); the driver's own launches do not pass the gate.
- **Terminate always** persists the terminated flag and sends `Cancel(key)` first (as Tauri, `mod.rs:2983-3007`), so it drops its `require_up`; only closing a pane is gated.
- The check sits at the `Backend` entry points in `real.rs`. The runner's own launches are worker jobs
  that don't pass through it.

**`AlreadyRunning`** means `map.get(key).is_some() || map.pending(key)`, checked on the worker after the
runner's generation skip. `Binding.gen` counts one key's launches, not server generations
(`map.rs:18-19`), but every path that bumps the server generation clears the map first (`server_gone`
`:307`, `shutdown` `:804`, `restart_daemon` `:818`, and the new `stop_first` start), so no new field is
needed.

Serial resumes cost up to `SEEN_CAP` (5 s) each, plus `EARLY_EXIT_WINDOW` only after a Resume or
Continue. That is acceptable for a handful of lanes and is reported.

`RecoveryParams::from_config` reads the same recovery settings as the Tauri app.
`RealBackend::with_parts` gains an injection point for `RecoveryParams` and the headroom source, so
tests (and the contract subject) use zero backoff and a fixed headroom.

### 7. Live home (`live_agents`)

The orchestrator's decision: built **off** by default, as a Preview Settings toggle next to #167's
real-projects toggle, behind its own confirm. The confirm says that Restart, Fresh and recovery launch
agents in your real worktrees. The human turns it on at install time.

- **Setting.** `live_agents`, stored in #167's `preview.json` under its own key through `StateFile::load_live_agents` / `save_live_agents` beside `load_real_projects` (`app/state_file.rs:176-186`). The drawer switch is in `app/settings/preview.rs` under #167's switch; it is pre-read in `main.rs` (`:226-231`) with #167's opt-in, has its own confirm, and needs "restart to apply".
- **It applies only in real-projects mode** (`SessionMode::LiveShell` with `scope: None`, #167). The
  live smoke lane stays plain shells with the inert environment, and plain live has no sessions.
- **Off:** live Restart and Fresh stay refused with today's message; boot and recovery relaunch nothing.
  Recovery still restarts and reports the live server; the banner says the lanes need relaunching.
- **On:**
  - Restart, Fresh, boot resume and recovery resume run the user's real CLIs with the same resume
    logic.
  - Every new pane in a live lane already passes #167's `LiveGate::shared` inside
    `SandboxServer::create`: the user's Keitora herdr is verified running and has no pane in or above
    the worktree. **So a lane the Tauri app has a live session in is refused before anything runs.**
  - Tests cover that refusal at the session layer (the fake host's create returns the gate's refusal:
    no agent launched, no store write, no notice, and the error surfaces) and at the terminal layer with
    #167's `live_fake::FakeLive`.
- **The real-CLI launch is #184, behind a seam.** `LiveAgentLauncher` (new): `can_launch()` and `exe_for(cli, lane)`. Production returns `can_launch() == false` and the refusal "agent launches on live lanes need #184's real-CLI launch"; tests inject a fake exe. #184 implements the production launcher (discovery and vetting, `.cmd` shims, the autonomy and hook-trust flags, the typed-line grammar). The launcher is asked before any store write, so a refused launch writes nothing; a create the gate refuses afterwards leaves the observation and a Fresh's clear standing, as in Tauri. `reconcile` includes live lanes only with `live_agents` on and `can_launch()` true, so until #184 live lanes are never queued and episodes do not fail. When live lanes were skipped, the snapshot says "your live lanes need relaunching" (reason code `live_lanes_need_relaunch`). The resume decision, the store, the observation and recovery are already home-agnostic, so
  #184 only supplies the exe and the flags.
- **Hooks on live.** In real-projects mode the panes carry the user's own Keitora variables (#167), so
  the agents' hooks write the user's task DBs, as with the Tauri app. That is expected, and is the
  reason for the toggle.
- **Dependency.** #167 has landed (`LiveGate::shared`, `SessionMode::LiveShell { lanes, scope }`, the real-projects switch). The live stage is still sequenced last.

### 8. App

- **The resume notice:** `Event::ResumeNotice` → `route_event` (`app/store.rs:265-302`) and the pane
  route (`app/pane_overlay_store.rs:147`) → a new dim pane line with React's text
  (`src/lib/resumeNotice.ts:88-94`). The model's `TransferEvent::ResumeNotice` is fed from the same event
  for its Codex-transfer role.
- **The recovery banner:** already built against the mock (`app/banners.rs:109-145`, `:248-251`,
  `:417-427`). It goes live as soon as the real backend emits. One app test runs it over the sandbox
  fake host.
- **The `live_agents` toggle:** the Settings drawer, beside #167's real-projects toggle, with its own
  confirm (section 7).

### 9. Per-pane recovery UI

GPUI never sets `Status::Recovering` or `Status::Suspended` (`app/focus/overlay.rs:106-110`), and the
suspended overlay has no buttons or click handler. Port React's per-pane states and copy
(`src/components/TerminalPane.tsx:2146-2195`, `src/lib/recovery.ts:30-58`).

**The state**, from the `DaemonRecovery` snapshot (`recoveryPaneState`, `recovery.ts:30-41`):
- the key's queue item is `suspended` → Suspended;
- otherwise it is settled this episode and the phase isn't Paused → none;
- otherwise any non-Healthy phase → Recovering.

It lives as a pure function in `gpui/model/src/recovery.rs` beside `banner_visible`, with unit tests.

**The copy** (`recoveryPaneMessage`, `recovery.ts:44-58`):

| Condition | Message |
|---|---|
| item resuming | "Resuming your conversation…" |
| item queued | "Waiting for its turn to resume…" |
| no item, phase Down or AwaitHeadroom | "Waiting for memory — your session will resume automatically" |
| phase Restarting or Reconciling | "herdr is restarting — your session will resume automatically" |
| phase Paused | "Recovery paused — use “Resume now” above" |
| otherwise | "Recovering…" |

**The actions:**
- Recovering shows "Start fresh conversation".
- Suspended shows "Resume" and "Start fresh conversation", and a click on the pane itself resumes, as
  React does.
- Start fresh goes through #176's confirm.

**Backend:**
- `recovery_focus(project, worktree)` → the machine's `UserFocus` (moves the key to the front and
  resumes a suspended one).
- `recovery_start_fresh(project, worktree)` → `UserStartFresh`.
- The mock implements both over its queue.
- Contract cases: focus resumes a suspended key first; start fresh resumes it with `ResumeMode::Fresh`
  (the store row is cleared; no notice for a plain Fresh, and the next Restart reads Resumed with the new conversation).

**The app:** `overlay.rs` / the pane's status derive from the snapshot; the buttons and click call the
backend; GPUI component tests cover each state's copy and buttons.

### 10. The managed server after a crash

The managed server (`keitora_terminal::managed`, `<data>\herdr`) runs only in mock runs with
`--terminals managed` (`uses_preview_server`, `app/focus/sandbox.rs:78`). A real-backend run has one
server, the session host, which section 6 already recovers (confirmed with #167). Today the managed
server's exit is only noticed (`app/focus/managed.rs:109-127`).

- An app-side `Executor` over the shared driver:
  - `start_server` = `managed::ensure` (the same exact-build gate);
  - `sample_headroom` = `SystemHeadroom`;
  - `reconcile` returns nothing to resume; whether a pane source reconnects to a restarted server is **verified** by a real-server test (fallback: close and reopen the scratch panes after the restart);
  - `emit` drives the Recovering overlay with `recovery_pane_message` (no new text).
- Death comes from `watch_exit`. The machine's backoff and crash-loop limit apply, and after the limit
  the overlay keeps today's message.
- `ManagedQuit` (the update path) sends `ExplicitStop`, so an intended stop is never restarted. `stop_installed` runs in another process and cannot; if the app is still running, `ensure` fails the build gate once the bundled build is gone, and the backoff and crash-loop limit end the restarts.
- Tests: the managed module's existing `ManagedOps` fake (`term/managed.rs`) drives a crash, a restart
  and a crash loop.

## Dependencies

- #176 (confirm before Restart/Fresh/Terminate) has landed.
- #167 (tibs) has landed (rebase onto `a964a585`).
- #184 (real-CLI launch on live lanes) is blocked on #167 and #177 and consumes `resume::agent_args`. Expect conflicts in `be/sessions/mod.rs`, the
  overlay, `real.rs` and `term/sandbox_server.rs`; tibs has the list.
- The `src-tauri` suite stays green through both extractions.

## Risks

| Risk | Mitigation |
|---|---|
| The extractions touch the shipping Tauri app | Move code without changing it; keep its tests; run the full `src-tauri` suite at each extraction; one stage each |
| Early-exit timing (a slow start read as an exit, or the reverse) | The definition is pane-based; the fake is deterministic; the stored id is never cleared on a fallback |
| The `cmd.exe` typed line | An exact grammar per CLI; ids can't start with `-`; metacharacter tests |
| Recovery fighting the user | Every host action is a job on one worker; a gate during restart; `restart_daemon` goes through the machine |
| Recovery loops | The machine's backoff and crash-loop limit |
| Live launches in the wrong place | Off by default; #167's gate on every pane create; real-projects mode only |
| Merge with #167 | Live branches are shape-agnostic; the live stage waits for #167 |

## Open questions (for sequencing)

1. Extract the driver, or run a GPUI loop over `RecoveryMachine`? Decided after a dry read of the move.
2. `UserFocus` and `UserStartFresh` are wired (section 9); `Observed` busy lists are left unfed unless a
   Backend call matches. This is confirmed at sequencing.
3. The Claude projects dir in `real_account` mode.
4. If herdr keeps a pane after its shell exits (the `real_server.rs` check fails), early exit falls back
   to (b) only, read from the pane's processes; decided at implementation from that test.

## Complexity

**Large:** keitora-core, src-tauri, gpui/backend, backend-real, terminal, app, and the sandbox fake; two
extractions out of the shipping app; new systems (store, fallback, recovery, live launches). All stages
run. Fracture splits along five boundaries:
- the shared extractions;
- the backend surface and contract;
- GPUI resume (store, fallback, fake);
- GPUI recovery;
- the live home and app.

## Refinement log

- **R1 — adversarial review (2026-11-30), 4 blockers and 9 should-fixes, all taken:**
  - **Capture:** nothing filled the store on the sandbox. The fix then was Claude choosing its id at launch
    (`--session-id`, superseded in R2), the fake writing transcripts, and Codex hook capture deferred
    until verified.
  - **Early exit:** "early exit" was indistinguishable from "never ran", so it is now defined on the
    pane list, with a fresh-pane retry.
  - **Concurrency:** recovery would race user actions, so it now runs as worker jobs with a gate, and
    `restart_daemon` becomes `UserRestart`.
  - **Args:** the shared args collided with the allowlist, so only the resume words are shared and the
    grammar is exact per CLI.
  - **Ids and Tauri behaviour:**
    - ids may start with `-` today; now refused;
    - "clear on failure" was wrong; Tauri doesn't;
    - `cwd` was missing from the resolve input;
    - the Codex update screen skips the fallbacks.
  - **Trust rule:** moot, because hook capture is out.
  - **Driver extraction:** it needs a recorder, `FakeHeadroom` moved, and some tests kept in Tauri.
  - **Recovery inputs:** the generation source, `UserRestart`, `Cancel` and `TransferLock` are now
    defined.
  - **Agent quit:** now noticed from the pane list.
  - **App:** the event match is exhaustive, so a new pane line is needed, and the mock tests are updated.
  - **Live:** the terminal crate refused agents and the store path was wrong; both are now scoped and
    fixed.
- **R2 — adversarial review (2026-11-30), 3 blockers and 9 should-fixes, all taken:**
  - **Claude ids:** an id written once at launch goes stale after `/clear` or a fork
    (`transcript.rs:153-155`), so Claude's id is now observed from the newest transcript at resolve
    time, and `--session-id` is dropped.
  - **Generation:** it was bumped at the wrong time, so every resume would have been skipped. It is now
    bumped when the server goes, as in Tauri.
  - **Contract on `FakeHost`:** its cases couldn't pass, so `FakeHost` now models Claude's transcripts,
    early exit and quit, with a distinct pid per start, and `real_server.rs` covers the real pane
    closing.
  - **Threads:** not every host call was on the worker. The transfer-thread exception is now stated,
    the store is behind a `Mutex`, and quit detection is a worker job.
  - **Runner and gate:** Tauri's runner contract (`AlreadyRunning`, `Cancelled`, generation skip) and
    its admit rules are ported.
  - **Deadlocks and boot:** `daemon_restart` sends from its caller and is refused mid-recovery; boot
    keeps `host.start()` first, then `BootRecovery { live: Some }`; `ExplicitStop` is added.
  - **Early exit:** gated on a real-server test; `Seen::Gone` returns at once; the window applies only
    after a Resume or Continue.
  - **Live vet:** the path comes through the backend's discovery, and `.cmd` shims get a weaker seen
    rule.
  - **Smaller fixes:** `quoted()` is named in the grammar work, `notify` is dropped, the injection
    point for recovery params and headroom is added, and the nits are taken.
- **R3 — consistency and blocker check (2026-11-30), 1 blocker and 9 should-fixes, all taken:**
  - **Boot and the gate:** a launch right after boot could be refused, so `wait_for_sessions()` now
    waits for the boot episode to settle.
  - **Terminate:** it always cancels; only the pane close is gated.
  - **Live recovery:** the `live_agents` filter moved into `reconcile`.
  - **Case 5:** it needs a starved headroom.
  - **Id rule:** (corrected in R4: one rule, `is_safe_session_id`, already first-character alphanumeric, plus GPUI's 64 cap).
  - **Transcript observation:** Fresh observes before it clears; observation is Claude-only; the
    observe arguments are named.
  - **`AlreadyRunning`:** it uses the map, which every server-generation bump clears.
  - **Boot:** the event is spelled out exactly, the double resume is removed, a failed start is handed
    to the machine, and `stop_first` is honoured.
- **Scope additions (orchestrator, after R3):**
  - restart a crashed managed server (section 10; tibs confirmed a real run has only the session host);
  - the per-pane recovery UI with `recovery_focus` / `recovery_start_fresh` (section 9, a second commit
    series);
  - the real-CLI live launch is #184, and `agent_args` is extracted whole for it (approved).
- **R1 — orchestrator decisions:**
  - `live_agents` is off by default, as a Settings toggle with its own confirm;
  - it refuses a lane the Tauri app runs, using #167's gate, with tests;
  - the live store is the Preview's own;
  - reading the Tauri store is a follow-up;
  - Antigravity is out.
- **R1 — tibs:** #167 keeps the refusals and #177 lifts them. Use `LiveGate::shared` (it runs on every
  live pane create) and `StateFile` keys plus the shared confirm.
- **R4 — fracture findings (2026-11-30), from splitting this proposal into `01`-`06` and checking it against the tree (rebased onto
  `a964a585`, #167 landed). Resolved by the planner, applied in the six docs:**
  - **Driver extraction:** the handle (`RecoveryHandle`, `PayloadReader`, `TransferGuard`, `Parked`, `controller`, `recording_handle`) moves too;
    `controller` returns `Arc<RwLock<GateView>>`.
  - **Notices:** a plain Fresh emits no notice (Tauri's `fell_back || outcome != Fresh`); contract cases assert the row is cleared and the
    next Restart reads Resumed.
  - **Args and ids:** the sandbox uses `resume_words`, not `agent_args`; one id rule (`is_safe_session_id` plus a 64 cap in GPUI).
  - **Gate:** a user launch or restart has no exception; `ExplicitStop` is for `daemon_shutdown` only; terminate drops `require_up`.
  - **Test seams:** `sessions::fake`, `with_parts` and `SessionTuning` are gated under `test-support`; the poll wiring for agent quit is new.
  - **Live:** `LiveAgentLauncher` seam (asked before any store write); `reconcile` never queues live lanes until #184; a banner line says the lanes need
    relaunching.
  - **Managed server:** the "panes reattach" claim becomes a gating real-server verification with a close-and-reopen fallback; the Recovering
    overlay is reused; `stop_installed` cannot send `ExplicitStop`.
