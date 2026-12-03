# 0202: the sandbox fake writes hook rows and Stop replies

## Goal

A sandbox lane's agent is `keitora-sandbox-fake`, run in a pane under each CLI's name. It writes no
session hook rows and no `session_replies`. As a result:
- a sandbox lane never reads idle-with-agent on its own (tests seed hook rows by hand);
- `keitora wait` never finishes after a drive `send`, since it waits for the Stop hook's reply turn
  to reach the delivery's `awaiting_turn`.

This makes the fake behave like an agent whose Keitora hooks are installed. It lets a sandbox drive a
lane end to end (send, then wait), and adds that smoke test. The fake also reads a bracketed paste,
which is how the preview now delivers multi-line sends.

## What the real hooks do

`keitora session <state>` (`crates/keitora-cli/src/main.rs`, `run_session` → `record_session`)
resolves the project from the working directory (`keitora_tasks::resolve`, registry first) and opens
its `LocalStore` at `config.db_path`. With `me` as the worktree name (the git toplevel's base name), it
then:
- on a Stop hook (`idle --stdin`): records the turn's last reply first
  (`session_reply_record_for_turn(me, message, turn_id, session_id)`), then the state;
- always: `session_upsert_with_id(me, state, active_task, None, session_id)`.

The order matters: whoever sees `idle` already sees the turn.

## Design

1. **A hooks module in the fake** (`crates/keitora-sandbox-fake/src/hooks.rs`), used only by a pane
   launch:
   - `Hooks::open(root)` returns `Option<Hooks>`. It refuses unless all of these hold:
     - `KEITORA_HOME` and `KEITORA_CONFIG_HOME` are set and inside the sandbox root;
     - the project resolves from the cwd through `keitora_tasks::resolve()`;
     - its `db_path` is inside the root.
   - The fake calls `keitora_tasks::allow_live_paths()` first, as the CLI does. It is a binary, and in
     a workspace test build feature unification arms the live-path guard, which would refuse its
     `KEITORA_*` overrides. The guard isn't what keeps the fake out of a live home; the
     inside-the-sandbox checks above are.
   - `me` is the cwd's base name: the pane is created at the worktree root, so it equals the CLI's
     git-toplevel name without running git.
   - A failure is written to `<name>.hooks` beside the fake and the agent carries on, as a hook
     never breaks its agent.
   - Its calls mirror `record_session`:
     - `start()`: `idle`, like a session-start hook, so the lane reads idle-with-agent;
     - `prompt()`: `busy`, like a prompt-submit hook;
     - `stop(reply)`: `session_reply_record_for_turn(me, reply, None, None)`, then `idle`;
     - `end()`: `offline` on `exit`.
2. **Input**: `TypedLines` becomes `Prompts`.
   - A bracketed paste (`ESC[200~ … ESC[201~`) is part of the prompt being typed, newlines and all:
     a newline inside it never submits.
   - A `\r` or `\n` outside a paste submits.
   - The fake turns bracketed paste on (`ESC[?2004h`) right after its banner, as real agents do.
   - A prompt of several lines is answered line by line. `echo` keeps its meaning per line, and
     `exit` alone still exits.
3. **Pane loop**: `start()` after the banner. For each submitted prompt that isn't empty or `exit`:
   `prompt()`, then print the answer, then `stop(answer)`. `end()` runs on `exit`.
4. **Dependency**: the fake gains `keitora-tasks`, with no features. The manifest's note ("serde_json
   only: never keitora-core") becomes "never keitora-core": its test doubles must not unify into an
   app build, and keitora-tasks carries none.

## Tests

- **Unit (fake):**
  - `Prompts` splits typed lines as before (`\r`, `\n`, `\r\n`);
  - a bracketed paste with newlines plus Enter is one prompt;
  - text typed before a paste joins it;
  - an unclosed paste ends at end of input.
- **Integration (fake, `tests/hooks.rs`, Windows and Unix):**
  - The test builds a minimal sandbox on disk: the marker, a registry with one project whose main
    worktree is the cwd, and that project's `keitora.toml`.
  - It runs the built fake as `claude` with piped stdin, the pane env, and that cwd. It types a line,
    then a bracketed two-line paste, then `exit`.
  - It asserts:
    - the session row went `idle` → … → `offline`;
    - two reply turns were recorded, with the answers as their messages;
    - nothing was written outside the sandbox.
  - A run whose `KEITORA_HOME` is outside the root writes nothing, and the agent still answers.
- **Smoke (`gpui/backend-real/tests/sandbox_drive.rs`):**
  - Gated on `KEITORA_TEST_HERDR_BIN`, like the real-server tests, and skipped otherwise.
  - A sandbox with the built fakes and the preview backend run over a real sandbox server, launching
    `alpha`. The test waits for the lane to read idle-with-agent from the fake's own row (no seeding),
    then files a drive `send` (one line, then a multi-line block) as `keitora send` does.
  - It asserts:
    - each row is applied;
    - `session_replies` reaches the delivery's `awaiting_turn`, the condition `keitora wait` finishes
      on;
    - the fake's `.input` hex log shows one bracketed block for the multi-line send.
  - It is run once, on a quiet machine, against the pinned fork build.

## Out of scope

- **Codex's and Antigravity's hook payload shapes:** the fake records what the CLI records, and never
  goes through the CLI.
- **The preview's own hook writer** for sandbox worktree files: unchanged.
- **Live serving:** #199.

## Refine

A Sonnet fact-check and an Opus adversarial review ran on this plan, and a ConPTY probe settled the
paste question.

### The probe

The probe ran the fake under a bare pseudo console and under herdr's flags (`0x7`) and typed
`ESC[200~a\nb ESC[201~\r`:
- **In the console's default cooked mode:** conhost strips both markers and drops the newline inside
  the paste, so the fake reads `ab\r\n`. A multi-line send would arrive as one joined line.
- **With `ENABLE_VIRTUAL_TERMINAL_INPUT` on and line input and echo off:** the bytes arrive exactly as
  sent (`1b 5b 32 30 30 7e`, `61 0a 62 1b 5b 32 30 31 7e 0d`).

### Binding revisions

- **R1: raw VT input.** A pane launch on a Windows console turns VT input on and line input and echo
  off before reading. Processed input stays on, so Ctrl+C still ends it as before. Off a console (a
  pipe in tests) nothing changes. With no console echo, the fake writes each submitted prompt itself
  (its lines joined by `\r\n`), then its answer and the prompt. The screen reads as before
  (`claude>echo x`, then `x`, then `claude>`). This needs a normal Windows-only `windows` dependency
  (Console only). A `console.rs` test pins the probe under both flag sets: the hex log carries the
  markers and the newline, and the screen shows one prompt answered.
- **R2: no `keitora_tasks::resolve()`.** It honours `KEITORA_PROJECT`, runs git, walks up past the
  sandbox, and can migrate a legacy config, which writes files. The fake instead:
  - loads `<KEITORA_CONFIG_HOME>/keitora/keitora.toml` with `UserConfig::load_from` (read only);
  - considers only projects whose `keitora.toml` exists;
  - resolves each with the sandbox policy the preview uses (`effective_config_with` and
    `ResolvePolicy::sandbox(root)`);
  - takes `me` as the one worktree whose path is canonically the cwd (none, or more than one,
    refuses);
  - requires the canonical `db_path` inside the root.
- **R3: env checks first, then `allow_live_paths()`.** Before any resolver runs:
  - `KEITORA_HOME` and `KEITORA_CONFIG_HOME` are absolute, and canonically equal `<root>/home` and
    `<root>/config` (the exact paths `env_problems` already demands);
  - neither lies in any of `keitora_tasks::live_homes()`;
  - `KEITORA_PROJECT` is unset.

  Only then does the fake call `allow_live_paths()`, which a workspace test build needs because
  feature unification arms the live-path guard.
- **R4: one connection per hook call.** Each call opens, writes and drops its connection, re-checking
  the database is inside the root, so `tasks.db` and its WAL are never held (Windows teardown).
  Within a call the reply goes before the state, as the CLI writes them. A failure, a busy database
  past its timeout included, goes to `<name>.hooks` and the agent carries on.
- **R5: `offline` only on `exit`.** End of input or a kill writes nothing. A closing pane can then
  never land `offline` after the next launch's reset and its new fake's `idle`.
- **R6: settle hold.** The preview clears a send's 30 s settle hold when the row's state or its
  one-second heartbeat moves. The fake's busy and idle land within one second of the idle the preview
  read, so the fake keeps each `idle` in a later wall-clock second than its previous `idle`, sleeping
  to the next second when it must. The smoke asserts a second send is served well under 30 s.
- **R7: startup order.** Raw console mode first, then the banner, `ESC[?2004h` and the prompt, then
  `start()` (`idle`), then reading. If the launch's "seen running" check then fails and closes the
  pane, an `idle` row is left behind. That is harmless: the overlay shows a lane with no binding as
  offline.
- **R8: turn rules.**
  - One turn per submitted prompt, whose message is the answer lines joined by `\n`.
  - An empty prompt records nothing.
  - Only a whole prompt equal to `exit` exits; an `exit` line inside a paste doesn't.
- **R9: the app's session smoke.** Its background step waits for the lane to show `Starting` before
  writing `waiting`. With the fake writing `idle` at once, the rail goes straight to present and idle.
  The step accepts either as the baseline, still requiring the lane not to show `waiting` before it
  writes `waiting`, and its docs say so.
- **R10: tests.**
  - `tests/hooks.rs` starts the fake with `env_clear()` and a pane env built from scratch, in a
    sandbox inside its own temp parent. Afterwards it asserts the parent holds only the sandbox.
  - Its refusal cases each write nothing while the agent still answers: a home outside the root (a
    second temp folder, asserted empty), a relative `KEITORA_CONFIG_HOME`, a set `KEITORA_PROJECT`,
    and a `db_path` outside the root.
  - `roles.rs`'s exact-output assertions take the new `ESC[?2004h` and the fake's own echo.
- **R11: the smoke proves `wait`'s condition.**
  - It binds the drive first, as `keitora drive` does.
  - It reads the sandbox's `status.db` and asserts it reads not ready, so `wait` takes the reply-turn
    path.
  - It asserts no `drive_turns` exist for the delivery, and the reply turn is at least
    `awaiting_turn`.

  It mirrors `wait` rather than running it, since `keitora-cli` has no library. `sandbox_dispatch.rs`
  drops its hand-seeded `idle` and waits for the fake's own row.
- **R12: notes.**
  - `ESC[?2004h` turns on the app's own bracketed paste into fake panes, which the fake now parses.
  - A row written with no session id stores NULL, as the CLI's does.
  - The manifest note names `keitora-tasks` (it brings rusqlite) and `windows`, and says the fake
    never turns on `live-path-guard`.

## Built

- **`keitora-sandbox-fake` (pane launch):**
  - Raw VT console input on Windows (processed input kept), with its own echo of each prompt.
  - `ESC[?2004h` after the banner.
  - `Prompts` replaces `TypedLines`: a bracketed paste is part of one prompt.
  - `src/hooks.rs` writes the session rows:
    - the env checks (R3) run before `allow_live_paths()`;
    - the lane is resolved from the sandbox registry under the sandbox policy (R2);
    - each call opens and drops its own connection (R4);
    - the writes are `idle` at start, `busy` per prompt, the reply then `idle` (each `idle` in a
      later second), and `offline` only on `exit`.
- **Tests:**
  - unit tests for paste parsing and the env refusal;
  - `tests/hooks.rs`: turns, `offline`, idle at start, and four refusals that each write nothing;
  - `tests/console.rs` pins a paste under both console flag sets;
  - `roles.rs`'s exact output takes the new escape.

  A mutation that skipped the home check turns the refusal test red.
- **The app's session smoke:** the background step takes a present, idle lane as its baseline.
- **Real-server smokes:**
  - `sandbox_dispatch.rs` waits for the fake's own idle.
  - The new `sandbox_drive.rs` sends a line and then a pasted block, and asserts:
    - each is served;
    - each delivery's turn is answered by the fake's Stop reply, with no `drive_turns`;
    - the status file isn't fresh;
    - the block arrived as one bracketed paste;
    - the second send went through well inside the settle hold.

  The two share `tests/common`, since a process confines itself to one sandbox.
- **Real-server runs:** the dispatch, drive and fake real-server tests all passed against the local
  sidecar build (`0.9.5-keitora.c8f8f0648667`). The pinned build (`8486028781c6`) isn't built on
  this machine.

## Quality pass and land prep

- **`/code-review high`:** seven findings, all fixed.
  - The session smoke's background step waits for the fake's own idle, so the fake's start-up row
    can't land after the `waiting` the step writes.
  - The fake puts its console mode back when it ends.
  - The byte that breaks an escape goes back to the parser.
  - Only a typed `exit` exits.
  - Control bytes are echoed as nothing.
  - The wait for a new idle second is bounded.
  - The manifest note is corrected.
- **`/simplify`:**
  - Fixed:
    - `keitora_tasks::path_key::disk_key` is public, and the fake's checks (its old `norm` and
      `same_path` included) use it;
    - hooks that are refused write nowhere instead of being absent;
    - the CLI's `session_upsert` and `session_reply_record` wrappers are called;
    - one sleep spaces the idles;
    - the registry path comes from the checked root;
    - the paste-marker match is simpler, with a test pinning the markers to the terminal's;
    - `common::start` serves both real-server smokes, and the dispatch smoke's stale doc is fixed.
  - Skipped:
    - one `keitora-tasks` call shared by the CLI's `record_session`, the fake and
      `Sandbox::write_hook_at`;
    - the root fix for the settle hold, which only clears when the row's state or its one-second
      heartbeat moves (a row version or a millisecond heartbeat would let the fake drop its idle
      spacing);
    - merging `Prompts`' two carriage-return flags;
    - shared helpers for the fake's test files.
- **Validation** (rebased onto gpui-poc b16dd9e7):
  - every commit builds; fmt and three clippy runs are clean;
  - the bins with perf and screenshot, `yarn test`, and the macOS and Linux cross-checks with clippy
    are green.
  - `cargo test --workspace` first failed twice in backend-real:
    - a test reading the fake's banner off its source still expected one line without the paste
      escape. It is fixed, and backend-real is green again (422 plus its integration tests).
    - `a_missing_db_is_refused_and_never_created` failed under the full run's load and passed four
      times alone.
- **Real-server runs** (dispatch, drive, and the fake's own): green against the local sidecar build
  (`0.9.5-keitora.c8f8f0648667`). It counts for the pin: `c8f8f06` and the pinned `8486028` have
  byte-identical source trees (publishing only rewrote commit identities). Nothing is owed.
