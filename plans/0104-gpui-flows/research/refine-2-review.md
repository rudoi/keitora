# Refine cycle 2: adversarial review of the binding revisions

Scope: only the "Refine cycle 1: binding revisions" section of `proposal.md`, checked against HEAD
(`20c68e62`) and the unmerged branch `llm/andrew/keitora/0103-gpui-real-terminals` (cited as `0103:`).
Items the revisions already fix are not raised again. Severity: blocker / major / minor.

## Safety model

**N1 (blocker). The `is_transferring` skip breaks the overlay's own restart.** R-M2 has #103's
launch, restart and terminate refuse an `is_transferring` key. But a committed transfer stays
`transferring` until `transfer_settled` or the 180 s backstop (`src-tauri/src/transfer_registry.rs:310-330`;
test `transfer.rs:6451` "held until settled"; R-M5 makes the mock match). The overlay restarts
**before** it settles: `Restart` runs and `SpawnSettled` arrives first (`gpui/app/src/pane_overlay_store.rs:291-323`),
and only then does `finish` push `Settle` (`gpui/model/src/transfer.rs:331-350`). So every transfer
would end in a refused restart. The flow's own `PaneControl::kill` (codex→claude, switch) would hit the
same refusal. In Tauri, only dispatch reads the marker (`dispatch.rs:693`). The recovery hold is a
separate, narrower scope that lasts only for the transfer body (`transfer.rs:540-548`).
*Fix:* give `State` a `held` set scoped to the transfer thread's body (insert at begin, remove on return
or drop), mirroring `with_recovery_lock`. Boot resume skips held keys; rail launch and terminate refuse
them. The overlay's `session_restart` and the flow's own `PaneControl` calls are exempt. Leave
`is_transferring` for the transfer refusal only. Test: a transfer, then a restart before settle,
succeeds.

**N2 (blocker). The generic `.cmd` fake is not a safe send target, so cut the generic rule.**
#103's fake is `set /p l=` then `echo echo:%l%` in a loop (`0103:plans/0103-gpui-real-terminals/research/refine-2.md:90-92`).
- `%l%` expands before `echo` parses, so any `& | < > ^` in the sent text runs as a command in a real
  cmd.exe. R-B3's text rule (no control chars, no leading `-`) doesn't stop that.
- cmd.exe re-reads a batch file from disk line by line, so hashing it before the run pins nothing.
- "Live" means launched, not running. `Flag.live` is set when the launch is typed
  (`0103:gpui/backend-real/src/sessions/mod.rs:388-398`, `sessions/flags.rs`), and nothing clears it
  when the batch ends. So after the script exits (or after Ctrl-C then `Y`), the pane is a bare prompt
  that still counts as sendable.

The rule isn't needed anyway: OQ4's builder always installs `codex.exe` and `claude.exe`, and R-B4
prefers them.
*Fix:* keep only the strict rule. A binding running the generic fake answers inject or send with
`Unavailable("the agent in @<wt> isn't running")`. The generic `.cmd` stays runnable only through
#103's existing launch, never through a flow send. Test: inject into a generic-fake binding sends
nothing and keeps the handoff file.

**N3 (major). The strict rule rests on an unverified process-info field.** Tauri parses only pids from
`pane process-info` (`src-tauri/src/backend/herdr/cli.rs:189-200`). Its one sample with names is
hand-written (`cli.rs:726`). Whether the fork fills `foreground_processes` on Windows (there are no
process groups there) has never been checked, and a `name` is not a path.
*Fix:* take the pids from process-info. Resolve each pid's image through
`SandboxOps::process(pid)` (`0103:gpui/terminal/src/sandbox_server.rs:532`, which already reads image
facts) and require the canonical image path to equal the `VettedExe` path, with `shell_pid` as an
ancestor. An empty or missing list refuses (fail closed). Add a fork smoke to stage 7's exit check; if
Windows gives no list, record a departure: inject is unavailable until the fork reports one.

**N4 (major). Hash-then-spawn TOCTOU, and a lock that vouches for itself.** Between hashing and
`Command::spawn` (or herdr's later, asynchronous `pane run`), the file can be swapped. Also,
`fakes.lock` sits in the same `bin` it guards.
*Fix (cheapest real one):*
- Open the exe with `OpenOptionsExt::share_mode(FILE_SHARE_READ)` (no write or delete sharing) and
  `FILE_FLAG_OPEN_REPARSE_POINT`. Check the final path by handle (`GetFinalPathNameByHandleW`), hash
  from that same handle, and hold it across `spawn`. For a pane launch, hold it until N3's check sees
  the child running that image (5 s cap, else close the pane).
- While the handle is held, Windows refuses overwrite, rename or delete of the file, and of its
  parent folders. Pin that with a test.
- Take the expected hash from the build itself, not from a file in `bin`: one hash of the app's
  sibling `keitora-sandbox-fake.exe`, computed once at start (all three installed names are that same
  binary). Drop `fakes.lock`, or move it beside the root marker.

**N5 (major). "Exact child env" doesn't reach pane children; Windows details.**
- **Pane children inherit the server's env.** Anything typed into a pane gets the herdr server's env:
  the user's full env plus the sandbox overrides (`HerdrEnv::base(.., vars, ..)`,
  `0103:sandbox_server.rs:215-235`). That covers pane agents, the restart, the update line and the
  prompt watch. `check_pane_env` admits only `KEITORA_HOME`, `KEITORA_CONFIG_HOME` and `PATH`
  (`:443-489`). So a pane agent sees the real `USERPROFILE`, `APPDATA` and any `CODEX_HOME`, and the
  interactive fake can't record "exactly this list".
- **Windows ignores the home vars.** `dirs::home_dir` (`codex_env.rs:106`) resolves the profile
  through the known-folder API, not `USERPROFILE`, so the env alone never contains a real CLI.

*Fix:*
- State the boundary. Spawned roles (version probe, app-server, `exec resume`) get `Exact` and assert
  the exact list. Pane roles rest on exe identity alone, and their fake asserts only the three pane
  keys.
- Add `APPDATA` and `LOCALAPPDATA` (under `<sandbox>\user\AppData`), plus `ComSpec`, `SystemDrive` and
  `windir`. Build `PATH` already expanded, with backslashes, matching #103's pane value
  `<sb>\bin;%SystemRoot%\System32;%SystemRoot%`.
- A Rust fake starts fine with this env (`SystemRoot` is the only must-have). It must not call
  `dirs::home_dir`.
- `cmd /k` never runs under `Exact`: panes are herdr's, and std runs a `.cmd` through the system
  cmd.exe. With N2's cut, no `.cmd` is ever spawned by a flow, so the PATH question goes away.

**N6 (major). Tauri can't get a `VettedExe`.** `CodexLauncher` takes a `VettedExe` that "only the guard
can build", but the guard lives in `gpui/backend-real`, and `src-tauri` must call the same core launcher
(R-M1).
*Fix:* define `VettedExe` in core with `pub fn host_trusted(PathBuf)` for Tauri. Ban it in
`gpui/backend-real/clippy.toml`; `flows/guard.rs` is the single `#[allow]`. Separately,
`resolve_env` must not include the version probe: Tauri's codex→claude never probes
(`transfer.rs:961-963`), only claude→codex does (`:814`).

## Transfer steps (focus 2)

**N7 (major). The "shared step-order test" can't run on Tauri, and the two orders must differ.**
- **No runtime for the Tauri side.** `TransferCtx` holds a `&tauri::AppHandle`
  (`transfer.rs:553-563`) and `ProgressEmitter` emits through it (`:674-684`). `src-tauri` doesn't
  enable tauri's `test` feature (`Cargo.toml:23`).
- **GPUI must guard first.** In codex→claude, GPUI must run the guard before `release_session`.
  Otherwise a refusal after the kill becomes Tauri's `HandoffSummary::unavailable` and still persists
  `cli=claude` (`:964-968`), stranding the worktree.

*Fix:* drop the cross-host test. A core test pins GPUI's order, and Tauri's order stays pinned by the
moved and kept `FakeBackend` sequence tests. Steps whose extraction would still change Tauri, with the
binding constraint for each:
- `release_session`: the `PaneControl` adapter must pass the `PtyBackendError` Display through
  verbatim (`:1022`, `:1032`, `:1038`) and keep `ListSessions → Kill → IsLive*`.
- The persist step: `Persisting` emit, trail and `record_resume` stay inside the
  `commit_then_persist` closure, after `mark_committed` (`:847-881`).
- The switch: `refresh_integration` runs **after** the recovery lock is released and **before** the
  `worktrees://changed` emit (`agent_switch.rs:146-160`). It is not an "after persist" hook inside the
  gate.
- `changes_worktrees` emits after the recovery lock (`transfer.rs:550-554`).

**N8 (major). Stage 1 is not a verbatim `git mv`; here is what must move together.**
- **A (free):** `transfer_registry.rs` uses only `log`. `global()`, `trail` and `trail_warn` move too,
  re-exported, and are banned by clippy.
- **B:** `codex_env.rs` minus `probe_codex_env_from_machine` (`:102-106`); it already re-exports
  core's `version`.
- **C (one cluster):**
  - `transfer.rs`'s pure and process code;
  - `fake_app_server.rs` (it uses `super::EXTERNAL_AGENT_IMPORT_COMPLETED`; the module is declared
    `#[cfg(test)]` at `transfer.rs:54`);
  - its prerequisites: `ResumeRecord` (`backend/mod.rs:324`), `CODEX_NO_UPDATE_CHECK`
    (`backend/herdr/agent.rs:27`, used at `transfer.rs:2398`) and `truncate_at_char_boundary`
    (`herdr/mod.rs:1639`);
  - `configure_command` maps to `keitora_core::procs::hide_window`;
  - `kill_group_kill` (`platform.rs:35`/`84`) goes with `AppServer`'s kill (`transfer.rs:3116`), so
    core's `nix` dependency is a **stage 1** item, not stage 2;
  - `process_is_alive`, for the real-spawn smoke tests (`:6016`).
- **Can't move in stage 1** (it rests on `PtyBackend`, `RecoveryHandle`, `DispatchGate` or tauri):
  - `release_session_with` (`:1014`), `record_resume` (`:753`) and `refuse_terminated`;
  - `with_recovery_lock`, `persist_under_gate`, `off_runtime` and `load_project`;
  - `TransferCtx` and `ProgressEmitter`, the async bodies, and every `#[tauri::command]`.
- **Tests that stay:**
  - recovery hold (`:3401`) and terminated (`:3468`);
  - the four `release_codex_session_*` tests (`:6261-6309`);
  - the two gate tests (`:6379`, `:6392`);
  - the `CLAUDE_CONFIG_DIR` `set_var` test (`:3837`);
  - `agent_switch` FakeBackend tests (`agent_switch.rs:181`, `276`), so `check_switch` and
    `switch_plan` move without them.
- **Visibility:** `pub(crate)` items Tauri still calls become `pub` (for example
  `commit_then_persist` and `handoff_summary_path`). The self-scan's `include_str!("transfer.rs")`
  (`:6363`) must point at the new files.

*Fix:* split stage 1 into 1a (move the prerequisites and `nix`, re-export them) and 1b (split
`transfer.rs` with the lists above), each with the m6 count proof.

## Drive (focus 4)

**N9 (major). Nothing wakes the quick refusal or the served `read`.** R-fc10's revision covers `drives`
and `drive_prompts`. The CLI inserts into `drive_requests` (`drive_store.rs:1052-1056`), so a new
pending row never moves the revision.
*Fix:* add `MAX(id)` and the pending `COUNT` of `drive_requests` to `drives_revision`. When the revision
moves for a sandbox DB, run `drive_requests_pending()` and serve or refuse each row. This step emits
no event.

**N10 (major). The exact CLI contract, and the gates `read` must keep.**
- **Claiming a row.** Call `drive_request_begin(id)` first (a `pending→running` compare-and-set,
  `drive_store.rs:1170`) and skip the row on `false`. Then call
  `drive_request_resolve(id, status, reason, result)`, valid from `pending|running|pending_confirm`
  (`:1198-1217`).
- **Refused.** Call `resolve(id, "refused", <reason>, "")`. The CLI's poll sees a resolved row and exits
  5 (`crates/keitora-cli/src/drive.rs:940-948`).
  - `read` prints
    `{"worktree","source":"pane","request_id","status":"refused","reason","lines","timed_out":false}`
    with the human line `  Refused read of @<wt> (<reason>)` (`:1181-1202`).
  - `send` prints `  Refused send to @<wt> (<reason>)`.
  - A `send` without `--wait` has already exited 0 ("filed"); only `keitora wait` shows the refusal
    (`send_refused`). Note that at `review_gate`.
- **Served `read`.** Call `resolve(id, "applied", "", tail_cap(text, DRIVE_READ_RESULT_MAX))`. The
  result is **plain text, not JSON**, with a 64 KiB cap. The CLI prints
  `{"worktree","source":"pane","text","truncated":len>=65536,"lines"}` and exits 0 (`:1169-1179`),
  mirroring Tauri's `deliver_read` (`src-tauri/src/drive.rs:2255-2259`). A read failure becomes
  `refused` with `could not read @<wt>: <e>`.
- **Gates before reading.** Re-check Tauri's gate (`src-tauri/src/drive.rs:1006-1030`) at begin time:
  - project not open;
  - an unknown worktree;
  - `@<wt> is not driven by @<x>`;
  - terminated → `@<wt> is terminated; launch it from the rail first`.

  A paused drive allows `read`.
- **Line limit.** R-M3b's `--lines <1..=500>` refuses valid requests. `DRIVE_READ_LINES_MAX` is 2000
  (`keitora-tasks/src/drive.rs:64`; Tauri clamps to it, `src-tauri/src/drive.rs:959-963`). The
  classify arm must allow `1..=2000`.

## Agent updates

**N11 (major). The `ShellFamily::Cmd` sentinel prints a stale exit code.** In interactive cmd,
`%ERRORLEVEL%` in `"<prog>" <args> & echo …:%ERRORLEVEL%` expands when the whole line is parsed, before
`<prog>` runs.
*Fix:* render `"<prog>" <args> & call echo __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%`, or type the echo
as a second line. Args must pass `AGENT_METACHARS` (`0103:sandbox_server.rs:68`) and hold no `%` or
`!`. Test: the fake `npm` exits 3, and the outcome is 3.

## Smaller holes

**N12 (minor). The resume shapes don't fit #103's classifier.** `classify_sandbox` takes exactly
`["pane","run",pane,typed]` with `typed` fully quoted (`0103:sandbox_server.rs:400-416`), so
`"<abs>" resume <id>` fails `quoted()`.
*Fix:* add one arm where `typed` matches `^"<abs under bin>"( resume| --resume) [0-9A-Za-z-]{1,64}$`.
`LiveReadOnly` and `allow::classify` refuse it. Update #103's tests that expect `run p1 <fake_agent>`
(`0103:sessions/tests.rs:178`, `371`) for launch by CLI.

**N13 (minor). Clippy bans only see direct calls.** Core transfer code resolves ambient paths
internally: `handoff_summary_path` and `transfer_scratch_dir` (`transfer.rs:2491`), the
`CLAUDE_CONFIG_DIR`/home lookup, and `persist_worktree_cli` (`:2524`).
*Fix:* extend R-m7's core scan over `transfer/*.rs` production code to forbid `dirs::`, `temp_dir(`,
`env::var`, `user_config_path` and `global()`. The resolving wrappers live only in `src-tauri`.

**N14 (minor). `test-support` feature unification.** The fake binary enables
`keitora-core/test-support` in the same workspace. Then `cargo clippy --workspace --bins`
(`ci.yml:88`) and any workspace build compile `fake_app_server` into the app's core as well.
*Fix:* move the fake protocol into its own small crate that core's tests dev-depend on and the fake
binary depends on.

**N15 (minor). The 8 KiB send cap vs an uncapped handoff.** Tauri types the formatted summary at any
length (`transfer.rs:1120-1124`).
*Fix:* when it's over the cap, answer `Unavailable("the handoff summary is over 8 KiB")` and keep the
file. Record this as a departure.

**N16 (minor). Stage 7 "after #103" contradicts R-B4's stacking.** If the branch stacks on #103's tip,
#103's code is there from stage 1, and #104 then edits #103's unmerged files throughout.
*Fix:* stages 1-6 stay off #103's files, based on `gpui-poc`. Rebase onto #103 only at stage 7.

## Cut safely (focus 5)

- The generic-fake send rule (N2): the per-CLI fakes cover the sign-off.
- `fakes.lock` as a file in `bin` (N4): use the build's own hash instead.
- The cross-host step-order test (N7): it can't run, and the two orders differ by design.
- Optionally, `drives_revision`'s `group_concat`: `LocalStore::data_version()` (the CLI uses it,
  `keitora-cli/src/drive.rs:849`) on a connection the poll keeps per sandbox DB catches every write,
  `drive_requests` included, in one pragma. At worst it refetches drives after a task change.
