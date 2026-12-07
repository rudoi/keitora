# 0263 W4: One hook-event recorder

Parent: `plans/0263-post-cutover-architecture.md` (finding F4, workstream W4).
Siblings: `01-run-settings.md` (W1), `02-lifecycle-tests.md` (W2), `03-app-model.md` (W3).
Commit order in the PR: W4 first. This document is complete on its own; read the parent only for context.

## Goal

Recording a hook event is one operation. Today the `keitora` CLI and the Fake agent each
carry their own copy of "write the turn's reply, then write the session state", and the copies
have drifted (the Fake calls older store functions with fewer arguments). After this work:

1. One public operation in `keitora-tasks` writes the reply (when the event ends a turn) and then
   the session row. The CLI's `record_session` and the Fake agent's hooks both call it.
2. A test in `keitora-cli` generates every hook command line Core installs (Claude, Codex,
   Antigravity) and parses each `keitora session ...` invocation inside it with the CLI's own
   clap definition, so a flag Core writes and the CLI rejects fails the build.

Nothing a user sees changes. No schema change, no new flag, no protocol change.

## Current state

### The CLI copy (production)

`crates/keitora-cli/src/main.rs`:

- `Cmd::Session { state, stdin_payload, if_fully_idle, provider, stdin, failed, payload_session }`
  is declared at lines 47-70. The clap root is the private struct `Cli` (line 31-38, `#[derive(Parser)]`),
  with the global `--json` flag and `cmd: Cmd`. Existing parse tests are in the inline
  `#[cfg(test)] mod tests` at line 1649 (`session_parses_stdin_flags`, line 1656).
- `run()` (line 342) calls `run_resolved(cli, turn_end)`; for `--stdin-payload --if-fully-idle`
  it first reads stdin itself (`enter_payload_dir`, line 442) and passes the raw payload as `turn_end`.
  That path is not changed by this work.
- `struct SessionCapture<'a> { stdin, failed, turn_end: Option<&[u8]>, payload_session }` (line 514)
  says how a call records a reply.
- `reply_payload(state, cap, read_stdin) -> Option<Vec<u8>>` (line 530) picks the payload source:
  `--failed` gives an empty payload; a `turn_end` payload counts only when `state == "idle"`;
  else stdin when `--stdin`.
- `run_session` (line 546) validates flags (`check_session_flags`, line 691), opens
  `LocalStore::open(&config.db_path)`, takes `me = cli_actor()` (the worktree name), calls
  `record_session` with a bounded stdin reader (`gate::read_bounded`, cap `stop_capture::STOP_STDIN_CAP`),
  and prints `  {me} session -> {state}` unless `record_session` returned `quiet`.
- `record_session(local, me, state, cap, read_stdin) -> Result<bool>` (lines 576-613), in this order:
  1. `payload = reply_payload(...)`; `capture = payload.is_some()`. Stdin is read at most once
     (the `read_stdin` closure is `take`n).
  2. `session_id`: `hook_payload::payload_session_id(payload)` when a payload exists and `cap.stdin`;
     else, when `cap.payload_session`, `payload_session_id(&stdin())`; else `None`. (An Antigravity
     `--stdin-payload` hook records no id on purpose: its ids are not known to match herdr's.)
  3. If there is a payload: `message = stop_capture::capture_message(cap.failed, &payload)`;
     `turn_id = cap.stdin.then(|| stop_capture::payload_turn_id(&payload)).flatten()`; then
     `local.session_reply_record_for_turn(me, &message, turn_id, session_id)?`. This is the reply, first.
  4. `current = local.active_task_id(me).ok().flatten()` (a failed lookup is treated as no task).
  5. `local.session_upsert_with_id(me, state, current, None, session_id)?`. This is the state, second.
  6. Returns `capture || cap.payload_session` as `quiet`.
- The helpers `stop_capture::{capture_message, payload_turn_id, FAILED_MESSAGE}` and
  `hook_payload::{payload_session_id, capped_str_field}` parse payload bytes. They are payload
  parsing, not recording, and stay in `keitora-cli`.
- Tests of the current function: lines 1808-1997 (`payload_session_flag_prints_nothing`,
  `stop_capture_records_the_payload_session_from_one_read`, the oversize and `--failed` cases at 1932-1997).

### The store functions it calls (`crates/keitora-tasks`)

- `LocalStore::session_reply_record_for_turn(worktree, last_message, turn_id: Option<&str>, session_id: Option<&str>) -> Result<i64>`
  (`drive_store.rs:1339`). One `drive_tx` transaction. A repeat of the stored `(turn_id[, session_id])`
  does not bump `turn`; it only fills a stored empty message. Otherwise it bumps `turn` (first is 1),
  stores the truncated message (`SESSION_REPLY_MAX`) and both ids (`None` clears them). Returns the turn.
- `LocalStore::session_reply_record(worktree, last_message) -> Result<i64>` (`drive_store.rs:1328`) is
  the same call with both ids `None`.
- `LocalStore::session_upsert_with_id(worktree, state, current_task_id, pid, session_id) -> Result<()>`
  (`local_store.rs:237`). Rejects a state outside `model::SESSION_STATES`
  (`["idle", "busy", "waiting", "offline"]`, `model.rs:9`) with `Error::Conflict("invalid session state: ...")`,
  upserts `worktree_sessions` with `last_heartbeat = datetime('now')`, and withdraws brokered prompts
  unless the state is `waiting`. `session_upsert(.., pid)` (`local_store.rs:223`) is the same with `session_id = None`.
- `LocalStore::active_task_id(worktree) -> Result<Option<i64>>` (`local_store.rs:297`): lowest id of the
  worktree's `active` task.

### The Fake agent copy (test double)

`tools/keitora-fake-agents/src/hooks.rs`:

- `Hooks::prompt` (line ~276) writes `busy` through `Hooks::write` and `upsert`; `end` writes `offline`;
  `stop(reply)` calls `idle(Some(reply))` and then `report("idle")` (a herdr `pane report-agent` call).
- `Hooks::idle` (lines ~227-251) sleeps until the next wall-clock second when the last `idle` was in the
  same second, then inside `write` calls `local.session_reply_record(me, reply)` (older function: no turn id,
  no session id) and then `upsert(local, me, "idle")`.
- `upsert` (lines 267-273): `active_task_id(me).ok().flatten()` then `session_upsert(me, state, task, None)`
  (no session id).
- `Hooks::write` (line 252) opens a fresh `LocalStore` per call after `within(db, root)` confirms the store
  is inside the Test home, runs the closure, and logs any failure to `<name>.hooks`.
- Cargo: `tools/keitora-fake-agents/Cargo.toml` depends on `keitora-tasks` (no `live-path-guard`) and never on `keitora-core`.
  Its tests are `tools/keitora-fake-agents/tests/hooks.rs` (read `session_reply_get`, `sessions_list`).

### Differences between the two copies

| Aspect | CLI | Fake | Verdict |
|---|---|---|---|
| Reply function | `session_reply_record_for_turn` | `session_reply_record` (ids `None`) | Drift. The shared call removes it. |
| Session row | `session_upsert_with_id` | `session_upsert` (id `None`) | Drift, same fix. |
| Turn id and session id | Parsed from the payload | Never has a payload, so always `None` | Intentional: the Fake passes `None` as explicit values of the shared event. |
| Next-second `idle` spacing | none | sleeps so the one-second heartbeat moves | Intentional, test-only (a reader compares heartbeats). Stays in the Fake, before the call. |
| Store open and `within` check | `LocalStore::open(config.db_path)` | per call, inside the Test home only | Intentional. Stays in the Fake. |
| herdr `report-agent` | none | `Hooks::report` | Intentional. Stays in the Fake. |
| Output (`quiet`) | prints a confirmation unless quiet | none | CLI concern. Stays in the CLI. |
| Active task lookup | `.ok().flatten()` | `.ok().flatten()` | Same; moves into the shared operation. |
| Invalid state | reply may already be written when the state write errors | n/a (fixed states) | The shared operation validates first (decision D5). |

### The hook command lines Core installs (`crates/keitora-core/src/hooks`)

- Claude (`claude.rs`): `pub fn hook_command(task_bin, cmd: HookCmd, launch: bool) -> String` (line ~126),
  built from `HOOK_MAP` (line 57, six events) and `CLAUDE_GATE_MAP` (line 73). Always POSIX
  (Claude runs hooks in a POSIX shell on every OS). `HookCmd::State(s)` gives
  `session <s> --payload-session` with fallback `session <s>`; `Stop` gives `session idle --stdin`
  with fallback `session idle`; `StopFailure` gives `session idle --failed` with fallback `session idle`;
  `Gate` gives `session gate --provider claude`. `posix_fallback_command` (line 99) wraps primary and fallback as
  `[ -x "<bin>" ] && { "<bin>" session <primary> 2>/dev/null || "<bin>" session <fallback> >/dev/null 2>&1; } || true # <marker>`.
  Public JSON producers: `merged_hooks_settings(existing, task_bin)` (project copy, with a `[ -z "$..." ] &&` guard prefix)
  and `launch_hooks_settings(task_bin)` (launch copy).
- Codex (`codex.rs`): `fn hook_command(task_bin, CodexCmd)` (private, line ~100) over `fn build_command(bin, cmd, windows: bool)`
  (private, line ~110). `CodexCmd` is `pub` (`State`, `Gate`, `Stop`). POSIX form as Claude's; PowerShell form
  `if (Test-Path -LiteralPath "<bin>") { & "<bin>" session <args> 2>$null; if ($LASTEXITCODE -ne 0) { & "<bin>" session <fallback> *> $null } }; exit 0 # <marker>`.
  Public JSON producer: `merged_codex_hooks(existing, task_bin)` (uses the host's `cfg!(windows)`).
- Antigravity (`antigravity.rs`): `pub fn hook_command(args, windows: bool, bin: Option<&str>) -> String` (line 50),
  `HOOK_EVENTS` (line 31): `idle --stdin-payload`, `busy --stdin-payload`, `idle --stdin-payload --if-fully-idle`.
  Forms: cmd.exe `(if not defined KEITORA_PANE if not defined KEITORA_BIN exit /b 0) & ("<bin>" session <args> >nul 2>&1) & exit /b 0`
  (with `None`: `(if defined KEITORA_BIN "%KEITORA_BIN%" session <args> >nul 2>&1) & exit /b 0`);
  POSIX `[ -n "$KEITORA_PANE$KEITORA_BIN" ] && [ -x "<bin>" ] && "<bin>" session <args> >/dev/null 2>&1 || true`
  (with `None`: `"$KEITORA_BIN" session <args>`). Public JSON producer: `merged_antigravity_hooks(existing, windows, bin) -> Option<Value>`.
- Today no test passes any of these strings to the CLI. Each hook module only asserts the text it builds.

## Decisions

D1. **Home and name.** A new file `crates/keitora-tasks/src/hook_event.rs` (`mod hook_event;`, re-exported from `lib.rs`)
holds the input types and `impl LocalStore { pub fn record_hook_event(..) }`, next to `drive_store.rs`, which also
adds methods to `LocalStore`. It is not `status_store.rs`: `status.db` is the app's own cache, written only by the
app's session engine under a lease. Hook rows live in the project's `tasks.db` (`worktree_sessions`, `session_replies`),
which is `LocalStore`. (The parent's "beside the status and drive stores" means the drive store's tables, so this
is the faithful reading.)

D2. **Input type.** Define in `hook_event.rs`, both `Debug, Clone, Copy, PartialEq, Eq`:

```rust
/// What one agent hook reports about a worktree's session.
pub struct HookEvent<'a> {
    /// One of `model::SESSION_STATES`.
    pub state: &'a str,
    /// The agent session that sent the event, when its payload named one. Written to the
    /// session row and, with `reply`, to the reply row. `None` clears the stored id.
    pub session_id: Option<&'a str>,
    /// The finished turn, when the event ends one.
    pub reply: Option<HookReply<'a>>,
}

/// A turn's end: the reply text (already truncated by the caller or not; the store truncates
/// to `SESSION_REPLY_MAX`) and the agent's own id for the turn.
pub struct HookReply<'a> {
    pub message: &'a str,
    pub turn_id: Option<&'a str>,
}
```

No existing CLI type moves. `SessionCapture`, `reply_payload`, `stop_capture::*` and `hook_payload::*` stay in
`keitora-cli`: they turn stdin bytes into a `HookEvent` (flags, payload size caps, transcript fallback) and the recorder
does not know about stdin. The Fake builds a `HookEvent` directly with `session_id: None` and `turn_id: None`.

D3. **Signature.**

```rust
impl LocalStore {
    /// Record `event` for `worktree`: the reply first (when `event.reply` is set), then the session
    /// row. Returns the reply's turn number when one was recorded, else `None`.
    pub fn record_hook_event(&self, worktree: &str, event: &HookEvent<'_>) -> Result<Option<i64>>;
}
```

The error type is the crate's `Result` (`keitora_tasks::Error`). Callers convert to their own error as they do now
(`?` into `Box<dyn Error>` in the CLI; `.map_err(|e| e.to_string())` in the Fake).

D4. **Order and effects, exactly.**
1. If `event.state` is not in `model::SESSION_STATES`, return `Error::Conflict(format!("invalid session state: {state}"))`
   and write nothing.
2. If `event.reply` is `Some`, call `session_reply_record_for_turn(worktree, reply.message, reply.turn_id, event.session_id)?`.
   On error, return it and do not write the state (as the CLI does today).
3. `current = self.active_task_id(worktree).ok().flatten()` (a failed lookup means no task; keep that).
4. `session_upsert_with_id(worktree, event.state, current, None, event.session_id)?`.
5. Return the turn from step 2, or `None`.

Reply first, state second, so a reader that sees `idle` already sees the turn. The two writes are two separate
transactions, as today; this work does not make them atomic (see Risks). The operation must not call `session_upsert`
or `session_reply_record`.

D5. **Validate the state before writing the reply.** Today an invalid state with a reply writes the reply and then fails
on the state. The CLI only reaches a reply with `idle` (flag checks enforce it), so no real flow changes; the check is a
safety net.

D6. **Intentional Fake differences stay in the Fake, as plain code, not as parameters of the recorder:** the next-second
`idle` spacing, the per-call store open with the `within` check, and the herdr `report` call. The recorder takes no
"fake" parameter. The Fake's `None` ids are explicit field values of the event, which is the only behavioural difference
left, and it comes from the Fake having no payload.

D7. **Parsing test in `keitora-cli`, not `keitora-core`.** `keitora-cli` gets `keitora-core = { path = "../keitora-core" }`
under `[dev-dependencies]` only. The runtime dependency list stays `keitora-tasks` alone. (`keitora-core` does not
depend on `keitora-cli`, so there is no cycle.) The test lives in a new file `crates/keitora-cli/src/hook_command_tests.rs`,
declared in `main.rs` as `#[cfg(test)] mod hook_command_tests;` (same pattern as `drive_tests`, `gate_tests`), so it can
`use super::{Cli, Cmd};` despite `Cli` being private.

D8. **Make Codex's `build_command` public** (`pub fn build_command(bin, cmd: CodexCmd, windows: bool) -> String`) so the test covers
both the POSIX and PowerShell shapes on any OS. Antigravity's `hook_command` is already public with a `windows` parameter.
Claude's is POSIX everywhere. No behaviour change; Core's own `nothing_here_resolves_live_state` test is unaffected.

D9. **Store functions after the change.** `session_upsert` stays: it has production callers (`gate.rs:252`,
`keitora-live/src/sessions/mod.rs:1599`, `keitora-test-home/src/seed.rs:220,234`) and many tests. `session_reply_record`
loses its only non-test caller (the Fake) and is used only by tests (`keitora-cli/src/drive_tests.rs`, 16 uses, and
`drive_store_tests.rs`). Narrow it to `#[cfg(any(test, feature = "test-support"))]`; `keitora-cli`'s dev-dependency
already enables `test-support`. Before doing this, run `grep -rn "session_reply_record(" crates tools` and confirm no
non-test crate calls it; if one does, leave it public and say so in the commit. `session_reply_record_for_turn` and
`session_upsert_with_id` stay public (the recorder and tests call them).

## Change list

Each step compiles and passes its tests on its own.

1. **Add the recorder.** New `crates/keitora-tasks/src/hook_event.rs` with `HookEvent`, `HookReply` and
   `LocalStore::record_hook_event` as in D2 to D5, plus its tests (see Tests, T1 to T4). In `lib.rs` add `mod hook_event;`
   and `pub use hook_event::{HookEvent, HookReply};`. No caller changes yet.
2. **Switch the CLI.** In `crates/keitora-cli/src/main.rs`, rewrite `record_session` to build a `HookEvent` and call
   `local.record_hook_event(me, &event)?`. Keep its signature, `SessionCapture`, `reply_payload`, the payload parsing,
   the single stdin read, and the `quiet` result. The body becomes: compute `payload` and `session_id` as steps 1-2 of
   "The CLI copy" above; when `payload` is `Some`, compute `message` and `turn_id` (the same two helper calls) and set
   `reply: Some(HookReply { message: &message, turn_id: turn_id.as_deref() })`; build the event with `state` and
   `session_id: session_id.as_deref()`; call the recorder; return `capture || cap.payload_session`. The existing
   `record_session` tests (lines 1808-1997) must pass unchanged.
3. **Switch the Fake.** In `tools/keitora-fake-agents/src/hooks.rs`, replace the `upsert` helper and the inline reply
   call: add `fn record(local: &LocalStore, me: &str, event: &HookEvent<'_>) -> Result<(), String>` that calls
   `local.record_hook_event(me, event).map(|_| ()).map_err(|e| e.to_string())`. `prompt` records
   `HookEvent { state: "busy", session_id: None, reply: None }`; `end` records `offline` the same way; `idle` keeps its
   next-second sleep and records `HookEvent { state: "idle", session_id: None, reply: reply.map(|message| HookReply { message, turn_id: None }) }`.
   Update the module comment ("A Stop writes its reply before the state, as the CLI does") to say it calls the same
   recorder the CLI calls. Add the equivalence test (T5).
4. **Narrow the old reply helper** per D9 (`#[cfg(any(test, feature = "test-support"))]` on `session_reply_record`, with its doc
   comment saying tests only). Run the grep from D9 first.
5. **Make Codex's builder public and add the parse contract.** `codex.rs`: `fn build_command` becomes `pub fn build_command`
   (doc comment unchanged). `keitora-cli/Cargo.toml`: add the dev-dependency from D7. Add `hook_command_tests.rs` (T6 to T9) and the
   `mod` line in `main.rs`.
6. **Docs.** In `docs/architecture.md` section 5 (Test homes and Fake agents) add one sentence: the Fake's hooks write
   through `LocalStore::record_hook_event`, the same operation the CLI's `keitora session` uses. Do not name any plan number.

Check the diff before committing as AGENTS.md says: `git grep -nE '#[0-9]{3,4}' -- <changed files>` is empty, and commit
messages are plain Conventional Commits (`refactor(tasks): record hook events in one operation`, `test(cli): parse every installed hook command`).

## The command-line parse contract (details for step 5)

The CLI side: `Cli::try_parse_from(argv)` where `argv` starts `["keitora", "session", ...]`. Success must yield
`Cmd::Session { .. }` (check with `matches!`).

Extracting `argv` from an installed command string. Write one helper in the test file:

```rust
/// Every `keitora session ...` invocation in `command`, as the argv clap would see after
/// `["keitora", "session"]`.
fn session_invocations(command: &str) -> Vec<Vec<String>>
```

Algorithm (no regex crate is needed):
1. Split the string on the literal `" session "` (a closing double quote, then ` session `). The executable is always
   double-quoted in every form Core writes: `"<bin>" session`, `"$KEITORA_BIN" session`, `"%KEITORA_BIN%" session`, `& "<bin>" session`.
   The first piece is the text before the first invocation and is dropped. This makes the executable's own path, its
   quoting and its spaces irrelevant to the parse.
2. For each later piece, cut it at the first occurrence of any terminator, in this set: `" 2>"`, `" >"`, `" *>"`,
   `";"`, `"||"`, `"&&"`, `")"`, `"}"`, `" #"`, `"\n"`. What is left, trimmed, is the argument text.
3. Split the argument text on whitespace into tokens. None of the flags or states Core writes contains a space or a quote.

The contract test then asserts, for each generated command:
- `session_invocations(cmd)` is non-empty and has the expected number of invocations (2 for a Claude or Codex state, stop or
  stop-failure form with a fallback; 1 for gate forms and for the Antigravity forms);
- every invocation parses: `Cli::try_parse_from(["keitora", "session"].chain(tokens)).is_ok()`, and the parsed `state` equals
  the first token (so `idle`, `busy`, `waiting`, `offline`, or `gate`);
- the flags that must reach the recorder do: for example `idle --stdin` parses with `stdin == true`, `idle --failed` with
  `failed == true`, `busy --payload-session` with `payload_session == true`, `idle --stdin-payload --if-fully-idle` with both
  set, `gate --provider claude` with `provider == Some("claude")`.

Sources of commands (the table the test builds; use the placeholder executables `/Users/me/bin dir/keitora` for POSIX and
`C:\Users\x\bin dir\keitora.exe` for Windows, so the space and the backslashes are exercised):

| Source | How the test gets the commands |
|---|---|
| Claude, project copy | `claude::merged_hooks_settings(json!({}), BIN)`: walk `hooks.<event>[].hooks[].command` |
| Claude, launch copy | `claude::launch_hooks_settings(BIN)`: same walk |
| Claude, each `HookCmd` | `claude::hook_command(BIN, cmd, launch)` for `State("busy" / "waiting" / "idle" / "offline")`, `Stop`, `StopFailure`, `Gate`, with `launch` true and false |
| Codex, POSIX and PowerShell | `codex::build_command(BIN, cmd, windows)` for `State(..)`, `Gate`, `Stop`, with `windows` true and false (uses the public builder from D8) |
| Codex, installed JSON | `codex::merged_codex_hooks(json!({}), BIN)`: walk the same JSON shape (host shape only) |
| Antigravity, each shape | `antigravity::hook_command(args, windows, bin)` for the three `HOOK_EVENTS` args (copy the three strings into the test, and also assert them equal to what `merged_antigravity_hooks(json!({}), windows, bin)` installs), with `windows` true and false and `bin` `Some(..)` and `None` |

Quoting per platform: Claude's builder strips `\\?\` and, on Windows only, turns `\` into `/` (so pass the POSIX
placeholder to it on every host); Codex's PowerShell form keeps backslashes (pass the Windows placeholder to it with
`windows == true`); Antigravity's cmd.exe form keeps backslashes and its POSIX form does not need a Windows path.
Because the split key is `" session "`, none of this changes how the arguments parse; the placeholders only prove it.

A guard against an empty test: assert the total number of invocations parsed is at least 30 (the real count is higher; pick
the exact count when writing the test and assert that number so adding an event forces a decision).

## Tests (`#[cfg(test)]`, in the same change)

In `crates/keitora-tasks/src/hook_event.rs`:

- T1 `reply_and_state_are_both_recorded`: record `{ state: "idle", reply: Some("done", turn_id Some("t1")), session_id Some("s1") }`
  and read back `session_reply_get` (turn 1, message `done`), `session_state_get` (`idle`) and `session_ids` (`s1`).
  Add `invalid_state_writes_nothing`: an event with state `"bogus"` and a reply returns `Error::Conflict` and leaves
  `session_replies` and `worktree_sessions` empty (this pins D5). Order (reply, then state) is pinned structurally: the
  failure path of step 2 (make `session_replies` unwritable by dropping the table in the test) must leave no session row.
- T2 `repeated_turn_id_does_not_bump`: same event twice gives `Some(1)` then `Some(1)`; a different `turn_id` gives `Some(2)`;
  an empty first message is filled by a non-empty repeat.
- T3 `event_without_reply_only_writes_the_state`: returns `None`, no reply row, the state row has `session_id` as given, and
  the active task id of the worktree (claim a task first through the `SqliteBackend` test helpers used in `local_store.rs`
  tests) lands in `current_task_id`.
- T4 `no_session_id_clears_the_stored_id`: record with `Some("s1")` then without; `session_ids` is empty.

In `crates/keitora-cli/src/main.rs` tests (existing tests stay; add one):

- T4b `record_session_equals_recording_the_same_event`: for the cases `--stdin` with
  `{"last_assistant_message":"done","session_id":"s-1","turn_id":"t-1"}`, `--failed`, `--payload-session` and a bare busy call,
  run `record_session` on one temp store and `record_hook_event` with the hand-built `HookEvent` on another, then compare
  state, `session_ids`, reply turn and message (not the heartbeat).

In `tools/keitora-fake-agents` (add to `tests/hooks.rs` or a unit test beside `Hooks`):

- T5 `fake_and_cli_write_the_same_rows`: for a scripted sequence (busy, then a stop with reply `"hello"`, then busy, then a stop
  with an empty reply, then offline), run the Fake's `Hooks` on a Test home store and, on a second fresh store, call
  `record_hook_event` with the events the Fake is documented to build (`session_id: None`, `turn_id: None`). After each step
  compare the session state, `session_ids` (both empty), the reply turn and last message, and `current_task_id` (claim a task
  on both first). Ignore heartbeat and timestamps. This is the test that fails if the Fake grows its own store calls again.

In `crates/keitora-cli/src/hook_command_tests.rs` (the contract of step 5):

- T6 `claude_commands_parse`: the Claude rows of the table.
- T7 `codex_commands_parse`: the Codex rows, both shells.
- T8 `antigravity_commands_parse`: the Antigravity rows, both shells and both `bin` forms.
- T9 `session_invocations_helper_extracts_each_form`: unit tests of the helper on one literal string per shell shape (POSIX
  fallback with `||`, PowerShell with `2>$null;`, cmd.exe with `>nul 2>&1)`, Antigravity POSIX with `>/dev/null`), so a
  change to the helper cannot make T6 to T8 vacuous.

## Validation

Run from the repo root; the first two before and after each step that touches them.

```
cargo test -p keitora-tasks -p keitora-cli -p keitora-fake-agents
cargo clippy -p keitora-tasks -p keitora-cli -p keitora-fake-agents -p keitora-core --all-targets -- -D warnings
cargo test -p keitora-core hooks
```

Also: `grep -rn "session_reply_record(\|session_upsert(" tools/keitora-fake-agents` is empty;
`git grep -nE '#[0-9]{3,4}' -- <changed files>` is empty. The Fake's tests run the fake as a real child process on a Test
home; if the machine is under load, follow the repo's usual rule for heavy local runs rather than running them in parallel with a build.

## Risks

- **Two writes, not one transaction.** The reply and the state are separate commits, as they are today. A crash between them
  leaves a reply with a stale `busy`. Making it atomic needs a new transaction on both tables and is out of scope.
- **Hook rows now carry the Fake's `None` ids explicitly.** The Fake never sent ids, so no existing Fake test changes. If a later
  test wants ids on a Fake row, it adds a field to the Fake's own call, not to the recorder.
- **D5 changes one corner:** an invalid state plus a reply used to leave the reply behind. No hook or CLI path produces that
  combination.
- **The parse contract is textual.** Splitting on `" session "` breaks if Core ever installs a command whose executable is
  unquoted or whose arguments contain a space. T9 and the invocation-count assertions fail loudly in that case; fix the helper
  then, not the assertions.
- **`session_reply_record` narrowing** may break a crate that calls it outside tests. The grep in D9 decides; keep it public if it finds one.
- **Rebase:** `keitora-tasks` also changes in W1 (path resolution in `config.rs`). This work touches `lib.rs` (two lines),
  `drive_store.rs` (one attribute) and a new file only, so the overlap is small.

## Out of scope

- Moving payload parsing (`stop_capture`, `hook_payload`) into `keitora-tasks`, or sharing it with the Fake.
- Making the reply and state writes atomic, or changing the `waiting` and gate paths (`gate.rs`, `session_resume_after_decision`).
- Giving the Fake payloads, ids or the CLI's stdin handling.
- Changing any installed hook command text, flag, or the CLI's clap definitions.
- The live app's own writes to `worktree_sessions` (`keitora-live/src/sessions/mod.rs`) and `status.db`.
- Windows and macOS CI: the tests above run on Linux CI (they need no real processes except the existing Fake child-process tests, which already pass there).

## Cross-references

- `01-run-settings.md` (W1) changes `effective_config` and related path functions in `keitora-tasks` and wires the CLI's `main`;
  the Fake's `lane()` calls `effective_config` (`hooks.rs` ~line 296). W4 does not touch that call, so W1 rebases over W4 by taking its
  side of `hooks.rs` for `lane` and keeping W4's `record`. If W1's signature change forces an edit in `hooks.rs`, it edits only `lane`.
- `02-lifecycle-tests.md` (W2) removes platform gates from session tests; it neither calls nor changes the recorder. The
  parse contract test here is platform-independent by construction (both shells are tested on every OS) and so already runs
  on Linux CI.
- `03-app-model.md` (W3) touches only `keitora-app`; no overlap.
