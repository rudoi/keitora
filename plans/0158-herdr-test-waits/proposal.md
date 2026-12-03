# 0158 — Fork tests that wait on events, not the clock

Task #158, in the keitora-herdr fork. The fork branch is `keitora-158`, from the fork's
`keitora` at `bc26c98`. The plan lives on `llm/andrew/keitora/0158-herdr-test-waits`. Fork
commits carry no co-author line, per the fork's AGENTS.md.

## The flakes

1. **`app::tab_bar_status::tests::status_command_reports_its_sanitized_last_line`**
   (`src/app/tab_bar_status.rs`)
   - It runs a real shell command (`echo old & echo final` on Windows) with a 2 s command
     timeout, and waits 3 s for the event.
   - Under load, spawning the shell can take longer than 2 s. The command then finishes as
     `Err("timed out after 2s")`, and the bare `matches!` assert fails with no clue why.
   - Its sibling `status_command_drains_large_output_and_keeps_the_last_line` (Unix only)
     has the same shape.
2. **`server::headless::tests::notification_show_api_preserves_colon_in_forwarded_title`**
   - The client's message goes through the test writer's drain thread
     (`ClientWriter::test_channel`), and the test waits 100 ms for it.
   - The API response channel also has a 100 ms wait.
3. **`server::headless::tests::terminal_bell_targets_foreground_client_only`**
   - It waits 100 ms for the foreground bell on that same drain thread.
   - Its two "nothing arrived" checks are 50 ms waits, and they fail in the other
     direction: a late bell would slip past them and the test would pass when it
     shouldn't.
4. **Stale doc comments from the rename:**
   - `src/main.rs:70` (`DEFAULT_CONFIG`, printed by the CLI) says
     `~/.config/herdr/config.toml`.
   - `src/persist.rs:3` says `~/.config/herdr/session.json`.
   - The app folder is now `keitora-herdr` (`keitora-herdr-dev` in debug builds,
     `config::app_dir_name`). On Windows it's `%APPDATA%\keitora-herdr`, and a named
     session stores under `sessions/<name>/`.

## Design

- **Waiting for something to arrive is a blocking receive** with a generous ceiling (30 s)
  and a message that names what never came. A passing run returns the moment the
  message lands, so the long ceiling only costs time when the test is already failing.
  - New headless test helper: `recv_message(rx, what) -> ServerMessage`.
  - The API response uses the same ceiling.
- **"Nothing arrived" is a marker handshake, not a timed wait.**
  - New helper `assert_nothing_queued(server, client_id, rx, why)`. It sends a marker
    (`ServerMessage::ClientShellError { message: "test marker" }`) to that client through
    `send_to_client`, the same writer and drain thread as the event's message.
  - It then requires the marker to be the *next* message. Each writer's queue is FIFO, so
    anything the event sent would have arrived first.
  - This is deterministic in both directions: it neither flakes under load nor passes on a
    late message.
- **Tab-bar status tests:**
  - The command timeout becomes 60 s; that is the configured maximum's range, and what is
    under test is the sanitising, not the timeout.
  - The outer wait is a few seconds longer, and the failure message names it.
  - The assert prints the event when it doesn't match, so a timed-out command reads as
    such.
  - Both tests with this shape (sanitized, and drains-large-output) get the change. The
    timeout-specific tests (`status_command_timeout_starts_before_task_is_polled` and the
    refresh-loop ones) keep their timing on purpose and stay as they are.
- **Docs:** both comments name the real folders.

Out of scope:
- **The other 100 ms waits elsewhere in `headless/tests/mod.rs`.** They're the same class,
  but not named in this task. A follow-up can adopt the helpers.
- **The integration env helper and `config_dir`,** which another lane is changing under
  #157.

## Tests

- **The helpers are tested themselves:**
  - `assert_nothing_queued` fails when a message is already queued ahead of the marker
    (red), and passes on a clean queue.
  - `recv_message` returns the queued message.
- **Validation:** the full suite (unit plus every integration binary, `--no-fail-fast`), run
  twice:
  - plain;
  - with `NoDefaultCurrentDirectoryInExePath=1` and an empty `XDG_CONFIG_HOME`.
  Every `HERDR_*` is stripped in both. The three target tests then run 5x alongside a
  `-j 4` build, for load.

## Revisions after refine (binding)

A fact-check (sonnet) and an adversarial review (opus) ran against this plan and the fork's
code.

- **R1. The headless tests use the fork's threadless test writer.** This replaces the
  marker handshake and the 30 s ceiling above.
  - **Why it works:** both paths send synchronously inside the handler.
    - The bell: `send_to_foreground_client` → `send_to_client` → `control.send`.
    - The notification: `send_to_client_shells` → `control.send`.
    - The API response: `respond_to.send`, inline.
  - **So the tests read exactly what was queued, with no waiting.** Each uses
    `ClientWriter::test_queued`, and keeps a clone (clones share the queue).
    `test_pop_writes` takes what the writer thread would write, in order.
  - **They're stricter than before:**
    - "Nothing arrived" is exact, and it covers the render lane too. The old
      `test_channel` render sends skipped the queue and went to a receiver the test
      threw away.
    - "Exactly one bell" is now asserted.
  - **New helpers:** `queued_test_writer()` and `decode_test_writes(writer)`. The second
    is lifted from `StreamTestClient::writes`, which now calls it. `StreamTestWrite`
    derives `PartialEq`.
  - **The response is read with `try_recv`.** It's queued before the handler returns, and
    the old 100 ms wait there was never the flake.
- **R2. The tab-bar command timeout is 60 s,** which is valid: `spawn_status_command`
  doesn't clamp it, and the configured range is up to 3600 s. The wait is 65 s, so a
  command that times out still reports its error, and the assert prints the event.
  - The deadline is set before `tokio::spawn`, so runtime scheduling and shell start both
    count against it. That is the root cause under load.
- **R3. The docs name the data dir:**
  - `~/.config/keitora-herdr` (`%APPDATA%\keitora-herdr` on Windows, `-dev` for debug
    builds);
  - `sessions/<name>/` for a named session.
  - `XDG_CONFIG_HOME` still takes precedence, as `config_dir` documents.
- **Red/green:** the change removes waiting entirely, so the old flakes have no
  deterministic red to show. The load runs (5x alongside a `-j 4` build) are the evidence.
  The old tests' sensitivity is the measured 100 ms and 2 s windows under that load.

## Built

- **Fork commits on `keitora-158`** (no co-author line):
  - `6a9af76` `test: read the bell and notification writes without waiting, and give status commands room to start`
  - `0542f2f` `refactor(test): share the status command output wait and the queued test writer`
- **Load runs:** the three target tests passed 5/5 alongside a `-j 4` workspace check.
- **Full suite** (unit plus every integration binary, `--no-fail-fast`, every `HERDR_*`
  stripped):
  - With `NoDefaultCurrentDirectoryInExePath=1` and an empty `XDG_CONFIG_HOME`: green.
  - Plain: one deterministic failure, outside this change:
    `app::api::tests::agent_explain_evaluates_with_server_manifest_cache` (`idle`, not
    `blocked`). With `XDG_CONFIG_HOME` unset it reads the real
    `%APPDATA%\keitora-herdr-dev`, where earlier test runs left an `agent-detection`
    cache. This is test isolation in the config dir area, which belongs to the other
    lane's task; reported, not fixed here.

## Quality pass

- **`/code-review high`:** no defect in the change.
  - **Taken:** the docs now say that `XDG_CONFIG_HOME` and `HERDR_CONFIG_PATH` take
    precedence.
  - **Reported as follow-ups (they existed before this change):**
    - About 38 more short `recv_timeout` waits in `headless/tests/mod.rs`. The clipboard
      test is a twin of the bell test.
    - An empty `XDG_CONFIG_HOME` makes `config_dir()` relative to the working directory.
      It's the other lane's config dir work: my empty-XDG run left a
      `keitora-herdr-dev/plugins` folder in the worktree, now deleted.
    - The Unix-only reload test's 500 ms start window.
- **`/simplify`:**
  - **Taken:**
    - One `status_command_event` helper, with the wait derived from the timeout.
    - The two hand-built queued writers use `queued_test_writer`.
  - **Skipped:**
    - A client-insert helper: it would be a file-wide pattern.
    - A deadline that starts after spawn: shell start would still count, and it would
      change production.
    - Making the threadless writer the default: 55 callers read the channels, and the
      thread path is worth exercising.
