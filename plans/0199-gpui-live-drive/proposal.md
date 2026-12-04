# 0199: live drive serving on real projects

## Goal

On the user's real projects, the preview serves the CLI's drive requests (`keitora send`, `read`)
into agents the user started in the preview's own shells. It does so under its own permission, only
while no Keitora app writes the user's `status.db`, and never into a bare shell. Multi-line sends are
pasted the way the pane asked for (bracketed only when the agent turned bracketed paste on), and
Codex on Windows gets its paste boundary.

Today every drive serve path stops at `require_sandbox`:
- `State::serve_requests` (`real.rs:633`);
- `flows::drive::serve` (`drive.rs:125`);
- the store opener (`guard.drive_db`).

`SessionPanes::paste_line` refuses off a sandbox, and the live branch of `takes_lines` needs the
edit-tasks permission.

## Requirements (from the orchestrator and the #174 refine)

1. Serve only lanes whose preview pane runs an agent: #198's foreground check
   (`runs_users_agent` / `pane_runs_agent`).
2. Serve only while no Keitora writer holds the user's `status.db`, so the preview never competes with
   the desktop app. When the app runs, its engine owns drive rows, steals or double-wakes them, and
   adopts deliveries.
3. Its own permission, a sibling of real projects (#170), edit projects (#177) and edit tasks (#179).
4. Live multi-line sends use a mode-aware fork verb: send-input text without keys, honouring the
   pane's `?2004`. This is a keitora-herdr change on `keitora-199` from the fork's `keitora`
   (8486028), then a pin bump.
5. Codex on Windows gets its paste boundary.
6. Never type into a bare live shell.

## Design

### Permission: `LiveDriveSignoff`

It mirrors `LiveTasksSignoff` everywhere it appears:
- `gpui/model/src/signoff.rs`: `LIVE_DRIVE_ENV = "KEITORA_GPUI_LIVE_DRIVE"` and
  `LiveDriveSignoff { from_process, from_opt_in, for_tests }`, with the keys test extended.
- `launch.rs`: `LiveOptIns.drive`, `from_env::drive`, and a `permissions()` line (env route beside
  the env sign-off, opt-in route beside the Settings one), plus its tests.
- `real.rs`: `LivePermissions.drive` and `Home::live_drive()`, which is
  `drive.filter(|_| real_projects())`.
- App:
  - `state_file.rs`: `load_drive` / `save_drive` (key `drive_agents`);
  - `real_projects.rs`: `opt_ins.drive`, with `save_real(false)` clearing it;
  - `settings/preview.rs`: a fourth switch, "Let the preview drive agents", with a confirm ("Serve
    `keitora send` and `read` into agents you start in the preview's shells, while your Keitora app
    isn't running. Restart to apply.");
  - `ids.rs`: the switch's id.
- `tests/signoff_sites.rs`: `MINTS` gains the two mints, still allowed only in `launch.rs`.
- Docs: `gpui/packaging/README.md` and the `cli.rs` module docs.

It is independent of edit tasks: driving types prompts and changes no task.

### The writer gate: `live_drive_open()`

`LiveDirs` gains `status_db: Option<PathBuf>`, which is `keitora_tasks::status_db_path()` in
`of_user` and a temp path in tests. Live drive serving runs only when
`Home::live_drive().is_some()` and the live writer is absent. That is, `StatusReader::open` finds no
file, or `freshness(writer, now)` is `Stale`. A `Fresh` or `NotReady` writer means a Keitora app
holds the file, so no live drive row is touched. The file is opened read-only, and the check runs
once per serve pass.

### Serving on live (`flows/drive.rs`, `drive_serve.rs`, `real.rs`)

- **Entry points:** `State::serve_requests` and `drive::serve` pass on a sandbox as now, or on the
  real-projects home when the writer gate is open.
- **Store:** `open_drive_store(state, db)` returns the sandbox store as now (`open_sandbox_store`).
  On a live home with the gate open it uses `LocalStore::open_existing` (no create, exact schema).
  It is the drive twin of `writable_request_stores`.
- **Which rows (live):** a row is taken (judged, noted, claimed) only when all of these hold:
  - its lane is the preview's own running binding with an agent in its pane (`runs_agent_lane`);
  - it was filed within `DRIVE_REQUEST_MAX_AGE_SECS`;
  - its requester's drive exists (`common` checks the driver).

  Any other row is left as it is, for the user's Keitora. Live runs no housekeeping: no expiry and no
  in-flight sweep, so another app's rows are never refused.
- **Kinds on live:**
  - `read` reads the agent lane's pane;
  - `send` types a line, or pastes a block through the mode-aware verb (below);
  - `reset`, `wake` and a waking `send` are refused ("the preview can't start or restart your
    agent; start it in the preview's shell");
  - `swap` is refused as now.
- **Gate:** `dispatch_lane` / `drive_lane` take the live agent gate (`live_dispatch_gate` with
  `pane_runs_agent`) when either `live_tasks` or `live_drive` is set.
- **Typing:** `takes_lines` on `LiveShell { scope: None }` passes when either permission is set, and
  still only with `runs_users_agent`, so a bare shell never takes a line.

### Mode-aware paste on live

**Fork (keitora-herdr, branch `keitora-199` from `keitora` 8486028, no co-author line):**
- A new verb `keitora-herdr pane paste <pane_id>` reads its text from stdin, up to 1 MiB.
- It sends `PaneSendInput { text, keys: [] }`, so the server wraps it in `ESC[200~ … ESC[201~` only
  while the pane's app enabled bracketed paste (`encode_api_text`), and presses no Enter.
- No API or protocol change.
- Stdin avoids the Windows command line and the argv prescans (`--session`, `--remote`, `--help`).
- Also: the help text, the spec entry, the CLI reference docs (en, ja, zh-cn), and the `Modified by
  Keitora` headers.
- Tests: a unit test for building the request from given bytes, and a Linux CLI test against the fake
  socket server.
- The full fork suite runs in both environments (this lane's and a clean one), with every `HERDR_*`
  stripped.

**App:**
- `gpui/terminal`:
  - `SandboxCall::PasteInput { pane }` for argv `pane paste <pane>`;
  - `SandboxOps::run_with_input` and a `run_bounded` variant that writes the input from a thread,
    with stdin piped;
  - `SandboxServer::paste_input(pane, text)`, which checks ownership, allows no control character but
    `\n`, caps the text at `PASTE_TEXT_MAX`, and logs a label that never holds the text;
  - `SEND_KEYS` gains `Right`.
- `PaneIo::paste_input`, and `PaneKey::Right` (wire name `Right`).
- `SessionPanes::paste_line` on `LiveShell { scope: None }` with a permission:
  - `ready_binding`, then `paste_input`;
  - on a Codex lane on Windows, `Right` (the fork's own paste boundary for Codex's Windows reader);
  - then the 300 ms submit (Enter, with Escape on a failure).

  A failed paste reports that text may be left and presses nothing: a stray end marker is wrong for
  an app that never enabled bracketed paste. The sandbox keeps its chunked path.
- The Codex boundary also follows a typed line on a live Codex lane on Windows, since a fast
  `send-text` reads as a burst too.

### Pin bump

`scripts/herdr-fork.json` takes the new commit (commit, build_id, version). The sidecar is built
locally with `scripts/herdr-fork-build.py --fork D:/repos/keitora-herdr` for the gated smoke. The
orchestrator pushes the fork branch after review.

## Tests

- **Model and launch:** the permission keys, the routes (env and opt-in), and `live_drive()` only on
  the real-projects home.
- **App:** the Settings switch reads and saves, its confirm text, and turning real projects off
  clears it.
- **Backend (live-shaped temp homes, `FakeHost`, with the user's `status.db` path a temp file):**
  - With the permission and no writer, a send to the lane whose pane runs `claude.exe` is typed; one
    to a bare-shell lane is left pending, untouched.
  - The same with a fresh writer row in that `status.db`: nothing is touched.
  - Without the permission: nothing is touched.
  - A multi-line send calls `paste_input` once, then Enter, with no chunks.
  - On a Codex lane on Windows, `Right` comes before Enter.
  - `reset` and `wake` are refused with their reason; a `read` of an agent lane is served.
  - An old row is left alone, and nothing is expired or swept.
- **Terminal:**
  - the allowlist shape for `pane paste` and `Right`;
  - the server's `paste_input` passes its stdin bytes (fake ops record them) and refuses control
    characters, an over-size text, and a pane that isn't its own;
  - the label never holds the text.
- **Gated smoke** (`KEITORA_TEST_HERDR_BIN`, the new build): a live-shaped temp home's shell lane runs
  our fake as `claude.exe`. A multi-line drive send arrives as one bracketed paste, because the fake
  turns `?2004` on. Run once, on a quiet machine.

## Out of scope

- Live `reset` and `wake`: the preview doesn't start the user's agents.
- Live swap, which needs #200.
- Live expiry: the user's Keitora owns it.

## Refine

A Sonnet fact-check and an Opus adversarial review ran on this plan.
- **Refuted suspicion:** real-project panes carry `real_pane_vars`, not the inert homes, so an agent's
  hooks in a preview shell write the live task DB. `keitora wait` can finish there.
- **Missed touchpoints the fact-check found:**
  - `dispatch_may_type` and the `pre` restart branch;
  - the `serve_project` work probe, which on live must filter before opening a store;
  - the `PaneIo`/`SandboxOps` implementors;
  - `status.rs`'s "never resolved" header;
  - a name clash with `paste::paste_input`.

### Binding revisions

- **R1: the writer gate fails closed.** It opens only when the user's `status.db` is missing, or has
  this build's schema with a `Stale` writer.
  - A different schema, an open or read error, or a `Fresh`/`NotReady` writer keeps it shut.
  - The heartbeat is read schema-independently, so a newer app's file with a fresh beat shuts it too.
  - It is checked again right before each row is claimed, not once per pass.
  - `status.rs`'s header changes to say the user's `status.db` is read, never written.
- **R2: live delivery is the fork's `agent prompt`, not a raw paste.**
  - The new fork surface is `keitora-herdr agent prompt <pane> --stdin [--require-idle]
    [--multiline-needs-bracketed-paste]`.
  - It reads the text from stdin (up to 1 MiB; more is refused, never truncated).
  - It adds two optional request fields (serde default `false`, so no protocol bump).
  - In one server-side step, the existing prompt path:
    - refuses a blocked agent, or one that is no longer the pane's foreground process;
    - brackets the text only while the pane enabled bracketed paste;
    - adds the Codex Windows `Right` boundary;
    - queues Enter after 300 ms.
  - The new fields add:
    - `require_idle`: refuse unless herdr sees the agent idle in that pane;
    - `multiline_needs_bracketed_paste`: refuse multi-line text while bracketed paste is off, except
      for Codex on Windows, whose boundary handles its burst.
  - Both single-line and multi-line live sends go this way, and the app sends no `Right` and no Enter
    on live.
  - The app's raw `pane paste` verb and the `Right` key are dropped. The sandbox keeps its chunked
    paste.
- **R3: idle on live is the preview pane's own.** The agent being idle in the preview's own herdr
  pane decides idle (`require_idle`, server-side), not a hook row that a second agent in the same
  worktree (in the user's own herdr) could also write. The hook row is still read for the reply.
- **R4: rows on live.**
  - The work probe is read-only and filters by `takes` (an agent lane, filed within the drive age,
    its row's lane the preview's own binding), as `serve_project_requests` does. A store is opened
    with `open_existing` only when a row is taken.
  - Live runs no expiry and no sweep.
  - On the preview's own binding with no agent, the row gets a wait note ("no agent runs in @wt's
    preview shell") and is never claimed.
  - `reset`, `wake` and a waking send to an agentless lane are refused at `pre`, before any claim,
    with their reason.
  - Rows on other lanes are left untouched.
- **R5: the preview's own leftovers.** Each claimed id is recorded in the preview's data folder
  before it is claimed and cleared once resolved. At its next start, the preview refuses only the ids
  it recorded that are still `running` ("Keitora Preview restarted before this finished"). It never
  touches another app's rows.
- **R6: permissions.**
  - `dispatch_may_type` and `takes_lines` accept either permission.
  - Board dispatch still requires edit tasks.
  - Tests cover drive only, tasks only, and both.
- **R7: consent.** The confirm says what turning it on allows: "a worktree's driver can type prompts
  into the agent you start in that worktree's preview shell, and answer its permission prompts, while
  your Keitora app isn't running". The banner's take over, pause and release work on live under this
  permission (`act`, with `open_existing`), so the user can stop a driver from the preview.
- **R8: hooks.** A live lane is served only when its worktree has Keitora's hooks installed. Without
  them `wait` can only stall.
- **R9: notes.**
  - A version floor: an older sidecar without `--stdin` fails the call cleanly, and the row is
    refused with that reason.
  - Live dispatch serving doesn't consult `status.db`. That stays as it is, outside this task.

### Filed as follow-ups

- **Two agents in one worktree:** the reply attribution. `session_replies` and the hook row are keyed
  by worktree, so `wait`'s fallback can finish on the wrong agent's Stop. The fix is filling
  `baseline.agent_session` and matching it in the CLI.
- **The desktop engine adopting `preview:` deliveries:** a mid-turn app start records a `restarted`
  turn, and the CLI should never count those as app-recorded.
- **The CLI's stall diagnosis for `preview:` deliveries:** "no Keitora app is updating status" after
  two minutes.

## Built

- **Fork** (keitora-herdr `keitora`, pushed as `ff4c425`, a6c5aba with its identities rewritten):
  - `agent prompt <target> --stdin`;
  - two optional request fields, `require_idle` (`agent_not_idle`) and
    `multiline_needs_bracketed_paste` (`bracketed_paste_off`, Codex on Windows exempt), checked in
    `validate_agent_prompt` before any input;
  - the spec, the CLI reference (en, ja, zh-cn), and the regenerated API schema.

  The full fork suite passed in both environments, 3464 tests each.
- **Pin:** `ff4c4253553387dfc868b829ef1460024b4b1742` (build id `ff4c42535533`). The sidecar is built
  locally with `herdr-fork-build.py --fork`.
- **Terminal:**
  - the allow-list shape for the prompt call;
  - `SandboxServer::agent_prompt`, with the text on stdin through `run_bounded_with_input` (written
    from its own thread) and the size alone in its label.
- **keitora-tasks:** `no_live_writer`, which fails closed.
- **Permission:**
  - `LiveDriveSignoff` and `KEITORA_GPUI_LIVE_DRIVE`;
  - `LiveOptIns.drive`, `LivePermissions.drive`, `Home::live_drive`;
  - the app's `drive_agents` setting, the "Let the preview drive agents" switch and its confirm;
  - the signoff scan;
  - the packaging README.
- **Serving** (`flows/drive_live.rs`, `drive.rs`, `real.rs`, `tasks.rs`, `pane_io.rs`, `drive_serve.rs`):
  - `Home::live_drive_open` (the permission and `no_live_writer`), checked before each row;
  - `judge`, which leaves, waits, refuses or takes a row;
  - the Stop-hook check;
  - `open_existing`;
  - `Claims` in `<data>/live-herdr/drive-claims.txt`, swept on a store's first pass;
  - live `act`;
  - the gates accept either permission;
  - a live `send` is always `paste_line`, which on real projects is the server's agent prompt;
  - `NOT_IDLE` deferral.
- **The sandbox fake** reports idle/working/idle to its own pane's herdr (`HERDR_BIN_PATH pane
  report-agent HERDR_PANE_ID`).
- **Tests:**
  - unit tests for `judge`, the hook check, `Claims` and `no_live_writer`;
  - nine live tests on the real-projects rig:
    - a send through the agent prompt;
    - a bare shell waits;
    - a held `status.db` touches nothing;
    - no permission touches nothing;
    - reset refused and read served;
    - busy deferral;
    - missing hooks wait;
    - leftover sweep;
    - another app's row untouched;
  - the permission routes and Settings;
  - the terminal shape and stdin.

  A mutation that skips the writer gate is caught.
- **Gated** (the new sidecar): the live drive smoke passed (a multi-line send arrived as one
  bracketed block, then Enter), alongside the live dispatch, sandbox drive and dispatch, and the
  fake's real-server tests.

## Quality pass and land prep

- **`/code-review high`:** eight findings, all fixed.
  - On real projects, the banner's actions are refused while a Keitora app holds `status.db`.
  - A claim is recorded only once begun, and forgotten only once its row is settled; the file is
    replaced whole.
  - A prompt call that timed out or ended unanswered counts as delivered, never refused and resent.
    Its deadline is 20 s.
  - A busy agent refuses a send that isn't queued, instead of deferring it until it ages out.
  - Antigravity, a swap and a malformed request are refused at once.
  - The fake reports its state only to a server inside its sandbox, within 3 s. The live smoke's
    data folder moved inside the sandbox so its server qualifies.
- **`/simplify`:**
  - Fixed:
    - one `settle` for both serve loops, and an `Option` in place of the empty-deferred sentinel;
    - the app gate read only before a claim;
    - a stale row left before any lookup, and the project resolved once per pass;
    - `Home::types_into_live_shells`;
    - `prompt_failure`, with its prefixes private to `pane_io`;
    - `keitora_tasks::write_atomic` for the claims file;
    - one leftover refusal string;
    - the Codex hook check reads our Stop entry, as the Claude one does.
  - Skipped:
    - carrying herdr's error kinds as data through `HostError` (a cross-crate change);
    - one resolved live-or-sandbox mode on `Home` in place of the per-call checks;
    - a long-lived serve worker in place of a thread per tick;
    - folding `drive_rig` into `rig`.
- **Validation** (rebased onto gpui-poc 2d4b13d4, every step after a minute clear of UBT,
  cl.exe and link.exe):
  - every commit builds; fmt and three clippy runs are clean;
  - `cargo test --workspace`, the bins with perf and screenshot, and `yarn test` are green;
  - the macOS and Linux cross-checks with clippy are green once the fake host's prompt record was
    marked Windows-only.
  - The gated real-server tests are green on the `ff4c425` sidecar: the live dispatch and drive
    smokes, the sandbox drive and dispatch smokes, and the fake's own.
- **Rebased onto gpui-poc 2021d72e** (#177, #191, #212). #177 added `LiveAgentsSignoff` and its
  "Launch agents on live lanes" switch beside this task's `LiveDriveSignoff`. The two stay side by
  side as separate permissions, each with its own key, env var, Settings switch and confirm. The
  sign-off scan now allows ten mints. The fake's `Hooks::open` takes the borrowed root #177
  introduced. The whole validation above was re-run on the rebased branch and is green, including
  the gated smokes on `ff4c425`. The only failure was #177's
  `an_ordinary_fresh_launch_waits_no_window`, a timing bound tripped under load. It passed alone,
  and the full backend lib suite then passed (547 tests).
