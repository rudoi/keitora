# 0157: fork tests that can still write into the real profile, and an empty `XDG_*`

Follow-ups from #153. The fork's `keitora` branch is at `bc26c98`.

## Facts

- **`config::config_dir()`** resolves, in order:
  1. `XDG_CONFIG_HOME`;
  2. on Windows, `APPDATA`, then `USERPROFILE\AppData\Roaming`, then `HOME/.config`;
  3. on Unix, `HOME/.config`.
- **`config::state_dir()`** resolves, in order:
  1. `XDG_STATE_HOME`;
  2. on Windows, `LOCALAPPDATA`, then `USERPROFILE\AppData\Local`, then `HOME/.local/state`;
  3. on Unix, `HOME/.local/state`.
- **An empty value counts as set.** `std::env::var` returns `Ok("")`, so `XDG_CONFIG_HOME=""`
  resolves to the relative folder `keitora-herdr-dev` under the process's cwd. The integration
  code (`integration/env.rs`) already treats an empty value as unset; the fork's own config
  code does not.
- **`integration::tests::clear_integration_path_env()`** removes the agent overrides plus
  `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and, on Windows, `APPDATA`. It is called under the
  integration lock: 22 calls, most through `unique_base()`.
  - It removes them on purpose. The integration code resolves several agent folders from them
    when they are set (devin, opencode, hermes) and from the home folder otherwise, and the
    tests check the home-folder paths.
  - While those variables are gone, any test that doesn't take the lock and resolves
    `config_dir()` / `state_dir()` falls through to the real profile. About 30 plugin tests do
    that, many of them async: `USERPROFILE\AppData\Roaming` on Windows, the real `LOCALAPPDATA`
    (never cleared) for state, and `HOME` on Unix. In #153 one such write reached the real
    `%APPDATA%\keitora-herdr-dev\plugins\config`.

## Proposal

1. **Empty means unset.** A small `non_empty_var(name)` in `config/io.rs` is used for every
   variable `config_dir()`, `state_dir()` and their platform fallbacks read: XDG, `APPDATA`,
   `LOCALAPPDATA`, `USERPROFILE` and `HOME`.
   - **Unit tests,** each under the environment lock with `TestEnvVars`, check that with
     `XDG_CONFIG_HOME=""` / `XDG_STATE_HOME=""`:
     - `config_dir()` / `state_dir()` resolve the platform fallback, pointed at a temp folder
       (`APPDATA`, `LOCALAPPDATA` on Windows; `HOME` on Unix);
     - not the relative `keitora-herdr-dev`.
   - Red before the change, on every OS.
2. **Close the window by sandboxing the fallback roots, not the variables the tests check.**
   `clear_integration_path_env()` first points these at folders under one per-process sandbox,
   `temp_dir()/herdr-integration-profile-<pid>`, and only then removes the variables it removes
   today:
   - `HOME` → `<sandbox>/home`;
   - on Windows, `USERPROFILE` → `<sandbox>/profile` and `LOCALAPPDATA` → `<sandbox>/local`.

   `HOME` and `USERPROFILE` stay distinct, because Windows hermes resolution compares them. So
   every unlocked test that resolves the fork's folders during the window lands in the sandbox.
   - Tests that set `HOME`, `USERPROFILE` or `LOCALAPPDATA` themselves still override it.
   - `IntegrationEnvLock` also saves and restores `HOME` and `USERPROFILE`; it already handles
     `LOCALAPPDATA`.
   - **Regression test,** under the integration lock: take the real roots before the call, call
     `clear_integration_path_env()`, then assert that `config::config_dir()` and
     `config::state_dir()` are under the sandbox and not under any real root. Red before the
     change: `config_dir()` resolves `USERPROFILE\AppData\Roaming` on Windows.

## Validation

All runs strip every `HERDR_*`.

- **Full fork suite** (unit plus every integration binary, `--no-fail-fast`), two rounds in each
  environment:
  - ren's: `NoDefaultCurrentDirectoryInExePath=1` and an empty `XDG_CONFIG_HOME`;
  - clean.
- The three real `keitora-herdr-dev` folders are snapshotted before and after; they must not
  change.
- `cargo fmt --check` and clippy with `-D warnings`.
- Unix-only paths are reported as unverified unless a Linux run is possible.

## Commits

Fork branch `keitora-157` from `bc26c98`, with no AI co-author line:

1. `fix(config): treat an empty XDG or app data variable as unset`
2. `test(integration): point the profile roots at a sandbox while the folder variables are cleared`

The keitora side carries the plan docs only. No pin bump: commit 1 is a product change, but a
tiny one; the pin bump is left to the next fork release, or done here if the orchestrator wants
it.

## Refine verdict: revise before building (binding revisions taken)

A read-only adversarial review found the following. They are binding, and the design changes
accordingly.

- **R1. Fixing empty-means-unset on its own makes ren's environment leak more.** With
  `XDG_CONFIG_HOME=""`, unlocked tests write to a relative folder today. Once empty counts as
  unset, they would resolve the real `%APPDATA%` all the time, for example
  `cli_user_dir_creation_seeds_legacy_config_before_printing_config_dir`
  (`cli/plugin.rs:2082`). The same goes for any developer running `cargo test` without a scratch
  XDG.
- **R2. "Not under a real root" can never pass on Windows.** `temp_dir()` sits under both
  `LOCALAPPDATA` and `USERPROFILE`. The test must instead assert "under the sandbox" and "not
  equal to the real `keitora-herdr-dev` paths".
- **R3. One `unique_base()` caller has no lock.**
  `letta_staged_install_can_restore_the_prior_file` (`integration/tests.rs:4240`) calls it
  without the lock, so it permanently removes `APPDATA` and the XDG variables for the rest of
  the process.
- **R4. Other windows stay open whatever `clear_integration_path_env` does:**
  - `opencode_state_dir_defaults_to_local_state` removes `XDG_STATE_HOME`;
  - the end-of-test `remove_var("XDG_CONFIG_HOME")` calls in `session.rs`, `update.rs`,
    `autodetect.rs`, `app/mod.rs` and `api/server.rs` each leave a short window.
- **R5. Correct the facts.** `clear_integration_path_env` has 22 calls, several of them cleanup.
  `unique_base()` has about 130.
- **R6. The sandbox is wiped once per process,** because a pid can repeat.

### Revised design

1. **Empty means unset.** `non_empty_var` in `config/io.rs` for every variable
   `config_dir()`, `state_dir()` and their platform fallbacks read. Unchanged from the first
   draft.
2. **In test builds, the fork's own folders never fall back to the real profile.** This replaces
   the `clear_integration_path_env` change. Under `#[cfg(test)]`, when `XDG_CONFIG_HOME` /
   `XDG_STATE_HOME` is unset or empty, `config_dir()` / `state_dir()` return `config/<app>` /
   `state/<app>` under a per-process test profile, `temp_dir()/herdr-test-profile-<pid>`. It is
   wiped and created once per process, behind a `OnceLock` (R6).
   - Release and normal debug builds are unchanged: they still use the platform fallback.
   - This closes every window at once (R1, R4): `clear_integration_path_env`, the opencode test,
     the end-of-test removals, ren's empty XDG, and any developer's unscratched run.
   - `clear_integration_path_env` itself is unchanged, so the integration agent-folder semantics
     the tests check stay as they are.
   - The integration test binaries (`tests/*.rs`) run the non-test binary with an explicit XDG,
     so they are unaffected.
3. **The platform fallbacks stay directly unit-tested.** Tests call `platform_config_dir()` /
   `platform_state_dir()` with `APPDATA`, `LOCALAPPDATA`, `USERPROFILE` and `HOME` pointed at a
   temp folder or set to empty. That covers empty-means-unset for the platform variables, which
   is red before the change.
4. **Regression tests for the test-build fallback** (R2):
   - With XDG removed, then set to `""`, `config_dir()` / `state_dir()` are under the test
     profile.
   - They are not equal to the real-profile app folders that `platform_config_dir()` /
     `platform_state_dir()` give for the environment captured before the change.
   - Red before: they resolve the platform folder, or the relative one.
5. **The letta test takes the integration lock** (R3).

The commits are unchanged except that commit 2 becomes
`test(config): never resolve the real profile in test builds`, plus the letta lock.

## As built

**Fork `keitora-157`,** rebased onto `keitora` `0542f2f` (after #158 landed), with no AI co-author
line:

1. **`10e1fc7` `fix(config): treat an empty folder variable as unset`**
   - `non_empty_var` covers every variable `config_dir()`, `state_dir()` and the platform
     fallbacks read.
   - Under `#[cfg(test)]`, an unset or empty XDG folder resolves into
     `temp_dir()/herdr-test-profile-<pid>`, which is wiped once per process.
   - The letta test takes the integration lock.
   - The six `config_diagnostic_summary` tests take the environment lock. They read
     `config_path()`, which another test points at its own file through `HERDR_CONFIG_PATH`;
     that is an older race, seen while validating this task.
   - Tests:
     - `platform_dirs_skip_empty_variables`: red before, giving a relative `"keitora-herdr-dev"`;
     - `test_builds_resolve_unset_or_empty_xdg_into_the_test_profile`: red before, resolving
       the real `%APPDATA%\keitora-herdr-dev`; it also asserts the path is absolute.
2. **`0c3a9bf` `test: make the shared environment lock never report poison`**
   - Clearing the poison when the lock was fetched (#153) missed tests that were already
     waiting: in the red run here, the second new test failed with `PoisonError` instead of its
     own assertion.
   - `test_config_env_lock()` now returns a `TestEnvLock` whose `lock()` returns
     `Result<MutexGuard, Infallible>` and recovers a poisoned mutex itself. Every
     `.lock().unwrap()` caller is unchanged.
   - The wrappers in five modules return the new type.
   - From code review: the one Unix-only caller that recovered poison by hand (`update.rs`)
     would not have compiled. Fixed in this commit, so each commit builds.

The `clear_integration_path_env` change from the first draft was dropped in refine; the
test-build fallback closes every window.

**ren's #158 input**, both confirmed:

- `app::api::tests::agent_explain_evaluates_with_server_manifest_cache` had failed 3/3 in a
  plain environment, because it read stale cache data from the real profile. It now passes 3/3
  alone in the plain environment and in every full run.
- Empty XDG no longer writes a `keitora-herdr-dev/` folder into the fork worktree root:
  `git status --ignored` is clean after all the runs.

**Validation,** with every `HERDR_*` stripped:

- `cargo fmt --check` and clippy with `--tests -D warnings` are clean.
- **Full fork suite** (unit plus every integration binary, `--no-fail-fast`): two rounds in each
  of three environments. All six rounds: **3,456 passed, 0 failed, 14 ignored.**
  - ren's: `NoDefaultCurrentDirectoryInExePath=1` and an empty `XDG_CONFIG_HOME`;
  - clean: scratch XDG;
  - plain: XDG unset.
- The three real `keitora-herdr-dev` folders were snapshotted before and after: **unchanged**.
- **Load flakes,** before the #158 timing fixes: earlier rounds of this task, run on the old base
  under heavy machine load (62–72 s unit runs, against 38 s normally), failed
  `app::api::worktrees` tests on a 5 s event wait. Back-to-back full unit runs at the head and at
  the base were clean when the machine was quieter.
  - The worktrees wait is not covered by #158; it is listed as a follow-up.
- **Keitora:** the full set and the every-commit check (see the report).

**Unverified on Unix:** the fork's Linux cross-check can't build `ghostty-vt`. The Unix-only
edits are mechanical:

- the `non_empty_var` Unix fallbacks;
- the `TestEnvLock` callers in `api/server.rs`, `autodetect.rs` and `update.rs`;
- the unused `Mutex` imports removed in those modules.

No pin bump. Commit 1 changes product behaviour only for empty variables.
