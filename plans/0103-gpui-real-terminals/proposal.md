# 0103 — real terminals on the real backend (sandbox only until sign-off)

**Task:** #103 (R1, P6). **Branch:** `llm/andrew/keitora/0103-gpui-real-terminals` from
`gpui-poc@1c9d4516`. **Research:**
- `research/gpui-terminals.md` (*gt §n*);
- `research/tauri-lifecycle.md` (*tl §n*);
- `research/guards-and-e2e.md` (*ge §n*).

**Human gate (R1).** This task ends at `review_gate`. Nothing touches live data. `--live-home`
stays refused with real terminals until the human signs off, using `signoff.md`.

## Goal

On `--backend real --sandbox <dir> --terminals managed`, a lane's session runs in a pane on a
keitora-herdr server that belongs to **that sandbox**. Its output reaches the pane through
`ByteStream::pump`, the existing path, and the eager present is untouched. The session can be:
- launched, terminated, restarted, and resumed at startup;
- stopped with the rest by stop-all;
- stopped with the server by daemon shutdown.

All four mutating actions refuse any server that isn't the sandbox's own, and tests prove it.

## What exists (gt, tl, ge)

**The GPUI app today**
- Panes run plain shells on a managed or isolated server the app owns (`workspace create`, on a
  fixed allowlist with no `agent start` and no `--env`).
- `RealBackend` knows nothing about any server. `session_launch`, `session_terminate` and
  `session_restart` answer not-yet. `stop_all_sessions` and `daemon_restart` refuse.
- `daemon_shutdown` isn't on the `Backend` trait at all.
- `--backend real` forces `--terminals mock` (`cli.rs:1036`).

**#126's managed server**
- It runs detached, with no Job.
- Its home is the preview app's data folder, not the sandbox.
- Panes inherit the app's `KEITORA_HOME` and `KEITORA_CONFIG_HOME`, so hooks would write live
  task DBs.

**The Tauri engine (about 33k lines)**
- It isn't in core.
- It has **no "is this server ours" check**: Tauri's shutdown stops whatever answers its socket
  (tl risk). The GPUI side must not reuse that shape.

## Design (gt §5, adopted with the decisions below)

1. **`SessionServer`** (in `keitora-terminal`) is the only way to send session calls.
   - **Constructor:** only `SessionServer::for_sandbox(&Sandbox, &LiveHomes, bin)`. Its home is
     `<sandbox>\herdr`. It refuses a home that is under any live home, the preview data folder,
     `%USERPROFILE%\.herdr` or the bundled folder, or that is outside the sandbox marker folder.
     The pipe name differs from the live and preview names.
   - **Calls:** typed only, on a separate allowlist:
     - `workspace create --cwd <p> [--env K=V]…`;
     - `pane close`, `pane list`;
     - `status server --json`;
     - `agent start …` only if the fork supports it (P1 prototype).
   - `HerdrTarget` and `LiveReadOnly` can't build any of these calls.
   - **Ownership:** before every mutating call, the server's pipe PID must run the bundled or
     pinned image, and its `ServerInstance { pid, start_time }` must equal the one recorded at
     `ensure`. A mismatch refuses with `Unavailable("not the sandbox's server")` and makes no
     herdr call.
   - **Lifetime:** a kill-on-close Job, so a sandbox run never leaves a server behind (this also
     covers the Job-teardown guard, ge gap 2). A test covers resume across a server restart
     within one app run.
2. **The app builds the server once and hands it to both sides.**
   - `RealBackend::new(.., Some(server))` gets it; `Home::live` and mock terminals get `None`,
     keeping today's refusals.
   - The focus shell gets a source over the same server that **attaches to the backend's
     pane** instead of creating one.
   - `cli.rs` allows exactly `(real + sandbox) × (mock | managed)`. Still refused: `--live-home
     × managed`, and real × isolated-patched.
   - `--stop-managed-server` honours `--herdr-patched-bin` (ge gap 3).
3. **Session actions in `gpui/backend-real/src/sessions.rs`**, on the worker. They follow the
   mock's semantics and Tauri's orderings (tl):
   - **launch:** resolve the worktree from the filtered sandbox registry, and refuse a path
     outside the sandbox. Then:
     - clear the terminated flag;
     - resolve the agent from the sandbox's `bin`;
     - create the pane with cwd = the worktree and env = the sandbox's shell env;
     - record `key → (pane, terminal, gen)`;
     - emit `SessionsChanged`.
   - **terminate:** persist the terminated flag first, then close the pane.
   - **restart:** refused when terminated; otherwise close, then launch.
   - **resume:** at startup, list the panes, reconcile the keymap, and relaunch the keys that were
     live and not terminated. The resume ids use `ResumeStore`, **extracted into `keitora-core`**
     (R2: extract, don't rewrite); its DB is `<sandbox>\herdr\resume.db`.
   - **stop_all_sessions:** close this server's panes only, mark them offline, and tell the
     rail.
   - **`daemon_shutdown`:** a new trait method with mock and contract. It runs `server stop`
     after the ownership check, then a pause gate holds until `daemon_restart` runs `ensure`
     again.
   - `daemon_status`, `daemon_stats` and `daemon_list_sessions` come from the server's status and
     the keymap.
4. **Hooks.**
   - Each pane's env carries the sandbox's `KEITORA_HOME` and `KEITORA_CONFIG_HOME`, plus #126's
     `HERDR_BIN_PATH` and PATH prepend.
   - A launch whose env lacks them, or points outside the sandbox, is refused.
   - Writing an agent's hook config is skipped on the sandbox. There's no global agent config
     write; the sandbox agent is a fake.

## Decisions

- **D1 — A narrow GPUI session driver.** It doesn't extract the Tauri engine (P4 slices, ADR
  0001). Only `ResumeStore` and the pure launch pieces move to core.
- **D2 — Ownership is typed and checked per call.** It is the hard rule for this task, and the
  reason not to reuse Tauri's shutdown.
- **D3 — The sandbox agent is a fake agent shell in `<sandbox>\bin`.** No real CLI, tokens or
  global hook config. The E2E's "agent shell" is exactly that. A real agent CLI is part of the
  human's sign-off run.
- **D4 — Kill-on-close Job** until sign-off (ge gap 2).
- **D5 — Prototype first (P12):** does keitora-herdr take `workspace create --env` and
  `agent start`? The answer decides whether a launch is `workspace create` with the agent as its
  command and env, or `agent start` in a created pane. Verdict on a `prototype/` branch, run
  only on an isolated server under the guards.

## Tests

- **Unit:** `SessionServer::for_sandbox` refusals; the allowlist; env validation.
- **Fake ops:**
  - a foreign image, or a changed instance, refuses every mutating action with no herdr call;
  - with a sandbox fake server, launch, terminate, restart and stop-all follow the mock.
- **Backend-real:**
  - on unsandboxed and live-shaped homes, every server action answers `Unavailable` and makes
    no call;
  - **refusal tests for the live server and an unknown server.**
- **Contract:** `launch_terminate_restart_follow_the_mock`, `stop_all_takes_every_session_offline`
  and `daemon_shutdown`, on the mock and on real with a fake server.
- **CLI:** the allowed and refused combinations.
- **Ported Tauri tests** where they map (tl §3): terminate order, restart refusal, resume
  choice.

## Evidence before `review_gate`

- **Sandbox E2E (ge §4):**
  - live snapshot and live server PID and start time, before and after;
  - temp `KEITORA_GPUI_DATA_DIR`;
  - a task-DB hash;
  - launch a fake agent shell in a sandbox worktree;
  - type and see the echo;
  - terminate, restart, resume (restart the app);
  - stop-all, then daemon shutdown;
  - record the latency numbers.
- **`signoff.md`:** the exact commands, what `--live-home` touches, and the rollback.
- **Perf:** focus typing on the isolated managed server if the harness starts; otherwise
  deferred.

## Risks

- **Fork support for `--env` / `agent start`** (D5).
- **Size.** The slice stays narrow; anything not needed for the E2E is listed as a follow-up.
- **The pane-attach change** must keep the stream path and eager present intact.


## Refine cycle 1: binding revisions

These come from `research/refine-1.md` (3 blockers, 10 majors, 6 minors). They supersede the
sections above where the two conflict. The findings, with their exact fixes, are binding as
written there. The decisions:

- **D5 is answered from the fork's source; there is no prototype.**
  - `workspace create --cwd --env K=V…` sets per-pane env, but takes no command.
  - `agent start` only types a known kind's fixed name, so it isn't used: a pane's profile could
    put the user's real `claude` on PATH.
  - **A launch is** `workspace create --env` (the sandbox env), then `pane run` of the fake
    agent's **absolute path** under `<sandbox>\bin`.
- **B1. The sandbox server's config turns session restore off,** and its session files are
  deleted before every start. Restored panes would come back without the per-pane env.
- **B2. No crate cycle.**
  - backend-real defines a small `SessionHost` trait. The terminal crate's `SandboxServer`
    implements it in the app, which wires the two.
  - `Sandbox::herdr_home()` gives `<sandbox>\herdr`.
  - The type-level rule stays: a `SandboxServer` is built only from a sandbox's checked home.
- **B3. The app picks the sandbox before it starts any server,** and starts the sandbox server
  from it. This goes in the same commit as the CLI change, so `(real + sandbox) × managed` never
  starts the preview's server.
- **Start (M1).**
  - Never adopt: refuse when anything already answers the sandbox pipe.
  - Start suspended into the kill-on-close Job, then resume.
- **Ownership (M2).** Keep the process handle. Every mutating call checks that the pipe's server
  PID is that handle's, and is in the Job. Start time in seconds isn't enough.
- **Stop (M3).** The sandbox stop is `server stop` after the M2 check, then `TerminateJobObject`.
  It never waits on "every process in the build folder".
- **Panes (M5–M7).**
  - A `SessionPaneSource` attaches to the backend's panes, keyed by
    `(registry key, worktree)`.
  - The rail's sessions get a session overlay from the host's keymap.
  - Pane restart requests go to `session_restart`.
- **`daemon_shutdown` stays, contrary to the review's cut.**
  - The brief asks for its real side, and #95's settings drawer will call it.
  - It is the trait method plus mock, contract and real, implemented as the Job-scoped sandbox
    stop.
  - It gets a refusal test, but no E2E step: no UI calls it yet.
- **Resume is cut to a flag store.**
  - The full `ResumeStore` extraction is cut; the fake agent has no conversations to resume.
  - Resume is a small store at `<sandbox>\herdr\sessions.json`, holding live and terminated
    keys.
  - At startup, once the new server is Started, it relaunches the keys that were live and not
    terminated.
  - Resuming agent conversation ids is part of the human's sign-off run with a real CLI. A
    follow-up ports `ResumeStore` then.
- **The E2E's resume step is restated (M10).** Relaunch the app: a new server starts and the
  live, unterminated keys relaunch. The server does not outlive the app (D4).
- **Minors are applied as written** (m1–m6), including:
  - env validation: sandbox paths only, no `HERDR_*` but `HERDR_BIN_PATH`;
  - calls kept off the rail's worker (a session worker);
  - hook routes in `signoff.md`.

### Sequencing (replaces the earlier list)

1. The terminal crate's `SandboxServer`: checked home and config, a Job start, ownership,
   stop, and the typed calls. Fake-ops tests.
2. backend-real:
   - `SessionHost` and `Sandbox::herdr_home()`;
   - the flag store;
   - launch, terminate, restart, stop-all and `daemon_shutdown`;
   - the overlay and refusal tests;
   - the contract with a fake host.
3. The app: CLI plus boot order; the shared host and `SessionPaneSource`; pane restart routing.
4. Startup resume.
5. Evidence: the sandbox E2E, `signoff.md`, and perf if the harness starts.

## Refine cycle 2: binding revisions

`research/refine-2.md` (F1–F6 and C1–C7, with §4's signatures) is binding as written. In short:
- **F1.** The app wraps `SandboxServer` in its own type, which implements `SessionHost`
  (the orphan rule).
- **F2.**
  - The terminal crate re-checks the sandbox home at runtime.
  - `Launch` keeps its `sandbox`.
- **F3.** Before a start, probe only the two sandbox pipes. Don't use the isolated
  `pre_checks`, which refuse while the preview runs the same build.
- **F4.** Ownership also checks there was no hand-off to a detached daemon, using `job_pids()`.
- **F5.** `pane run` types the quoted absolute path to the fake agent, and refuses cmd
  metacharacters.
- **F6.** The session pane source queues `Ready` up front; the stream holds input until its
  first Snapshot.
- **B1, from the fork.** Delete `session.json` before every start. Rewrite the config every
  start with `[session] resume_agents_on_restore=false` and
  `[terminal] default_shell=<absolute cmd.exe>`.
- **No `HERDR_*` at all in `--env`.**
- **The fake agent** is a `.cmd` in `<sandbox>\bin`, created by the E2E setup.

## Implementation notes

**Commits:**
- `075e669f` — the sandbox server;
- `1204a356` — backend sessions and `daemon_shutdown`;
- `1904d19a` — app wiring;
- `2a069527` — startup resume;
- `134ba46e`, `f4cef032`, `86e034e6`, `f3663516` — fixes from the quality pass;
- `b571262d` — `--session-smoke`.

All were rebased onto `gpui-poc@330225a9`, and each builds on its own.

**Validation:**
- fmt and the three clippy configurations are clean;
- `cargo test --workspace`: 6195 passed;
- `yarn test`: 1480 passed;
- `apply.ps1 -Check`: 4/4 crates.

**Sandbox E2E** (`e2e.ps1`, in a quiet window):
- every step passed (`evidence/session-smoke.json`);
- echo latency 4.6 / 9.3 / 5.5 ms (debug build);
- the live herdr PID and start time were unchanged;
- the live snapshot compare was unchanged;
- the live DB and registry hashes were unchanged.

The release focus-typing perf run is deferred to the orchestrator's quiet pass.

## Quality pass: outcomes

**`/code-review high`** raised 5 important issues and 5 nits. All are fixed with regression tests:
- panes re-attach when a lane's binding generation changes;
- a refused or timed-out restart clears its wait;
- an exit of the sandbox server goes Down and clears the map;
- the server's lock is never held across a call or a wait, and the app's stop runs off the UI
  thread;
- a corrupt `sessions.json` is moved aside, and flags are kept in memory with atomic writes;
- pending notifies;
- the cwd guard refuses `..`;
- `forget` removes only its own ticket;
- the strings are fixed;
- the sandbox writes its fake agent.

**Added from #104's review of the fake agent:**
- the pane ends with its agent (the server appends `& exit`);
- the fake agent is a banner, then `cmd /d /k`, so it never expands typed text.

**`/simplify` applied:**
- daemon reads answer directly;
- shared lock helpers;
- the executor timer for the attach wait;
- `start()` returns its facts;
- the double `require_up` is dropped.

**Skipped, with reasons:**
- **Folding `SandboxOps` into the isolated ops trait:** a refactor of shared isolation code
  outside this slice.
- **Duplicate host error and status types:** they are the B2 seam that avoids a crate cycle.
- **The pane's restart routing:** it works, and a reshape belongs with #104's pane I/O.
- **A shared private-home helper with the managed server:** a follow-up.

## Follow-ups

- **The live run behind `KEITORA_GPUI_LIVE_HOME=signed-off`**, after sign-off (`signoff.md`
  Part 2).
- **Porting `ResumeStore`,** so real agent conversations resume.
- **A release focus-typing run** on the managed server (the orchestrator's quiet pass).
- **Choosing `HerdrGate::Bundled`** when the bundled build is in use (with #126's
  `expected()`).
