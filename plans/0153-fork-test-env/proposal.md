# 0153: fork tests that fail on Windows dev boxes

ren's box failed four fork tests that passed in my #146 run (3,447). The fork's `keitora` branch is
at `c9ed111`.

## What differs (found, not guessed)

- **My #146 runs only covered `--bin keitora-herdr`.** That is the unit test binary; the
  `tests/*.rs` integration binaries never ran. ren ran plain `cargo test`.
- **Run here with every `HERDR_*` stripped,** under four environments: clean, plus ren's three
  differences one at a time and together. Those differences are
  `NoDefaultCurrentDirectoryInExePath=1`, `XDG_CONFIG_HOME` set but empty, and a set
  `XDG_STATE_HOME`.

| Test | Clean env | Cause |
|---|---|---|
| `session_delete` `delete_session_preserves_differently_cased_name`, `delete_session_removes_exact_stopped_name_only` | fail | A stale app folder name |
| `windows_server_security` `server_integrity_requires_startup_consent_on_both_endpoints` | fails after the 30 s readiness timeout | A stale app folder name |
| plugins `windows_plugin_pane_commands_resolve_from_plugin_root_with_cwd_override` | passes | Fails whenever `NoDefaultCurrentDirectoryInExePath=1`; an empty `XDG_CONFIG_HOME` changes nothing |

- **Stale app folder.** The rename commit changed `config::app_dir_name()` to
  `keitora-herdr-dev` (debug builds) and `keitora-herdr` (release builds). The integration tests
  still build session and config paths under `herdr-dev` / `herdr`:
  - In `session_delete` the binary never sees the session the test made, so deleting it "succeeds".
  - In `windows_server_security` the test waits for sockets in a folder the server never uses.
  - The same stale literal is in `api_ping`, `auto_detect`, `cli/harness`, `client_mode`,
    `live_handoff`, `machine_api`, `machine_setup` and `server_headless`. Those tests pass today,
    so either the path is unused or they pass without exercising what the path was meant to set
    up.
- **`NoDefaultCurrentDirectoryInExePath`.** Agent shells set it. The plugin test's `path` and
  `default` panes run `cmd.exe /d /c slot.cmd`. With the variable set, cmd does not look in the
  current folder for a bare `slot.cmd`, so the capture is never written and the 5 s deadline fires
  (`plugins/mod.rs:1000`).
- **Not reproduced:** ren also saw `running_plugin_command_keeps_its_files_after_app_teardown` and
  `non_cli_plugin_consumers_refresh_global_enabled_state` fail. They pass here under all four
  environments, as does ren's one-off integration-env cascade. Not chased further.
- **Seen once here, unrelated:**
  - `app::tab_bar_status::tests::status_command_reports_its_sanitized_last_line` failed once in the
    full run. It runs a shell command with a 2 s timeout, so it fails under load.
  - This is a follow-up, not this task.

## Proposal

1. **Integration tests use the fork's app folder.** Replace every `"herdr-dev"` / `"herdr"`
   app-folder literal in `tests/` with `"keitora-herdr-dev"` / `"keitora-herdr"`, the values
   `app_dir_name()` returns.
   - Integration tests can't call the binary crate's private function, so the literal stays, but
     now with the right value.
   - Every integration binary must pass afterwards. If a test that passed only by accident now
     fails, it gets fixed here if the fix is in the test, or reported if it isn't.
2. **The plugin test names its script by path.** Use `cmd.exe /d /c .\slot.cmd ...` for the `path`
   and `default` panes. That stays inside what the panes check:
   - `cmd.exe` is still found through PATH;
   - the explicit relative script resolves against the pane's cwd, which is what the test checks;
   - it no longer depends on cmd searching the current folder.
3. **`src/session.rs` `unique_test_path`** (Unix-only) gets the process-wide `AtomicU64` counter,
   as the other helpers got in #146 and #149.
4. **Each fix proves itself red then green:**
   - The plugin test fails with `NoDefaultCurrentDirectoryInExePath=1` before the change and
     passes after.
   - The two integration binaries fail before and pass after.
   - The Unix-only helper can't run on Windows. It is checked by reading the code and, if the Linux
     target is available, by `cargo check --target x86_64-unknown-linux-gnu --tests`.

## Validation

All runs are isolated: every `HERDR_*` stripped, scratch XDG, and the pinned Zig used read-only.

- The whole fork suite, unit and integration (`cargo test -p herdr --no-fail-fast`), run twice:
  - once with `NoDefaultCurrentDirectoryInExePath=1` and an empty `XDG_CONFIG_HOME`, as on ren's
    box;
  - once in the clean environment.
- Fork clippy with `-D warnings`, and `cargo fmt --check` (clean since #148).

## Commits

- **Fork, branch `keitora-153` from `c9ed111`:** no AI co-author line.
  1. `test: point integration tests at the keitora-herdr app folder`
  2. `test(plugins): run the pane fixture script by path`
  3. `test(session): add a counter to the unique test path`
- **Keitora:** the plan docs. No pin bump, since everything is test-only.

## Refine verdict: approve with binding revisions

A read-only adversarial review confirmed the diagnosis and the plugin fix, but corrected the scope.
These points are binding and replace the matching text above.

- **R1. The other eight files never ran on Windows.** `api_ping`, `auto_detect`, `cli`,
  `client_mode`, `live_handoff`, `machine_api`, `machine_setup` and `server_headless` are
  `#![cfg(unix)]` or Linux-only. "They pass today" was wrong: they were never built here. At least
  one, `api_ping` (`:368` / `:395`), should already fail on Linux.
- **R2. The stale paths go wider than the plan listed.** They also appear in `cli/plugins.rs`,
  `cross_area`, `detach_reattach`, `host_shutdown`, `multi_client` and `session_restore`, often as
  path fragments (`"herdr-dev/session.json"`, `"herdr/config.toml"`).
- **R3. Some `herdr` literals must not change:**
  - socket names (`herdr.sock`, `herdr-client.sock`);
  - remote binary names in the ssh fixtures;
  - plugin fixture commands, fixture data, and temp prefixes.
- **R4. Release-folder writes stay release folders.** An unconditional
  `config_home.join("herdr")` becomes `join("keitora-herdr")`, a plain rename, not a debug/release
  switch.
- **R5. An empty `XDG_CONFIG_HOME` makes the fork resolve a folder relative to its cwd.** After the
  run in ren's environment, check `git status --ignored` and clean up. The product bug (an empty
  value should count as unset) is a follow-up.

### Scope as decided

- **Windows-built test binaries only:**
  - `session_delete`: no cfg.
  - `windows_server_security`: `cfg(windows)`.
  - The plugin unit test.

  These are the failures reported from the Windows box, and every edit can be run red then green
  here.
- **Changes in those two integration files:** only the app-folder segment changes, following
  the build profile, as in `config::app_dir_name()`. Socket and file names stay.
- **`windows_server_security` now reads its config for real.** It writes
  `allow_unelevated_clients`, which the server will now actually read, so the run records whether
  the shell was elevated.
- **`session.rs` `unique_test_path` (Unix-only):**
  - It gets the counter.
  - The name stays short: the pid and counter replace the nanos. That keeps macOS socket paths well
    under the limit; `$TMPDIR` is about 49 characters there.
  - It is checked with `cargo check --target x86_64-unknown-linux-gnu --tests` if the fork
    cross-checks. If not, the report says it is unverified.
- **Out of scope, handed back as a follow-up:** the stale app-folder literals in the Unix-only
  integration tests (R1–R4). Editing them correctly needs a Linux run of those binaries (WSL or
  CI), and some may start failing for real once their config is read.
- **Follow-ups also listed:**
  - The empty-`XDG_*` product bug (R5).
  - The `tab_bar_status` 2 s timeout flake.
  - Stale doc comments `src/main.rs:70` and `src/persist.rs:3`.

## Slice 4 (approved during implementing): one environment lock, restored on drop

Validating the full suite, unit plus integration, uncovered a cascade:
`detect::manifest::tests::compiled_rules_are_shared_until_manifest_reload` failed, then about 45
`detect` tests failed on the poisoned lock. It happened on every full run here, including on the
base plugin code.

**Causes:**
- **Four test modules used their own mutexes** to guard the same process-wide `XDG_CONFIG_HOME`,
  `XDG_STATE_HOME` and `APPDATA`: `api/server.rs`, `server/autodetect.rs`, `update.rs` and
  `integration/env.rs`. So they raced every test that holds `config::test_config_env_lock`.
- **Several tests removed instead of restoring.** They ended with
  `remove_var("XDG_CONFIG_HOME")` instead of restoring the old value, so every later test in the
  process resolved app folders under the real profile.
  - Fork test debris is in `%APPDATA%\keitora-herdr-dev`, `%LOCALAPPDATA%\keitora-herdr-dev` and
    `~\.local\state\keitora-herdr-dev`.
  - Those are the fork's dev folders, not keitora's or the live herdr's. The orchestrator deletes
    them after landing.

**Fix:**
- The four modules take `config::test_config_env_lock`.
- A test-only `config::TestEnvVars` guard snapshots the named variables and restores them when it
  drops, panics included. Every test that removed a variable at the end now holds one, made after
  its lock guard so it drops first.
- `IntegrationEnvLock` holds one for `APPDATA`, `LOCALAPPDATA`, `XDG_CONFIG_HOME` and
  `XDG_STATE_HOME`. It used to restore only `APPDATA`.
- Four plugin tests read plugin folders that follow XDG, without the lock. They take it now.

**Leak check:** the in-repo check, a test hook that fails when an app folder resolves under the
real profile, was skipped as invasive. The real profile folders change while tests run, so it
would need a known-folder lookup that is independent of the environment. Instead, validation
snapshots the three real folders before and after the full runs; they are unchanged.

**Unverified on Unix.** The Linux cross-check can't build `ghostty-vt` from Windows, so none of the
`cfg(unix)` edits are compiled or run here:

- the `session.rs` counter;
- the `session.rs` and `update.rs` guards;
- the Unix-only plugin test's lock.

They are mechanical; the fork's own CI or a Linux run (#154) will exercise them.

## As built

**Fork `keitora-153`:**

| Commit | Change |
|---|---|
| `84b55ea` | The Windows-built integration tests use the `keitora-herdr(-dev)` app folder |
| `f1e4121` | The plugin pane fixture runs `.\slot.cmd` (a TOML literal string) |
| `7946e50` | `session.rs` `unique_test_path` uses pid + counter, with no clock, to keep Unix socket paths short |
| `1898de1` | One environment lock, plus `TestEnvVars` restore-on-drop |
| `bc26c98` | Code-review fixes (below) |

There is no AI co-author line and no pin bump; everything is test-only.

**Code review** (read-only, independent):

- No deadlocks; no test takes the lock twice.
- Drop order is right; the variables are restored before the lock is released.
- Fixed in `bc26c98`:
  - **Unused imports.** `OnceLock` was left unused in three Unix-only modules and would have
    failed Unix clippy.
  - **Poison cascade.** One panic would have poisoned the shared lock for about 150 tests, so
    `test_config_env_lock` now clears its poison; `TestEnvVars` has already put the variables
    back.
  - **Stale socket.** A socket left by a crashed run under a reused pid is now removed before the
    `session.rs` test path is handed out.

**Validation**, with every `HERDR_*` stripped:

- **Fork:** `cargo fmt --check` and clippy with `--tests -D warnings` are clean.
- **Full fork suite** (unit plus every integration binary, `--no-fail-fast`): before slice 4,
  every full run failed with the `detect` cascade. At `1898de1`, four rounds (two in ren's
  environment, two clean) all passed: 3,454 passed, 0 failed, 14 ignored. At `bc26c98`, two
  more rounds per environment:

  | Round | ren's environment | Clean |
  |---|---|---|
  | 1 | 3,454 / 0 | 2 timing failures |
  | 2 | 1 timing failure | 3,454 / 0 |

  The ren environment is `NoDefaultCurrentDirectoryInExePath=1` with an empty `XDG_CONFIG_HOME`.
- **Real profile:** the three real `keitora-herdr-dev` folders were snapshotted before and after
  the `bc26c98` rounds, and nothing changed. At `1898de1` one write slipped through; see the
  follow-up on `clear_integration_path_env`.
- **Keitora:** the full set and the every-commit check are green.

**Follow-ups:**

- **#154:** the Unix-only `herdr-dev` literals, already filed.
- **Timing flakes**, wall-clock waits under load:
  - `tab_bar_status::status_command_reports_its_sanitized_last_line`: a 2 s command timeout.
  - `server::headless::tests::notification_show_api_preserves_colon_in_forwarded_title`: a 100 ms
    `recv_timeout`.
  - `terminal_bell_targets_foreground_client_only`.
- **Real-profile leak window.** `integration::tests::clear_integration_path_env` removes
  `APPDATA` and the XDG variables while it holds the lock. During that window, about 30 plugin
  tests that don't take the lock can resolve the real profile through `USERPROFILE`; many are
  async, so locking them is invasive. The window is now closed on drop, panics included.
- **Empty `XDG_*` product bug:** `config_dir()` and `state_dir()` should treat an empty value as
  unset.
- **Stale doc comments:** `src/main.rs:70` and `src/persist.rs:3`.
