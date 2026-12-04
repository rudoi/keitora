# 0138: the fork's plugin test stops copying Windows system binaries

Endpoint protection flagged `tool.exe /d /c slot.cmd` during `cargo test -p herdr`: the upstream
test `windows_plugin_pane_commands_resolve_from_plugin_root_with_cwd_override`
(`src/app/api/plugins/mod.rs` in the keitora-herdr fork, ~1654-1662) copies `%ComSpec%` to
`<plugin root>\tool.exe` and `System32\where.exe` to a path longer than `MAX_PATH`, then runs
them as plugin pane commands. A renamed `cmd.exe` running a batch file is a classic EDR
signature, and the human's machine kills it. Standing rule since: never copy, rename or
hard-link a Windows system binary in a test or script.

## What the test proves (kept)

Plugin pane commands resolve the way the manifest says, each run in the right working folder:

1. `./tool.exe` (explicit relative) from the plugin root, cwd overridden;
2. `tool.exe` (bare) from the plugin root, before `PATH`;
3. `cmd.exe` from `PATH`;
4. an absolute path;
5. a relative executable whose full path is longer than `MAX_PATH`;
6. the default cwd (the plugin root) when none is given.

Each `slot.cmd` run writes `capture-<slot>.txt` holding the slot and its cwd; the long one
prints where `where.exe` found a probe file in its cwd.

## Decisions

- **D1 The fixture is the test binary itself.** `std::env::current_exe()` (the herdr test
  harness: the build's own output, not a system binary) is copied to `tool.exe` and to the long
  path. Run with `--ignored --exact <probe test> -q`, it runs one `#[ignore]`d probe test that
  writes `capture-<slot>.txt` (the slot from `HERDR_TEST_PANE_SLOT`, passed through the pane's
  own `env` in the open request) with its cwd, exactly as `slot.cmd` did; without the variable
  the probe does nothing, so a plain `--ignored` run is unaffected.
- **D2 `cmd.exe` stays only where nothing is copied.** Slots 3 and 6 run the real `cmd.exe`
  from `PATH` (no copy, no rename: what any Windows user runs), which is what they test.
- **D3 The long-path slot asserts the same thing through the probe.** It launched `where.exe`
  from a >`MAX_PATH` relative path and read its output; now the probe at that path writes its
  capture in the cwd, proving the same launch and cwd. The `where.exe` probe file goes.
- **D4 A longer deadline for the copied fixture's first run** if the first runs show antivirus
  scanning the fresh copy past the 5 s capture deadline (measured, not assumed).
- **D5 Fork workflow.** A branch from the fork's `keitora` in a scratch worktree of the fork
  (never the fork's main checkout), one commit, the fork's own conventions (Conventional
  Commits, the "Modified by Keitora" marking its NOTICE asks for). Then this repo's pin
  (`scripts/herdr-fork.json`: commit, build id, version) is bumped, the sidecar rebuilt with
  `scripts/herdr-fork-build.py` into a scratch output, and checked (`--version`); the fork
  test runs only once patched, filtered to this test and its probe.
- **D6 Other fork tests were checked:** the rest run `cmd.exe` in place (`platform/windows.rs`,
  `pane.rs`) or name `whoami.exe` as data; none copies, renames or links a system binary.

## Owed

The orchestrator fast-forwards the fork's `keitora` to the new commit when this lands.

## Binding revisions (refine: adversarial fact-check)

- **V1 Two tests, not one (D6 was wrong).** `src/plugin_command.rs`'s
  `windows_explicit_relative_executable_runs_from_working_directory` copies `where.exe` to
  `tool.exe` and runs `./tool.exe /?`. It gets the same fixture: a copy of the test harness run
  with `--list`, asserting it ran from the working folder. Every other test in `src/`, `tests/`
  and `crates/` runs `cmd.exe`/`whoami.exe` in place or names it as data.
- **V2 The copies live beside the harness, under a neutral name.** An unsigned exe copying
  itself into `%TEMP%` under a new name looks like a dropper; the fixture root goes under
  `current_exe().parent()` (`target/…`, still under `MAX_PATH` as the test asserts) and the
  copy is `herdr-probe.exe` (nothing in resolution depends on the name). Precedent: the
  Linux-only `plugin_launch_survives_executable_replacement` already re-runs a copy of the
  harness with `--exact app::api::plugins::tests::<name>` and a `HERDR_TEST_*` variable.
- **V3 The probe is a plain sync `#[test]`, `#[ignore]`,** reading only `HERDR_TEST_PANE_SLOT`
  (never `test_app()`, a client or the pane's `HERDR_SOCKET_PATH`): it prints the slot,
  writes `capture-<slot>.tmp` and renames it to `.txt` (as `slot.cmd`'s `move /y`), and
  panics if the write fails. Without the variable it does nothing.
- **V4 A 60 s deadline for the copied-fixture slots** (a parameter on
  `read_capture_when_ready`; the `cmd.exe` slots keep 5 s): the deadline only bounds a
  failure, and a fresh copy is scanned by antivirus on first run. A failure in the long slot is
  first checked for the harness loading its C runtime from the long folder.
- **V5 The filtered run has scratch config and state folders** (`XDG_CONFIG_HOME`,
  `XDG_STATE_HOME`): the parent test's plugin link creates plugin dirs under the user's own
  otherwise (pre-existing). Command: `cargo test -p herdr --bin keitora-herdr -- <names>`.
- **V6 License marking.** Both changed files get the fork's first-line notice
  (`// Modified by Keitora (keitora-herdr, a fork of herdr v0.9.5): …`, as
  `src/integration/env.rs` has); `NOTICE` lists no files and needs no edit.
- **V7 The pin bump** is the three fields `commit`, `build_id` (`commit[:12]`) and `version`
  (`0.9.5-keitora.<build_id>`); no Keitora test hard-codes them. The sidecar is rebuilt with
  `--fork` pointing at the fork (its `repo` is still unhosted).
