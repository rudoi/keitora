# 0174 — The real backend serves drive send, reset, wake and swap

Task #174, a cutover blocker for anyone who drives worktrees. #195 depends on it.
- Branch: `llm/andrew/keitora/0174-gpui-drive-verbs`, from `gpui-poc` `3b9d2e63`, which includes #179.

## Today

The GPUI real backend serves drive requests on a sandbox only (`flows/drive.rs`, `real.rs`
`serve_requests`), and only `read`. `send`, `reset`, `wake` and `swap` are refused with a reason. The
Tauri app serves all five (`src-tauri/src/drive.rs`):
- `send`: a gate, then the delivery is recorded (`drive_begin_delivery`), then the prompt is typed.
- `reset` / `wake`: the window restarts the pane.
- `swap`: the window confirms, then a transfer runs.
- `drive_turns`: recorded by its engine while it holds the `status.db` lease.

## What `keitora wait` needs from the preview

`send --wait` only polls the request row. `keitora wait` finishes on `session_replies.turn >=
awaiting_turn`, written by the agent's own Stop hook, unless `status.db` is Fresh. The preview's status
file is never Fresh (#183), so the preview needs only to:
- record the delivery with `drive_begin_delivery` before typing;
- resolve the row.

It writes no `drive_turns`. Recording turns waits until the preview's views can be Fresh (#195).

## Design

### D1. One serve path, two homes

- **`flows/drive.rs` `serve`** chooses a write target as `tasks.rs`'s `write_db` does: a sandbox, or a
  signed-off live home (`Home::live_tasks()`, #179's "edit tasks" permission, which covers task DB
  writes), or nothing.
- **On live data:**
  - the DB opens with `LocalStore::open_existing` (no schema change);
  - a row is begun only if it is for one of the preview's own lanes and fresh (`takes_live_request`, as
    dispatch does);
  - every other row is left untouched for the user's Keitora: never begun, refused or expired.
- **One request server per home** rests on the row's pending → running change
  (`drive_request_begin` is a compare-and-set), so a row is never served twice.
- **Coexistence:**
  - On live data the preview only takes rows for lanes it runs.
  - The send gate and settle hold are the ones dispatch already uses (`tasks.rs` `Gate` + `SendHolds`),
    so within the preview a drive send and a board dispatch can't type into one lane at once.

### D2. `send`

1. **`common_refusal`** (core), then `sanitize_prompt`, moved to core unchanged.
2. **The gate** from the hook rows, as dispatch's (`dispatch_gate` / `live_dispatch_gate`):
   - present and idle, not settling, or the row waits;
   - a queued send waits while the lane is busy, and a direct one is refused busy;
   - a waiting row gets `drive_request_note_wait` (its reason), so a CLI timeout can say why.
3. **Waking:** a send with `wake` to a lane with no agent wakes it first where the preview can (a
   sandbox launches the lane's agent), then waits as queued. On live data the preview starts no agent,
   so the send is refused "no agent is running in @x".
4. **The delivery:** `drive_begin_delivery`, then the prompt is typed through `SessionPanes::write_line`,
   the one place the preview types into a session.
   - On a failed type, `drive_restore_delivery` puts the previous delivery back and the row is
     refused.
   - On success the row resolves `applied` with `{awaiting_turn, delivery_id}`, and the lane gets the
     send settle hold.
5. **Limits:**
   - A multi-line block, which needs a bracketed paste the preview's pane IO doesn't have, is refused
     "multi-line sends aren't supported by the preview yet".
   - So is a prompt over the pane's 8 KiB send limit.

### D3. `reset` and `wake`

- **On a sandbox:** `Sessions::launch(restart)` relaunches the lane's agent.
  - Fresh for a reset with `fresh`, or one whose provider changes with `--to`; the registry's CLI is
    switched first.
  - A wake of a lane already running its agent resolves `applied` with `already_awake`.
  - A per-lane slot refuses a second reset, wake or swap while one runs.
- **On live data:** refused. The preview's live lanes are shells it doesn't restart (#177 owns lifting
  that).

### D4. `swap`

- **On a sandbox:** the preview's own transfer flow (`flows/transfer`, Claude ↔ Codex) runs, after the
  human confirms in the app.
  - The row is `pending_confirm` while the confirm is shown, then `running`.
  - It resolves `applied` or `refused` with the transfer's outcome.
- **On live data:** refused, as transfers on live data are.

### D5. Turns

None written. `wait` finishes through the Stop hook's reply.
- **Caveat, stated:** the preview's status file says herdr is `unavailable`, so a turn longer than
  `--stall-after` (120 s) reports "herdr unavailable" as a stall before it finishes.
- **The live home:** it publishes no status (#195), so `wait` reads it as no app.

## Tests (sandbox; live through the real-projects test home with the tasks sign-off)

- **`send`:**
  - delivered to an idle lane, with the delivery recorded and the result's ids;
  - a queued send waits, with its reason noted;
  - a direct send to a busy lane is refused;
  - a settle hold makes a second send wait;
  - a failed type restores the delivery;
  - a block or an oversized prompt is refused;
  - `wake` launches the agent on a sandbox.
- **`reset` / `wake`:**
  - a relaunch, fresh and with `--to`;
  - `already_awake`;
  - the per-lane slot.
- **`swap`:** confirm, then transfer, then resolved; cancel, then refused.
- **Live:**
  - only the preview's own fresh rows are begun;
  - foreign rows are untouched;
  - a send lands with the tasks sign-off and is refused without it;
  - reset, wake and swap are refused.
- **`keitora wait`'s legacy path:** after a served send, a Stop-hook reply at `awaiting_turn` lets
  `wait` finish. Asserted through the store (the CLI's `select_event` inputs).

## Revisions after refine (binding)

A fact-check (sonnet) and an adversarial review (opus) ran against this plan and the code. The review
found that live drive serving is unsafe on this design:
- **"Own lanes" is every worktree:** `runs_lane` is true for any preview shell, and real-projects mode
  opens one in every worktree. The preview would take every fresh row: it would refuse Tauri's queued
  sends, and serve `read` from a bare shell.
- **A running Tauri app:**
  - it refuses rows for projects its window doesn't have open;
  - with the default `wake: true` it starts a second agent, and types there;
  - both apps rewrite `wait_reason` back and forth;
  - its turn engine adopts the preview's deliveries.
- **Consent:** "edit tasks" covered dispatch into your own agent, not typing arbitrary prompts.
- **Multi-line sends**, the common case, need a paste verb the pane IO doesn't have.

The fact-check found:
- **The race:** the drive serve thread and the poll's dispatch can both read `Gate::Go` and type, since
  `SendHolds` is marked only after typing.
- **No retries:** waiting rows are never retried, because the poll serves drive rows only when a drive
  revision moves.
- **No expiry:** nothing expires drive rows.
- **Ordering:** `note_wait` needs the gate decided before `begin`.
- **Swap:** no confirm path exists, and a swap would block the one serve thread.
- **Relaunch:** `Sessions::launch` neither switches the CLI nor honours `fresh`.
- **The fake agent** writes no hook rows.

These revisions replace D1–D5 wherever they disagree.

- **V1. Sandbox only.** Live drive serving is out of this task, filed as #199. It needs agent-in-pane
  lanes, serving only while no Keitora writer holds `status.db`, its own permission, and paste (#201).
  - #179's live dispatch has the lane bug today, filed as #198.
  - The serve entry points stay sandbox-only, and `read` stays served as it is.
- **V2. `send`.** The rest of a send is unchanged from D2.
  - **The gate before `begin`:** a waiting row stays `pending` with `drive_request_note_wait`, using the
    desktop app's wording; a late deferral goes through `drive_request_requeue`.
  - **One lock** (the dispatch gate, shared with the poll's board and CLI dispatch) is held across
    reading the gate, typing and marking the settle hold.
  - **The delivery's `Baseline`:** the pane id is namespaced `preview:<pane>`, with no
    `state_change_seq`.
  - **Restore:** the delivery is restored only while nothing has been typed. Once the text is typed
    (Enter failed, then Escape), the row is refused and the delivery restored. A panic after typing
    resolves the row `applied` with a note, never refused, so a driver doesn't send twice.
  - **Limits:** a block, a prompt over 8 KiB, or a line starting with `-` is refused before `begin`
    ("multi-line sends wait for paste support"), with the follow-ups named.
- **V3. `reset` / `wake`:** on their own job thread, never the serve thread, with a per-lane slot shared
  with waking sends.
  - **Fresh:** the persisted conversation id is cleared first.
  - **`--to`:** `persist_worktree_cli_at` (not `flow::switch`), then the relaunch, rolled back on
    failure.
  - **A terminated lane** wakes with `launch(restart = false)`.
  - **After success,** `awaiting_turn` is cleared.
  - **No fake agent:** an Antigravity target is refused on a sandbox.
- **V4. `swap`** is refused, now saying the preview can't confirm a swap yet. The confirm path and a
  backend-driven transfer are #200.
- **V5. Housekeeping on every pass:**
  - pending rows past the desktop app's expiry are expired (`drive_requests_expire`);
  - on the first pass, rows left `running` by an earlier run are refused ("Keitora Preview restarted
    before this finished");
  - the poll serves drive rows every tick while any project has one pending
    (`drive_requests_has_pending`), not only when a revision moved.
- **V6. Turns** are unchanged: none are written.
  - **The stall texts drivers see on a sandbox:** "herdr unavailable" after `--stall-after` (the
    preview's status file reads not ready).
  - **End to end:** the sandbox fake writes no hook rows, so a sandbox lane never reads
    idle-with-agent. The tests seed hook rows through the store. A fake that writes them, for an
    end-to-end smoke, is #202.
- **V7. Tests** add the two-thread race, a waiting row retried once the lane goes idle, expiry, a stuck
  row refused on start, a terminated lane woken, `reset --to` rolled back, and the panic-after-typing
  outcome.

## Built

- **`keitora_core::drive::prompt`:** `sanitize_prompt`, `Prompt` and `state_refusal`, moved from the
  desktop app, which uses them from core.
- **`gpui/backend-real/src/flows/drive_serve.rs`:**
  - `pre`: judges a row before it is claimed (wait with a reason, serve, or relaunch).
  - `send`:
    - it runs under `State::send_gate`, which `tasks::apply` now also holds from its gate read to its
      hold mark;
    - the gate is the dispatch gate (`State::drive_lane`);
    - `drive_begin_delivery` runs with a `preview:<worktree>` baseline, then `write_line`;
    - the delivery is restored on a failed type, and a panic after typing counts as applied;
    - the lane's settle hold is marked.
  - **Relaunches:** `DriveRuntime` holds the per-lane slots, the woken marks, the runner and the swept
    stores. `run_job` relaunches on the session worker: `--to` through `persist_worktree_cli_at` (rolled
    back), `fresh` by clearing the saved id, a terminated lane started, `awaiting_turn` cleared.
  - `housekeep`: expiry on every pass, and leftover in-flight rows refused on a store's first pass.
- **`flows/drive.rs`:** the serve loop judges, claims, and then decides, relaunches or requeues.
- **The poll** serves drive rows every tick.
- **The terminated check** is lifted for a wake and a waking send, as the desktop app's is (found by
  the wake test).
- **Tests:**
  - an idle send typed, with the delivery recorded;
  - a second send held by the settle hold, which a mutation turns red;
  - a queued send waiting while busy, then typed;
  - a direct send refused busy;
  - a block refused with nothing recorded;
  - a reset relaunching, and a wake already awake;
  - a wake of a terminated lane;
  - `reset --to codex`;
  - an Antigravity target refused;
  - a swap refused;
  - leftover rows refused;
  - unit tests for the prompt rules, the targets and the wait texts.
- **Not covered by a test:** the dispatch and drive race (the shared lock is the mechanism), expiry
  (the store's own tests cover it), and an end-to-end send then `wait` on a sandbox (#202).

## Quality pass and land prep

- **`/code-review high`:** ten findings, all fixed with tests.
  - Wake marks are keyed by the send's row id and set before the wake starts; the wait for the agent
    counts from the wake's end.
  - A send waits while a relaunch holds its lane; a queued send to a lane with no session waits for it.
  - A poisoned send gate doesn't stop sends.
  - A wake of an awake lane keeps the awaited turn; results carry `provider`, the key the CLI reads.
  - A `wake --to` another agent of an awake lane is refused, pointing at `reset --to`.
  - Leftover in-flight rows are swept on a store's first pass even with nothing pending.
- **`/simplify`:** four review angles.
  - Fixed: `common` returns the resolved project, so a row resolves it once and the read path shares
    it; one `Serves` enum for what a relaunch serves; provider names from `CliKind::spec` and
    `from_name`; a pass checks `has_pending` (and in-flight rows only before the first sweep) instead of
    loading rows; the `poll.rs` leftovers and docs.
  - Skipped, as follow-ups:
    - one long-lived serve thread instead of one per tick;
    - passing each tick's (name, db) pairs through so serving doesn't re-resolve projects (dispatch
      serving does the same);
    - one gate-to-verdict table shared by `pre` and `send`;
    - moving the desktop app's `WaitFact` texts into keitora-core so both apps share them;
    - a drop guard for the relaunch slots.
- **Validation** (rebased onto gpui-poc 83ff2d2e):
  - every commit builds; fmt and three clippy runs are clean;
  - `cargo test --workspace` is green, with backend-real rerun after a run that hit the machine's memory
    limit (16 sandbox setups failed spawning git with os errors 1450/1455);
  - the bins with perf and screenshot, `yarn test`, and the macOS and Linux cross-checks with clippy are
    all green.
