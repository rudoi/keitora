# 0162 — Sandboxed panes take the server's env, not the registry

Task #162, in the keitora-herdr fork. It is a safety fix and it blocks #104.
- Fork branch: `keitora-162`, from `0542f2f`. Fork commits carry no co-author line.
- Keitora branch: `llm/andrew/keitora/0162-pane-env-carrier`, for this plan and the pin bump.

## The leak

- **Where it comes from:** on Windows, every pane is built through the vendored
  portable-pty `CommandBuilder::{new, from_argv, new_default_prog}`
  (`vendor/portable-pty/src/cmdbuilder.rs`).
  - Each one starts from `get_base_env()`: the server's process env, overlaid with every
    value under HKLM `System\CurrentControlSet\Control\Session Manager\Environment` and
    HKCU `Environment`.
  - The HKCU `PATH` is appended to the machine `PATH`.
- **Why it matters:** Keitora's sandbox launches a server with a cleared env and an
  allowlist (#104), yet that server's panes still get the user's machine and user
  registry env. `workspace create --env` can only add variables, so Keitora can't undo it
  from outside.
- **The pane spawn paths, all in `src/pane.rs`:** each builds a `CommandBuilder`, then calls
  `apply_pane_terminal_env` then `apply_pane_launch_env`.
  - Shell panes (`pane_shell_command_builder`).
  - Custom-command panes (`spawn_shell_command` via
    `platform::pane_custom_command_pty_builder`). This covers `pane run` and agent resume
    launches.
  - Argv panes (`spawn_argv`).
  - The other `CommandBuilder` constructions in `src` are test-only. Process info builds no
    env. Other subprocesses use `std::process::Command`, which inherits the process env
    with no registry overlay.

## Design

- **Carrier:** `KEITORA_PANE_ENV=process`, agreed with #104's lane.
  - Only Keitora's sandbox server launch sets it; the real managed server never does, so
    real users keep picking up registry `PATH` edits.
  - Any other value, or unset, keeps stock behaviour byte for byte.
- **`apply_pane_env_source(cmd)`** runs first in `apply_pane_terminal_env`, so it reaches
  every spawn path. In process mode it:
  1. keeps the vars the builder already set explicitly
     (`CommandBuilder::iter_extra_env_as_str`, which reads only the non-base entries, for
     example `SHELL` on the Unix login path);
  2. clears the env (`env_clear`);
  3. re-adds the server's process env (`std::env::vars_os`), minus the carrier itself;
  4. puts the explicit vars back.
- **herdr's own pane vars are layered on after it,** as today: `TERM`, `COLORTERM`,
  `TERM_PROGRAM`, the `HERDR_*` vars, the `PATH` prepend, `KEITORA_PANE_XDG_*` and the
  launch env.
- **Testing seam:** `apply_pane_env_source_with(cmd, carrier, process_env)` takes the
  carrier value and the process env as arguments, so tests never change the process
  environment. The registry is only ever read, through the real `CommandBuilder::new`; it
  is never written.
- **No change to the vendored crate:** no new patch to keep in its patch index, and the
  stock path keeps calling the upstream code unchanged.

Not chosen:
- **Patching `get_base_env` in the vendored crate:** a fifth local patch, and it would put
  a Keitora variable into the vendored crate itself.
- **Clearing the env after `apply_pane_launch_env`:** it would drop herdr's own vars.

## Tests (fork)

- **The env source, in both modes** (pure, every platform):
  - A builder whose base holds a "registry-only" var that the given process env lacks.
  - Process mode drops that var, keeps the process vars and explicit vars, and strips the
    carrier.
  - Stock mode (unset, or another value) leaves the builder untouched.
- **A pane command under the carrier has no registry-only var** (Windows only):
  - It builds a real shell pane command, the same chain the spawn uses, from the real
    registry (read only).
  - It passes a process env that lacks a var the registry defines (`OS`).
  - The result has none of the registry's own values, while herdr's pane vars are still
    there.

## Pin bump (Keitora)

`scripts/herdr-fork.json`:
- `commit` and `build_id` become the new fork head, and `version` changes to match.
- Then the sidecar is rebuilt with `scripts/herdr-fork-build.py`, which must report the new
  hash.
- Then the gpui-poc validation runs.

## Revisions after refine (binding)

A fact-check (sonnet) and an adversarial review (opus) ran against this plan and the code.
Both confirmed that no non-test pane spawn path skips the env setup, and that nothing
outside the vendored builder reads registry env. `std::process::Command` children inherit
the process env, and the other registry read, `notifications.rs`, reads values, not env.

- **R1. The carrier value is matched exactly.**
  - `process`, lower-case, selects process mode. Any other non-empty value logs one warning
    and keeps stock behaviour, so a typo is visible, not silent.
  - #104's required allowlist-subset test is the check, sandbox side, that the mode took
    effect: registry-only names such as `OS` would show up there.
- **R2. The carrier is stripped with `env_remove`,** which looks keys up without case
  through `EnvEntry::map_key`. A mixed-case carrier never reaches the pane.
- **R3. One `prepare_pane_command(cmd, launch_env)`** runs the env source, then the
  terminal env, then the launch env. All three spawn paths call it, so a future spawn path
  can't take the terminal env without the source reset.
  - The env source sits outside `apply_pane_terminal_env`, so tests can call each step
    alone.
  - A source-scan guard was considered and skipped: every other `CommandBuilder`
    construction in `src` today is test-only, and the single entry point is the guard.
- **R4. Explicit vars kept across the reset** are read with `iter_extra_env_as_str`, which
  skips non-UTF-8 keys and values.
  - The only one today is `SHELL` on the Unix login path, and on Unix there is no registry
    overlay at all.
  - The reset must run before every removal, and `prepare_pane_command` guarantees it.
- **R5. The Windows test injects the process env through the seam,** then runs the terminal
  env.
  - It first asserts the base builder really has `OS` from the registry, so it can't pass
    vacuously.
  - It then asserts the exact key set: the injected keys plus the terminal env's keys.
- **R6. Noted, not changed:**
  - The comment at `integration/env.rs:47` ("Windows rebuilds a pane's PATH from the
    registry") is now true only in stock mode. That file belongs to the other lane's
    active task, so the rewording is left to that task.
  - `open_url` (ShellExecuteW) may reach an already-running browser, which keeps its own
    env.
- **R7. Passed to #104's lane:** with the carrier set, Windows adds no system vars at
  spawn, so the sandbox allowlist must carry `SystemRoot`, `windir`, `ComSpec`, `PATHEXT`
  and `PATH`.

## Built

- **Fork commits on `keitora-162`,** from `keitora` at `0c3a9bf`. They carry no co-author
  line.
  - `9285594`: the carrier, `prepare_pane_command`, and the env source with its tests.
  - `ee2b160`: the review fixes, which add:
    - a test of the whole env chain under the carrier;
    - a one-time warning when a process-mode env lacks `SystemRoot` or `ComSpec`;
    - the stock-mode wording of the `PATH` comment.
  - `c8f8f06`: `/simplify`, which collapsed the carrier match.
- **The pin now points at `c8f8f0648667f2e8f7152e1ab323c227f984ab48`.** The sidecar was
  rebuilt with `herdr-fork-build.py` and reports `0.9.5-keitora.c8f8f0648667`; the protocol
  is unchanged at 22.
- **Red, by mutation:** with the process arm turned into an early return, both
  process-mode tests fail.

## Quality pass

- **`/code-review high`:** six nits, no defect.
  - **Taken:**
    - A test of `prepare_pane_command_with` proving the reset runs before the launch env's
      removals.
    - The bare-env warning.
    - An honest guard message on the registry test.
    - The `integration/env.rs` comment, now free after the other lane's task landed.
  - **Skipped:**
    - Stripping the carrier from the server's own env at startup. A live handoff to a new
      server must keep process mode.
    - Non-UTF-8 explicit vars. They only reach Unix, where there is no registry overlay.
- **`/simplify`:**
  - **Taken:** the three-arm carrier match.
  - **Skipped:**
    - Dropping the test seams.
    - Removing the key-set equality test: it is the check that nothing of the base env
      survives.
    - Per-spawn allocation tweaks: cold next to process creation.
