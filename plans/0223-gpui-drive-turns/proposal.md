# 0223 — GPUI: record drive turns on real projects

## Problem

On real projects the preview records no `drive_turns`. `keitora wait` and `read --last` fall
back to the Stop hook's reply (`select_event`'s legacy path), and the desktop app's turn checks
(#211) have nothing to read.

The desktop app records a turn per delivery from herdr's agent state:
- `engine/turns.rs` (`evaluate`, `TurnMemory`), over `engine/model.rs` and `engine/derive.rs`;
- the turn is written with `drive_turn_insert` while the app holds the `status.db` lease.

Turns must exist before session views ship, because the CLI's wait skips the hook reply once a
view is Fresh and a `delivery_id` exists. The views task builds on this one's shapes.

Like #195, only the main-identity build writes turns, and only on real projects, while it
holds the user's `status.db` lease.

## Split with #195 (agreed with its owner)

- **#195 gives:**
  - `StatusLink::lease()` (`LeaseState::Owned` gates turn stepping);
  - `StatusPublisher::generation()` (a change clears turn memory, as a Tauri standby forgets);
  - `Home::status_target()` (`RealProjects` only when `IS_MAIN`).
- **This task gives:**
  - the derive/model/turns move into `keitora_core::status`;
  - the herdr `agent list` read;
  - per-pass hook evidence;
  - the turn engine in the poll pass;
  - a real delivery baseline.
- **Shapes:** `View`, `to_status` and the pass's snapshot stay reusable, so the views task
  publishes rows from the same pass.

## Stages

### A. Move the engine's pure parts into keitora-core (no behaviour change)

- **`keitora_core::status::model`:** `AgentObs`, `Presence`, `ViewQuery`, `View`, `KeyMemory`,
  `HookEvidence`, `ProjectEvidence` and `DriveEvidence`, from `src-tauri/src/engine/model.rs`.
  - `Generation` (already in core) and `keitora_core::session::SessionKey` replace the src-tauri
    paths.
  - `AgentObs::from_info` takes core's `AgentInfo`.
- **`keitora_core::status::derive`:** `derive`, `DeriveInput`, `Derived`, `SETTLE` and
  `LAUNCH_GRACE`.
- **`keitora_core::status::turns`:** `evaluate`, `TurnMemory`, `TurnInput`, `TurnInsert`,
  `TranscriptSource`, `NoTranscript`, `Lookup` and `StepOut`.
- **`keitora_core::herdr::agents`:** the `agent list` JSON parser (`AgentInfo`,
  `AgentSessionKind`), from `src-tauri/src/backend/herdr/cli.rs`.
- **src-tauri** re-exports these from its old paths. Its engine tests move with the code they
  test (pure ones to core; the driver's stay).
- Gate: `cargo test -p keitora-core` and src-tauri's engine tests pass unchanged.

### B. The agent list read

- **Allowlist:** `gpui/terminal/src/allow.rs` admits `agent list` (read-only).
  `sandbox_server.rs`'s classifier labels it.
- **`SessionHost::agents(&self) -> Result<Vec<AgentInfo>, HostError>`:** one call per pass on
  the preview's own server. Bounded like the other reads. `FakeHost` scripts it.
- **Live drive send** (`drive_serve::send`) takes its baseline from the lane's agent entry
  (core's `baseline_of`, moved with the model) in place of the synthetic `preview:{wt}` one. No
  entry: the send is refused as now ("no agent runs…"), since `prompt_live_agent` already checks
  the foreground agent.

### C. Turns in the poll pass

- **`flows/turns.rs` in backend-real:** one `TurnEngine` per backend, holding `TurnMemory` per
  `SessionKey` and the open `LocalStore` per task DB, as Tauri's `write_turn` does.
- **Each `run_once` pass**, after the request serves and before the link's pass:
  1. Skip unless `link.lease() == Owned`. On a generation change, clear all memory.
  2. One `agents()` call.
  3. Per real project with a driven lane: read evidence through `ReadStores` (`drive_deliveries`,
     `drives_list`, `drive_session_replies`), then `derive` for the driven keys that run an
     agent.
  4. `TurnMemory::step` per key, then write each `TurnInsert` with `drive_turn_insert`, retrying
     failed rows next pass.
  5. Prune old turns as Tauri does.
- **Transcripts:** a `TranscriptSource` over `keitora_tasks::transcript` for the reply when the
  hook has none.
- **Outputs kept for the views task:** the pass's `Derived` per key, as `Vec<(SessionKey, View)>`
  on the engine.

### D. Docs

- `gpui/packaging/README.md`: what `wait` reads on real projects, and when.

## Tests (first)

- **Core:** the moved pure turn/derive tests, unchanged.
- **Parser:** `agent list` output fixtures (moved).
- **Backend-real, FakeHost with scripted agent lists:**
  - **A driver turn:** a delivery, then working, then a settled idle records one `driver` row,
    finished, with the hook's reply.
  - **Restarted:** a pane with a new agent records `restarted`.
  - **No lease, no turns:** a standby or a missing lease writes nothing, and a generation change
    clears memory.
  - **Human turn:** a settled completion with no delivery records a `human` row.
  - **Real baseline:** a live send's baseline comes from the agent entry.
  - **CLI view:** after a recorded turn, `select_event` returns `Finished::Recorded`, through the
    CLI's store reads.
- **Gated smoke:** the real fork server with the fake agent's `report-agent` states, so a live
  drive send records a turn that `keitora wait` reads.

## Out of scope

- Session views and snapshots (the views task).
- #211's checks.
- Sandbox turns: a sandbox keeps the hook fallback, since its status file never reports a
  snapshot.

## Open points for refine

- **Main-identity in tests:** the lease is only owned in the main-identity build. Tests need a
  test-only grant, or a `cfg(test)` path in #195's `status_target`. Ask #195's owner.
- **Which agent list `agent list` returns** on the fork: every pane's agents with seqs. Check the
  fork's output against the parser.

## Refine

The fact-check (sonnet) found the store, core, fork and lease claims true. The fork's `agent list`
carries `state_change_seq` and `completion_seq` under `/result/agents`. It corrected two claims:
- `baseline_of` lives in `src-tauri/src/drive.rs:1798`, not in the model;
- `agent list` is not allowed yet, and `HerdrCall` is matched in `allow.rs` and in `herdr.rs:490`.

The adversarial review (opus) bound the revisions below. They replace the stages above where
the two disagree.

- **R1. Only deliveries stamped with this server are judged.**
  - `Baseline` gains `server: Option<String>` (serde default `None`). The preview stamps its own
    server's instance; the desktop app leaves it `None` and judges as before.
  - The preview's engine judges only deliveries whose baseline names its server. Synthetic
    (`preview:{wt}`) and foreign (desktop, stock herdr) ones are left to the hook. The views
    task must report those as not recorded by the app.
  - Tests cover a synthetic baseline, a foreign one and its own.
- **R2. Every driven hosted lane is stepped.** A lane whose pane has no agent passes `obs = None`,
  so an agent that exits mid-turn records `restarted`, as in the desktop app. Lanes map to
  `agent list` entries by `HostPane` pane id.
- **R3. The send's baseline comes from a fresh read.** `drive_serve::send` on real projects calls
  `agents()` just before typing, and builds the baseline with `baseline_of`, which moves into core
  explicitly. No entry for the lane's pane refuses as now.
- **R4. Two generations.** `DeriveInput`'s generation is the preview server's
  (`sessions::Generation`). #195's lease generation only clears turn memory.
- **R5. Cost.**
  - The pass reads the store evidence first, and calls `agents()` only when a hosted lane is
    driven.
  - Transcript lookups run on a spawned thread, never on the poll worker.
  - Pruning runs once per project per lease generation.
  - The 3 s reply wait against the 2.5 s poll is tested, including the reply-less case.
- **R6. No duplicate human turns.** A test proves that a memory cleared on a lease change doesn't
  record a completion again: the memory's ledger seeds from the first observation, as in the
  desktop app.
- **R7. Stage A is three commits that each build:**
  1. model and derive (with `SETTLE`, `LAUNCH_GRACE`, `baseline_of` and the `obs` helper behind
     core's `test-support` feature);
  2. turns (`TurnMemory`, `TurnHealth`, `PendingReply`, transcripts);
  3. the agent-list parser (a core error type mapped back to src-tauri's) and evidence's
     `read_rows`.
  - Each commit re-exports from src-tauri's old paths. `keitora-core` tests and src-tauri's
    `engine::` tests run at every step.
- **R8. Gating.**
  - The turn engine gates on a small `TurnLease` trait (`owned()`, `generation()`), never on
    `IS_MAIN`. Tests fake it; `StatusLink` implements it once #195 lands, and #195's
    `status_target_as(true)` lets default-build tests take the real lease.
  - Stage C builds against the trait now, and is wired to the link after #195.
- **Behaviour note for the docs stage.** Unacked human turns now make `wait` report `HumanTurn`,
  as the desktop app does.
- **For the views task:** per-key `KeyMemory` / `View`, the server generation, the pass's
  `at_ms`, and the R1 marker.

## Built

- **Stage A** (three commits, each building, src-tauri re-exporting from its old paths):
  - herdr's `agent list` parser → `keitora_core::herdr_agents`;
  - the status model → `keitora_core::status::model`, with `baseline_of`, the `obs` test helper
    behind `test-support`, and the evidence read `read_rows` / `DbEvidence`;
  - `derive` (with `SETTLE` and `LAUNCH_GRACE`) → `keitora_core::status::derive`;
  - the turn engine → `keitora_core::status::turns`.
- **Stage B:**
  - **`agent list`:** the sandbox server answers it for the panes it created
    (`SandboxCall::Agents`, `SandboxServer::agents`). `SessionHost::agents` refuses by default;
    the app's host, the gated test hosts and `FakeHost` (scripted `agent_list`, else an idle
    entry per pane running a program) answer it.
  - **`Baseline.server`:** a new field (serde default, skipped when `None`). The desktop app
    leaves it unset.
  - **Live send:** a live drive send reads the lane's entry through `PaneControl::lane_agent`
    just before the prompt, and stamps the baseline with the server's home. No entry: refused,
    nothing typed.
- **Stage C:** `flows/turns.rs`'s `TurnEngine`, gated on a `TurnLease` (`StatusLink`: lease
  `Owned`, generation).
  - **Creation:** made only when the status target is `RealProjects` (the installed Keitora), and
    stepped from the poll after the serves, before health and the status pass.
  - **Per pass:** one `agent list`, then a derive for every hosted lane, then a turn step for
    each driven lane whose open delivery names this server. Other deliveries are `unjudged`.
  - **Writes:** rows go out through `drive_turn_insert` with a writable handle per store,
    retried on failure. Pruning runs once per store per lease.
  - **Lease changes:** a lost or new lease forgets everything.
  - **Exposed for the views task:** `views()` and `unjudged()`.
- **Stage D:** the packaging README says what `wait` reads on real projects.
- **Tests:**
  - the moved parser, model, derive and turn tests (in core);
  - the `agent list` classifier;
  - the live send's fresh baseline, and its refusal without an entry;
  - a driver turn recorded once;
  - an agent exit → `restarted`;
  - a human turn;
  - a new lease that never records twice;
  - another server's delivery left unjudged;
  - no lease → nothing recorded and no views.
  - The gated live smokes pass against the real fork server's `agent list`.
- **Filed:** #230, transcript replies (the engine uses `NoTranscript` for now: a turn whose Stop
  hook wrote no reply records `reply_source: none`).

## Quality pass

- **`/code-review high`:** seven findings.
  - Fixed:
    - **Foreign deliveries (in core):** the shared engine takes `TurnInput.server`, and a
      delivery whose baseline names another server (`DeliveryTrack.foreign`) is ended by its
      Stop hook alone. The desktop app no longer closes a preview delivery as restarted, and an
      older delivery (synthetic, or the desktop app's) no longer leaves its lane unjudged
      forever.
    - **Duplicate names:** projects whose name two registered projects share are skipped (the
      shared `resolve_unique`).
    - **Lookup tokens:** they keep counting across a lease change, so a stale lookup never
      answers a new turn.
    - **Queued sends:** a queued live send waits when its agent can't be read.
    - **Read errors:** `lane_agent` names its own read failure.
  - Skipped: the per-tick reads. The views task needs every pass, and the status pass
    already reloads the registry the same way.
- **Added for #224 and #211:** `turn_health()`, `key_health()` and `last_read()`, beside
  `views()` and `unjudged()`.
- **`/simplify`:**
  - Fixed:
    - `turn_health_of` / `key_health_of` in core, shared by both engines;
    - `views()` and `unjudged()` read the engine's memory instead of duplicate fields;
    - one `Sessions::server_id()`, so `lane_agent` returns just the entry;
    - one wait-or-refuse helper in the send;
    - a flatter write;
    - the read-out accessors in one block;
    - the drive test helper retries a read that meets a write.
  - Skipped:
    - sharing the whole write and step skeleton with the desktop engine (a larger refactor);
    - a `data_version` evidence cache;
    - reusing the read-only store cache for writes (its handles can't write);
    - a test-rig struct;
    - bundling `step`'s arguments.

## Validation

Rebased onto gpui-poc 076a1c58. Every step ran after a minute clear of UBT, cl.exe and
link.exe, with test temp files on D:.

- **Build and lint:** every commit builds; fmt and three clippy runs are clean, and so is the
  main-identity clippy.
- **Tests:** `cargo test --workspace`, the bins with perf and screenshot, and `yarn test` are
  green.
- **Real-server tests:** the gated live dispatch and drive smokes, the sandbox drive and
  dispatch smokes, and the fake's own are green on the `ff4c425` sidecar.
- **Cross-checks:** the macOS and Linux cross-checks failed at first, because the engine's
  read-out accessors are read only by Windows tests. They are green once those accessors are
  allowed unused on every target.
