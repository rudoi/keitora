# Phase A: a safe base for the Mac work

This file stands alone. Read `AGENTS.md` first (placeholder names only; no task or plan ids in
code or commit messages). `proposal.md` in this folder has the wider plan; you do not need it to
build this phase.

## Goal

Before any Mac terminal code lands, make the Mac build safe and honest:

1. Tests on a Mac can never touch the person's real Keitora data folder.
2. The one failing Mac test passes, and the reason (the test read the real machine) is fixed.
3. The Test home tool works on a Mac (no `.exe` names) and has a launch script that needs no
   PowerShell.
4. The Mac DMG is made by our own `hdiutil` step. `create-dmg` is gone (it ejected an unrelated
   disk image in a test).
5. A Mac release cannot be bundled without the terminal helper (`keitora-herdr`), and the
   bundler and the updater both check that the files can be run.
6. The app targets macOS 12.0, in the binary and in `Info.plist`.
7. A Mac build with an unsigned bundle runs in the `release-check` CI workflow.

**Windows behavior must not change.** Every new code path is behind `cfg(unix)`,
`cfg(target_os = "macos")` or `Host::MacOs`, or it is a pure change that Windows already
satisfies. Windows tests that exist today must keep passing unchanged.

## Out of scope

Terminal server, sockets, agents, signing, notarization changes, release workflow, docs about
"releases are paused". Those are later phases. Do not touch `release.yml`.

## Rules for every step

- One step = one commit. Each step must compile and pass its own checks before the next starts.
- Commit message: `type(scope): description`, no ids, then the `Co-Authored-By:` trailer that
  is configured for the session.
- Test names say what is proved, in plain words (`a_data_folder_under_local_state_is_a_real_home`).
- Placeholder names in tests: `/Users/x`, `proj`, `my-game`, `example.com`. Never real names.
- Per-step checks use only the crates the step touched:
  `cargo test -p <crate>` and `cargo clippy -p <crate> --all-targets -- -D warnings`.
  Also `cargo fmt -p <crate> --check` (run `cargo fmt -p <crate>` to fix).
- The workspace-wide run happens once, at the end (see "Phase-end run").
- Before each commit: `git grep -nE '#[0-9]{3,4}' -- <changed files>` must print nothing.

## Decisions made

| Question | Decision | Why |
|---|---|---|
| Which Mac folders does the guard protect? | The state base `~/.local/state` (the real default data folder on Mac), `$XDG_STATE_HOME`, and the old Tauri app's Mac folders under `~/Library` | `resolve.rs` picks `$HOME/.local/state/<app id>` as the data folder on Mac; `dirs::state_dir()` is `None` on Mac, so today nothing protects it |
| How is the failing test fixed? | `keitora_on_path` reads the login shell only when the run uses the machine's own discovery (`AgentDiscovery::Machine`). Any other run (a Test home, a `--home` run) searches only the `PATH` it hands to children. | A Test home must never read the real machine. Windows already works this way |
| `.exe` names in the Test home | One helper returns the name with `.exe` on Windows and without it elsewhere | Same files, right name per OS |
| Mac launch script | `scripts/test-home.sh`, bash, only calls the `keitora-test-home` binary and `env -i` | Mirrors `test-home.ps1`; the binary stays the one authority that refuses real homes |
| DMG | Our own `hdiutil` code in `tools/keitora-bundle`; the packager makes the `.app` only | `create-dmg` is the bug. We attach only at a private mount point and detach only that mount point, so no other disk can be touched |
| Window layout of the DMG (icon positions, background) | Not reproduced | Needs Finder scripting. Volume name, Applications link, volume icon, signature and file name are kept |
| Helper required | On macOS the bundle refuses to run without a checked helper folder. No escape flag. Windows stays optional. | A release without the helper cannot start terminals. Local Mac bundles build the helper once with `python3 scripts/herdr-fork-build.py` |
| Executable checks | Bundler: checks the packaged app, the DMG copy and the update archive copy. Updater: checks the staged bundle before the swap | The updater only checked that files exist |
| macOS 12.0 | The bundle sets `MACOSX_DEPLOYMENT_TARGET=12.0` for its release build and then reads the Mach-O `minos` and `Info.plist` back | The binary says `minos 11.0` today (checked with `otool -l target/release/keitora-app`). Not set in `.cargo/config.toml`, so Windows and everyday builds are untouched |
| CI | New `mac-bundle` job in `release-check.yml` (push to main and manual only, as that file already says). It builds the helper, bundles unsigned with a throwaway updater key, checks the layout | Matches the file's rule "never on PRs, never gating" |

## Order of steps

1. Test guard (`keitora-core`)
2. Failing test and `keitora_on_path` (`keitora-live`)
3. Test home `.exe` names (`keitora-test-home`)
4. Mac launch script (`scripts/test-home.sh`)
5. Updater: helper required, executable check (`keitora-updater`)
6. Bundler: macOS 12.0, layout and executable checks, helper required (`keitora-bundle`)
7. Bundler: our own DMG step (`keitora-bundle`)
8. CI Mac build and docs

---

## Step 1: test guard covers the Mac data folder

**File:** `crates/keitora-core/src/run/guard.rs`. Tests in `crates/keitora-core/src/run/tests.rs`.

**What exists (verified):**
`real_homes(os: &OsDirs, env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf>` lists the
real homes. For the app-id folders (`com.keitora.dispatch`, `com.keitora.gpui-preview`,
`keitora-gpui-poc`) it joins them to `os.data_local` and `os.state` only. `OsDirs` has
`home`, `config`, `data_local`, `state`. In `resolve.rs` the default data folder on Mac is
`$HOME/.local/state/<data_dir_name>` (the `state_base` chain: `LOCALAPPDATA`, then
`XDG_STATE_HOME`, then `$HOME/.local/state`). On Mac `os.state` is `None`, and `data_local` is
`~/Library/Application Support`. So `~/.local/state/com.keitora.dispatch` is unprotected.
`env_names::XDG_STATE_HOME` and `env_names::HOME` exist. `keitora_tasks::usable_override`
turns an empty or blank value into `None` (already used in this file).

**Change:**
- Build the list of "state bases" as: `os.data_local`, `os.state`, `<profile>/.local/state` for
  every profile folder already collected in this function (`os.home` and the `HOME` or
  `USERPROFILE` override), and the usable `XDG_STATE_HOME` value. Use that list in the existing
  loop that joins the three app-id names. Dedup as the function does today.
- Add a small pure function `mac_app_folders(home: &Path) -> Vec<PathBuf>`. For each of the
  three app-id names it returns `Library/Logs/<name>`, `Library/Caches/<name>`,
  `Library/WebKit/<name>`, `Library/Saved Application State/<name>.savedState` under `home`.
  (`Library/Application Support/<name>` is already covered by `data_local`.)
  Include these in `real_homes` only when `cfg!(target_os = "macos")`. The function itself is
  not gated, so its test runs everywhere.
- Update the doc comment of `real_homes` to list the new folders.

**Windows:** the extra `~/.local/state/...` entries are harmless paths on Windows and the
existing assertions only check `contains`. Do not remove anything.

**Tests (add to `run/tests.rs`, using the file's `abs`, `os`, `profile_env`, `env_of` helpers):**
- `a_data_folder_under_the_home_state_dir_is_a_real_home`: `real_homes` contains
  `abs("Users/x/.local/state/com.keitora.dispatch")` for the three names.
- `an_xdg_state_home_names_real_homes`: with `XDG_STATE_HOME=abs("s/state")` the list contains
  `abs("s/state/com.keitora.dispatch")`; with it empty or blank the list does not.
- `an_armed_guard_refuses_the_default_mac_data_folder`: `resolve_with` with `Guard::Armed`,
  `real()` and `RunArgs { data_dir: Some(abs("Users/x/.local/state/com.keitora.dispatch")), ..}`
  (copy the shape of `an_armed_guard_refuses_a_data_dir_inside_a_real_home`) returns
  `RunError::RealHome`.
- `the_old_app_s_mac_folders_are_listed`: `mac_app_folders(abs("Users/x"))` holds the four
  folders for `com.keitora.dispatch`, with the exact `Saved Application State` spelling.
- `an_override_variable_still_names_no_real_home`: keep the existing override test passing.

**Check:**
`cargo test -p keitora-core` then `cargo clippy -p keitora-core --all-targets -- -D warnings`.

Also run `cargo test -p keitora-test-home` (it calls `real_homes` through `LiveHomes::from_env`).

**Commit:** `fix(core): keep tests clear of the Mac state folder and the old app's folders`

---

## Step 2: the failing sessions test, `keitora_on_path`, `real_pane_vars`, `SpawnEnv::path`

**Files:** `crates/keitora-live/src/real/mod.rs`, `crates/keitora-live/src/hooks.rs`,
`crates/keitora-live/src/managed_cli.rs`. Tests in `real/tests.rs` and the test that fails,
`real_projects_open_a_shell_in_any_worktree_and_run_nothing_else` in
`crates/keitora-live/src/sessions/tests.rs` (around line 1736; do not edit it).

**What exists (verified):**
- `keitora_on_path(spawn: &SpawnEnv) -> Option<PathBuf>` in `real/mod.rs` has two versions.
  Windows: `keitora_tasks::keitora_in_path(&spawn.path()?...)`. Not Windows: ignores `spawn`
  and calls `keitora_tasks::keitora_on_path()`, which runs the person's login shell (cached).
  That is how the test saw the `keitora` installed on the machine and an extra `KEITORA_BIN`.
- Callers: `LiveDirs::from_settings(homes, spawn)` (`keitora_on_path: keitora_on_path(spawn)`),
  `LivePaths::binaries(spawn)` in `hooks.rs` (called from `LivePaths::from_host`), and
  `CliParts::production(host)` in `managed_cli.rs` (`crate::real::keitora_on_path(&on_path_env)`).
- `real_pane_vars(user, dirs)` (`real/mod.rs`) reads only `dirs.keitora_on_path` and the
  registry's `[cli].path`. It has no OS-specific code. The Mac difference is in how `dirs` is
  filled (above). `SpawnEnv::path()` (`keitora-core/src/run/env.rs`) is `get("PATH")`, a plain
  case-sensitive lookup on Mac; no change needed. A Test home's `PATH` on Mac is
  `<bin>:/usr/bin:/bin` (`launch.rs`, `env_pairs`).
- `HostEnv` (`real/mod.rs`) has a `from_settings` and a `for_tests` constructor, and struct
  literals in `hooks.rs` (around line 653) and `tasks_tests.rs` (around line 1056).
  `AgentDiscovery::{Machine, Only(PathBuf)}` derives `PartialEq`; a Test home and any `--home`
  run get `Only`, an installed run gets `Machine` (`resolve.rs`).

**Change:**
1. Add `pub login_shell_path: bool` to `HostEnv`. Doc: "Search the login shell's `PATH` for the
   `keitora` command (macOS and Linux, the machine's own discovery only)."
   `from_settings`: `settings.homes.as_ref().is_some_and(|h| h.agents == AgentDiscovery::Machine)`.
   `for_tests`: `false`. Fix the struct literals (use `..HostEnv::for_tests()`).
2. Change `keitora_on_path` to `keitora_on_path(spawn, login_shell: bool)`. Keep the two
   `cfg` versions' meaning: Windows ignores the flag. Not Windows: if `login_shell`, the login
   shell lookup as today; else search `spawn.path()` with `keitora_tasks::keitora_in_path`.
   To make it testable, put the choice in one small pure function
   `keitora_on_path_with(spawn, login_shell, login_lookup: impl FnOnce() -> Option<PathBuf>)`
   and have `keitora_on_path` pass the real lookup.
3. `LiveDirs::from_settings`: pass `homes.agents == AgentDiscovery::Machine`.
4. `LivePaths::binaries` takes `&HostEnv` instead of `&SpawnEnv` (its only caller is
   `from_host`); pass `host.login_shell_path`. In `CliParts::production`, copy
   `host.login_shell_path` into the closure.

**Tests (in `real/tests.rs`; the temp dir helper is `tempfile`, already used there):**
- `the_login_shell_is_read_only_when_asked`: call `keitora_on_path_with` with a lookup that
  sets a flag. With `login_shell = false` the flag stays unset; with `true` it is set and its
  value is returned. (Gate with `#[cfg(not(windows))]`.)
- `without_the_login_shell_only_the_given_path_is_searched`: a temp dir holds an executable
  `keitora` (mode 0o755) and another dir a `keitora` without the execute bit. A `SpawnEnv::new`
  with `PATH = <nonexec dir>:<exec dir>` returns the executable one; with only the non-exec
  dir it returns `None`. (`#[cfg(unix)]`.)
- `a_pane_carries_the_cli_it_resolved`: `real_pane_vars` with `user.cli.path = Some(..)` and a
  `dirs.keitora_on_path` returns `KEITORA_BIN` equal to the registry value; with only `dirs`
  it returns the `dirs` one; with neither there is no `KEITORA_BIN`. (Runs on every OS.)
- `a_test_home_run_never_reads_the_login_shell`: from `TestHome::temp(&World::standard())`
  take `run_settings()`; assert `HostEnv::from_settings(&settings).login_shell_path` is
  `false`. Resolve a settings value with no `--home` through `resolve_with(.., Guard::Off)` and
  assert it is `true` (copy the setup used in `the_live_dirs_come_from_the_settings_not_the_machine`).
- The existing failing test must now pass. Add nothing to it.

**Check:**
`cargo test -p keitora-live` then `cargo clippy -p keitora-live --all-targets -- -D warnings`.
Also run `cargo test -p keitora-live real_projects_open_a_shell_in_any_worktree` first, to
see the one failure go away.

**Commit:** `fix(live): read the login shell's PATH only on the machine's own discovery`

---

## Step 3: `.exe` names in `tools/keitora-test-home`

**Files:** `tools/keitora-test-home/src/layout.rs`, `agents.rs`, `main.rs`, and the tests in
`agents.rs`, `launch.rs`, `rails.rs`. Also one string in
`tools/keitora-fake-agents/src/main.rs`.

**What exists (verified):**
- `layout.rs`: `FAKE_AGENTS_EXE = "keitora-fake-agents.exe"`; `FAKE_NAMES` is
  `["codex.exe","claude.exe","agy.exe","npm/codex.exe","npm/npm.exe"]`. `KEITORA_CLI_EXE`
  is already per OS.
- `agents.rs`: `install_fake_agents` copies the fake under each `FAKE_NAMES` entry and sets
  the registry paths from `bin().join("claude.exe")`, `bin().join("npm").join("codex.exe")` and
  `bin().join("agy.exe")` (the registry assignments are in the body; also tests, around lines
  178-256).
- `keitora-live/src/home_dispatch_gated.rs` uses `FAKE_AGENTS_EXE` (a `&str`); keep it a `&str`.
- `keitora-fake-agents/src/main.rs` finds its role from `file_stem()`, so it already works
  without `.exe`. Only its refusal text says "copy it in as codex.exe, claude.exe ...".

**Change:**
- In `layout.rs` add `pub const EXE_SUFFIX: &str = if cfg!(windows) { ".exe" } else { "" };`
  and `pub fn exe_name(base: &str) -> String`. Make `FAKE_AGENTS_EXE` and `FAKE_NAMES` the
  same `const`-`if` shape `KEITORA_CLI_EXE` uses (two literal sets). Windows values are
  byte-for-byte the same as today.
- Export `exe_name` from `lib.rs` next to the other layout items.
- In `agents.rs` replace each literal `"claude.exe"`, `"codex.exe"`, `"agy.exe"` with
  `exe_name("claude")` and so on, in code and in the tests. Same in `launch.rs` (line ~376) and
  `rails.rs` (lines ~376-379).
- Reword the comments in `main.rs` and the fake's refusal text to say "named codex, claude, agy
  or npm (with `.exe` on Windows)".
- The `create` summary line in `main.rs` that says `pwsh scripts/test-home.ps1 ...`: print
  `scripts/test-home.sh` instead when `!cfg!(windows)`. Keep Windows text identical.

**Placeholder files:** `install_fake_agents(FakeSource::Placeholder)` writes inert files with
no execute bit. That is intended (they are never run); do not change it. Copies of the built
fake keep the source's mode (`std::fs::copy`).

**Tests:**
- `exe_names_carry_the_suffix_only_on_windows` (in `layout.rs` tests): `exe_name("claude")`
  equals `"claude.exe"` under `cfg(windows)` and `"claude"` otherwise;
  `FAKE_NAMES` has five entries, every one starts with `codex`, `claude`, `agy` or `npm`, and
  every one ends with the suffix.
- The existing `agents.rs` tests (registry paths point under `bin`, refusals for paths outside)
  must pass on Mac with `exe_name`.
- `a_built_fake_copy_keeps_its_execute_bit` (`#[cfg(unix)]`, `agents.rs`): copy a temp file with
  mode 0o755 in as the fake and check the installed `bin/claude` has an execute bit.

**Check:**
`cargo test -p keitora-test-home`, `cargo test -p keitora-fake-agents`,
`cargo clippy -p keitora-test-home --all-targets -- -D warnings`,
`cargo clippy -p keitora-fake-agents --all-targets -- -D warnings`.
If `keitora-fake-agents` has tests that still name `.exe` files and fail on Mac, change them to
use `exe_name`; if a test needs a real Windows feature, gate it with `#[cfg(windows)]` and add a
one-line comment saying why. Also `cargo check -p keitora-live --tests` (it uses the constant).

**Commit:** `fix(test-home): name the fake agents without .exe off Windows`

---

## Step 4: a Mac launch script

**File to add:** `scripts/test-home.sh` (mode 0755). It mirrors `scripts/test-home.ps1` and
does only what that script does on a Mac.

**What exists (verified):** `keitora-test-home env --lines [DIR]` prints `NAME=value` lines;
`env --json` prints `{"root","args","env"}`. Its args are `--home <root>`. The binary
refuses any folder that overlaps a real home before it prints or writes anything, and
`reset` deletes only a folder with the Test home marker. The ps1 script never deletes anything
itself. Harness/app are launched with an environment built only from `env`, and a harness
launch also sets `KEITORA_SERVER_LIFE=kill-on-close`.

**Behavior:**
- `#!/usr/bin/env bash`, `set -euo pipefail`. Refuse to run on a non-Mac with a clear message.
- Usage matches the ps1: no args builds or refreshes the Test home; `--reset`;
  `--dir <path>`; `--launch app|harness` then everything after is passed on to the exe.
- Build: `cargo build -q -j 4 -p keitora-fake-agents -p keitora-cli -p keitora-test-home`, then
  `cargo run -q -j 4 -p keitora-test-home -- create [--reset] [DIR]`.
- Launch: `cargo run -q -j 4 -p keitora-test-home -- env --lines [DIR]` into an array (read with
  `while IFS= read -r line`), build the app (`keitora-app`) or harness
  (`keitora-harness --features perf,screenshot`; see the ps1 for why), then
  `env -i "${pairs[@]}" [KEITORA_SERVER_LIFE=kill-on-close for harness] exe args &` from the
  Test home root, `disown`, print the PID. Harness: its own command first, then `--home <root>`;
  app: `--home <root>` first, then the rest. Quote every expansion.
- The app needs a terminal helper: refuse `--launch app` unless `--herdr-bin` is among the
  rest arguments or `target/debug/herdr/keitora-herdr` exists (same message as the ps1).
- Early echo of the rails: refuse a `--dir` that is, or lies under, `~/.keitora`, `~/.herdr`,
  `~/.claude`, `~/.codex`, `~/Library/Application Support`, `~/.local/state`. The binary is
  still the authority.
- The script must contain no `rm`, `kill`, `pkill`, `hdiutil` or `sudo`.

**Tests:**
- A test in `tools/keitora-test-home/tests/script.rs` (`#[cfg(unix)]`): reads
  `scripts/test-home.sh` (path from `CARGO_MANIFEST_DIR/../../scripts`) and asserts (a) it
  starts with the bash shebang, (b) it contains none of the forbidden words above as
  whole words, (c) it mentions `env --lines`, (d) the file mode has an execute bit.
- By hand, once: `bash -n scripts/test-home.sh`; `shellcheck scripts/test-home.sh` if it is
  installed; `scripts/test-home.sh --dir /tmp/th-check` builds a Test home and prints it;
  `scripts/test-home.sh --dir ~/.keitora/x` is refused with exit 1 before anything is built.
  Do not use `--launch` in this phase.

**Check:** `cargo test -p keitora-test-home`, `cargo clippy -p keitora-test-home --all-targets -- -D warnings`.

**Commit:** `feat(scripts): add a Mac launcher for the Test home`

---

## Step 5: the updater requires the helper and checks execute bits

**File:** `crates/keitora-updater/src/bundle.rs` (tests in the same file).

**What exists (verified):**
- `pub const REQUIRED: &[&str] = &["Contents/Info.plist", "Contents/MacOS/keitora-app"];`
- `KEPT_DIRS = ["Contents/MacOS", "Contents/Resources/herdr"]`.
- `check_whole(staged, installed)` builds a `need` list from `REQUIRED` plus every file the
  installed bundle holds in `KEPT_DIRS`, and checks `staged.join(p).exists()` only.
- `stage` runs `extract` then `check_whole`, and removes the staged folder on any error.
  `extract` uses `entry.set_preserve_permissions(true)`, so modes come from the archive.
- Test helpers: `archive(dir, entries)` (all files mode 0o755), `symlink_archive`, `GOOD`,
  `installed(dir, with_server)`.

**Change:**
- Add `"Contents/Resources/herdr/keitora-herdr"` to `REQUIRED`.
- Add `const EXECUTABLE: &[&str] = &["Contents/MacOS/keitora-app", "Contents/Resources/herdr/keitora-herdr"];`
- In `check_whole`, after the exists check, call a new `check_executable(staged, installed)`.
  It requires an execute bit (`mode & 0o111 != 0`, via `std::os::unix::fs::PermissionsExt`) on:
  every `EXECUTABLE` path, and every regular file the installed bundle holds directly in
  `Contents/MacOS`. A missing file is already reported by the exists check; a file without the
  bit gives `unreadable("the update has a non-runnable <path>")`. The function body is
  `#[cfg(unix)]`; a non-unix twin returns `Ok(())` (tests run on every OS).
- Update the module doc comment ("the files in `REQUIRED`...") to say the helper is required
  and execute bits are checked.

**Tests (add):**
- `an_update_without_the_helper_is_refused_even_when_none_is_installed`: an installed bundle
  with no server, an archive of `[GOOD[0], GOOD[1], GOOD[2]]`; the error names `keitora-herdr`.
- `an_update_whose_app_cannot_run_is_refused` (`#[cfg(unix)]`): build an archive with a
  `keitora-app` entry at mode 0o644 (add `archive_with_modes(dir, entries_with_mode)` next to
  `archive`); expect `UpdateError::Unreadable` naming the path, and no staged folder left.
- `an_update_whose_helper_cannot_run_is_refused` (`#[cfg(unix)]`): same for the helper at 0o644.
- `a_non_runnable_extra_file_in_macos_is_refused` (`#[cfg(unix)]`): the installed bundle has
  `Contents/MacOS/keitora` (the CLI); the archive carries it at 0o644; refused.
- Existing tests that build archives or bundles without the helper must now include it. Fix
  them; do not weaken `REQUIRED`. Check `release.rs` tests too (they stage archives).

**Check:** `cargo test -p keitora-updater`, `cargo clippy -p keitora-updater --all-targets -- -D warnings`.
Also `cargo test -p keitora-bundle --test tauri_updater` (it uses fake update files; if it
builds a macOS archive without the helper, add the helper to its fixture).

**Windows:** this module is "platform-neutral and tested on every OS", so the changed
tests run on Windows too. Keep the unix-only ones gated.

**Commit:** `fix(updater): require the helper and refuse files that cannot run`

---

## Step 6: bundler checks and the macOS 12.0 target

**Files:** `tools/keitora-bundle/src/plan.rs`, `mac.rs`, `run.rs`, `main.rs`;
tests in `src/plan/tests.rs`, `src/mac.rs`.

**What exists (verified):**
- `plan::config` already sets `macos.minimum_system_version = Some("12.0")` (Info.plist side).
  `target/release/keitora-app` says `minos 11.0` (`otool -l`), because the release build runs
  without `MACOSX_DEPLOYMENT_TARGET`.
- `run::run` builds with `cargo build --release --locked -p keitora-app -p keitora-cli -j N`;
  `--sidecar-dir` / env `KEITORA_SIDECAR_DIR` (`plan::env::SIDECAR_DIR`) is optional; the
  sidecar is `None` when neither is given. `plan::sidecar(dir, host, want)` checks the folder
  (`host.sidecar_exe()`, licenses, `build-info.json`, no ConPTY on Mac).
- `mac.rs` has `verify_app`, `verify_dmg_app` (mounts at a private path, detaches that path),
  `verify_tarball_app`, `stable_requirement`, `notary_result`. They run only when the app is
  signed (`mac_checks` in `run.rs`).
- Test helper `mac_sidecar_dir` in `plan/tests.rs` builds a Mac sidecar folder.

**Change:**
1. `plan.rs`: add `pub const MACOS_MINIMUM: &str = "12.0";` and use it in `config`
   (replace the literal). Add `pub fn build_env(host: Host) -> Vec<(&'static str, &'static str)>`
   returning `[("MACOSX_DEPLOYMENT_TARGET", MACOS_MINIMUM)]` for `Host::MacOs` and empty for
   Windows. In `run.rs`, the release `cargo build` command gets `.envs(build_env(host))`.
2. `plan.rs`: add `pub fn require_sidecar(host: Host, given: Option<Sidecar>) -> Result<Option<Sidecar>, String>`.
   macOS with `None` is an error: "a macOS bundle must ship the helper: build it with
   `python3 scripts/herdr-fork-build.py` and pass `--sidecar-dir` (or set `KEITORA_SIDECAR_DIR`)".
   Windows passes `None` through. Call it in `run.rs` right after the sidecar is read, before
   anything is built (move the sidecar read above the build step so a missing helper fails
   fast). In `plan::sidecar`, on `Host::MacOs` also require the helper exe has an execute bit
   (`#[cfg(unix)]`).
3. `mac.rs`: add the pure `minos_of(otool_output: &str) -> Option<String>` (the value after
   `minos` in the `LC_BUILD_VERSION` block) and
   `pub fn check_layout(app: &Path) -> Result<(), String>` that checks, for an `.app`:
   - `Contents/Info.plist`, `Contents/MacOS/keitora-app` and
     `Contents/Resources/herdr/keitora-herdr` exist;
   - every regular file directly in `Contents/MacOS` and the helper has an execute bit;
   - `plutil -extract LSMinimumSystemVersion raw -o - Contents/Info.plist` prints
     `MACOS_MINIMUM`;
   - `otool -l Contents/MacOS/keitora-app` gives `minos` equal to `MACOS_MINIMUM`
     (also check `keitora-cli`).
   Split the pure part (`missing_or_unrunnable(root) -> Vec<String>`, takes a folder, no
   commands) from the part that runs `plutil` and `otool`, so the first is unit tested.
4. `run.rs`: on `Host::MacOs`, always (signed or not) call `check_layout` on the packaged app
   right after packaging. In `mac::verify_app` (all three copies when signed) also call
   `missing_or_unrunnable`, so the app in the DMG and the one in the update archive are
   checked too. Also in `check_layout` or `run.rs`: when an update archive was made, extract it
   with the same `tar -xzf` the existing `verify_tarball_app` uses and run
   `missing_or_unrunnable` even when the app is unsigned (move the tar step out of the
   signed-only path into a small function the signed path also calls).
5. `summary.rs` needs no change.

**Tests:**
- `plan/tests.rs`: `the_macos_build_targets_macos_12`: `build_env(Host::MacOs)` is
  `[("MACOSX_DEPLOYMENT_TARGET","12.0")]`, Windows is empty; `config(...).macos.minimum_system_version`
  equals `MACOS_MINIMUM` (extend the existing assertion at around line 242).
- `a_macos_bundle_needs_the_helper`: `require_sidecar(Host::MacOs, None)` is an error naming
  `--sidecar-dir`; `Some(..)` passes; `require_sidecar(Host::Windows, None)` is `Ok(None)`.
- `a_macos_helper_must_be_runnable` (`#[cfg(unix)]`): `mac_sidecar_dir` with the helper at
  mode 0o644 is refused by `plan::sidecar`, at 0o755 accepted. Update `mac_sidecar_dir` to
  write the helper at 0o755 on unix so the existing tests keep passing.
- `mac.rs`: `minos_of_reads_the_build_version_block` (a copy of a real `otool -l` snippet with
  placeholder values, one with `minos 11.0`, one with `minos 12.0`, and one without a
  `LC_BUILD_VERSION`, which gives `None`); `an_app_tree_is_checked_for_its_parts_and_execute_bits`
  (`#[cfg(unix)]`, temp dir: complete tree gives an empty list; helper at 0o644 names it;
  missing `Info.plist` names it; a non-runnable file in `Contents/MacOS` names it).

**Check:** `cargo test -p keitora-bundle`, `cargo clippy -p keitora-bundle --all-targets -- -D warnings`.
Do not run the bundle itself in this step (it builds the app and the helper; it is run once
by hand in Step 7).

**Windows:** `Host::Windows` paths in `run.rs` do not change; `require_sidecar` returns what
it was given.

**Commit:** `feat(bundle): check the Mac bundle's layout, run bits and macOS 12.0 target`

---

## Step 7: our own `hdiutil` DMG step

**Files:** new `tools/keitora-bundle/src/dmg.rs` (add `pub mod dmg;` to `lib.rs`);
changes in `plan.rs` (`Host::formats`), `run.rs`; docs `packaging/README.md` (the paragraph
saying the first Mac bundle downloads `create-dmg`).

**What exists (verified):**
- `Host::MacOs.formats()` is `[App, Dmg]`; a test pins it (`plan/tests.rs` ~line 202).
- `run::run` finds the DMG with `first_of(&outputs, PackageFormat::Dmg, ..)`, notarizes it
  (`mac::notarize_dmg`), `updater_payloads` keeps `Nsis | Dmg` outputs, `publish_name` maps any
  `*.dmg` to `Keitora_<v>_<arch>.dmg`, `mac_checks` verifies the DMG's app via
  `verify_dmg_app`.
- `cmd::run` and `cmd::output` run a `Command` and return errors as `String`.
- The icon is `paths.icons().join("icon.icns")` (in `plan::config`'s icon list).
- `plan::PRODUCT_NAME` is `Keitora`. The signing identity is `signing.mac_identity`.

**Change:**
- `Host::MacOs.formats()` becomes `[App]`. The packager no longer makes a DMG.
- `dmg.rs` has one entry point:
  `make(app: &Path, icns: &Path, out_dir: &Path, identity: Option<&str>) -> Result<PathBuf, String>`
  returning `<out_dir>/Keitora.dmg`. Steps, each a small function:
  1. `stage`: a fresh folder `<out_dir>/dmg-stage` holding a copy of the app made with
     `ditto <app> <stage>/Keitora.app` (keeps links, modes, extended attributes and the
     signature) and a symlink `Applications -> /Applications`. Never `cp -r`.
  2. `create_args(stage, rw_path)` builds the arguments for
     `hdiutil create -volname Keitora -srcfolder <stage> -fs HFS+ -format UDRW -ov <rw.dmg>`
     (add `-fsargs`/size options only if the default fails; keep it simple first).
  3. Attach at a private mount point: `<out_dir>/dmg-mount` made fresh, using
     `hdiutil attach -nobrowse -noverify -noautoopen -mountpoint <that path> <rw.dmg>`.
  4. Volume icon: copy `icns` to `<mount>/.VolumeIcon.icns`; run `SetFile -a C <mount>` if
     `SetFile` is found (`xcrun --find SetFile`); if it is not found print a note and go on.
  5. Detach by that mount point only: `hdiutil detach <mount>`; on failure retry twice after a
     short wait, then fail. **Never** `detach -force`, never detach by volume name or by
     `/Volumes/...`, never list or touch other images. Detach also runs when step 4 fails
     (use a guard value or a closure that always runs the detach, then returns the first
     error).
  6. `hdiutil convert <rw.dmg> -format UDZO -ov -o <out_dir>/Keitora.dmg`; delete the rw file.
  7. With an identity: `codesign --force --sign <identity> --timestamp <dmg>`.
     (Notarization stays where it is, after `make`.)
- Pure helpers, all unit tested: `stage_names()` (the two entries in the stage folder),
  `create_args`, `attach_args`, `detach_args`, `convert_args` (each returns the full argument
  vector so a test can compare it), and `rw_name`/`dmg_name` constants.
- `run.rs`: after `cargo_packager::package`, on macOS call `dmg::make(&app, &icns, &out_dir,
  signing.mac_identity.as_deref())` where `app = first_of(&outputs, PackageFormat::App, |p| p.is_dir())`.
  Use its path for `notarize_dmg`, for `mac_checks`, and add it to `published` (change
  `updater_payloads` to take the extra files, and drop `PackageFormat::Dmg` from its filter).
- `packaging/README.md`: replace the `create-dmg` sentence with "the DMG is made by
  `hdiutil` (`tools/keitora-bundle/src/dmg.rs`)" and add the one-time helper build and the
  command line to bundle on a Mac:
  `cargo run --locked -p keitora-bundle -- --sidecar-dir target/keitora-herdr/<build id>/sidecar`.
  Leave the "macOS releases are paused" text for the later docs phase.

**Tests:**
- `plan/tests.rs`: update the formats assertion to `[App]`.
- `dmg.rs` (every OS; no process is run): `the_stage_holds_the_app_and_an_applications_link`
  (names only), `create_args_name_the_volume_and_format`, `attach_args_use_a_private_mount_point_and_nobrowse`
  (assert the mount path is the one passed in and that the arguments contain no `/Volumes`),
  `detach_args_name_only_the_mount_point` (assert no `-force`), `convert_args_make_a_compressed_image`.
- `run.rs`/`release.rs`: `the_published_set_still_names_the_dmg` (call `publish_name` with the
  new `Keitora.dmg`; expect `Keitora_<v>_aarch64.dmg`).
- `#[cfg(target_os = "macos")] #[ignore]` test `makes_a_real_dmg_in_a_temp_folder`: makes a tiny
  fake `.app` (one script, one `Info.plist`) in a temp dir, runs `make`, then
  `hdiutil imageinfo` on the result (read-only), and checks that no mount remains under
  the temp folder. Run it by hand once on a Mac with `cargo test -p keitora-bundle -- --ignored makes_a_real_dmg`.
  The only mount it creates is at a path inside its own temp folder, so it cannot touch
  other disks.
- By hand, once, on a Mac: `cargo run --locked -p keitora-bundle -- --sidecar-dir <built helper
  sidecar>` (needs the helper from `python3 scripts/herdr-fork-build.py`), then
  `hdiutil imageinfo` on the published DMG and `codesign -dv` only if you signed. Do not open
  Finder windows or eject anything by hand during this.

**Check:** `cargo test -p keitora-bundle`, `cargo clippy -p keitora-bundle --all-targets -- -D warnings`.

**Commit:** `feat(bundle): make the Mac DMG with our own hdiutil step`

---

## Step 8: Mac build in `release-check` CI, and docs

**File:** `.github/workflows/release-check.yml`. Docs: `packaging/README.md`, the header of
`release-check.yml`.

**What exists (verified):** `release-check.yml` has one job, `release-build` on
`windows-latest` (`continue-on-error: true`, 60 min), runs on pushes to main (path filters
that already include `crates/**`, `tools/**`, `vendor/**`, `packaging/**`, `Cargo.*`,
`rust-toolchain.toml`, `.github/actions/**`, itself) and by hand; never on PRs. It uses
`./.github/actions/setup-rust` with a `key-prefix` and `save-rust-cache`. `release.yml` shows
how the helper is built (`python scripts/herdr-fork-build.py --jobs 4`, cache of
`target/keitora-herdr/<id>/work/{zig,zig-cache,target}`, key on `scripts/herdr-fork.json`) and
how its output folder is `target/keitora-herdr/<id>/sidecar`. `ci.yml` already runs
`macos-latest`. `keitora-bundle keygen --out <dir>` writes `updater.key` and `updater.pub`
(password `dry-run`). The bundle reads `TAURI_SIGNING_PRIVATE_KEY` (text or file path) and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, and `--updater-pubkey`.

**Change:** add job `mac-bundle`, `runs-on: macos-latest`, `continue-on-error: true`,
`timeout-minutes: 90`, only `actions/*` actions. Steps, in order:
1. `actions/checkout`.
2. `./.github/actions/setup-rust` with `key-prefix: cargo-release-check` (the cache key adds the
   runner OS, so Mac and Windows do not collide).
3. Read the fork pin (`id`, `hosted`) as in `release.yml`; skip the next three steps when it is
   not hosted, and say so in the step summary (the bundle step then fails with its own clear
   message; the job is informational).
4. Restore the fork build cache (`actions/cache/restore`), key
   `keitora-herdr-${{ runner.os }}-${{ hashFiles('scripts/herdr-fork.json') }}`.
5. `python3 scripts/herdr-fork-build.py --jobs 4`.
6. Save that cache (only on `refs/heads/main` when the restore missed).
7. `cargo run -q --locked -p keitora-bundle -- keygen --out "$RUNNER_TEMP/dry-key"`.
8. Bundle, unsigned, with the throwaway key: set `TAURI_SIGNING_PRIVATE_KEY` to the key file's
   path, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD=dry-run`, and run
   `cargo run --release --locked -j 4 -p keitora-bundle -- --jobs 4 --sidecar-dir target/keitora-herdr/<id>/sidecar --updater-pubkey "$RUNNER_TEMP/dry-key/updater.pub"`
   (a debug build of the bundle tool is fine; the app build inside it is release). No Apple
   variable is set, so nothing is signed or notarized. The bundle's own layout checks (Step 6)
   make the job fail on a missing helper, a non-runnable file or a wrong macOS target.
9. Upload `target/keitora-bundle/` minus `bin/` and `out/` as artifact `keitora-macos-unsigned`
   (`retention-days: 14`, `if-no-files-found: error`).
10. Save the cargo cache like the Windows job does (trim list: same as Windows, with the
    non-`.exe` names: `target/release/keitora*`).

Update the header comment of the file ("The app's release build on Windows" becomes "on Windows
and on a Mac").

**Tests:** there is no unit test for YAML. Check by:
- Reading the diff against `release.yml` for the helper steps (same paths and keys).
- `python3 -c 'import yaml,sys; yaml.safe_load(open(".github/workflows/release-check.yml"))'`
  (parse only). If `actionlint` is installed, run it on the file.
- After merge to main (or by `workflow_dispatch`), read the first run: the job must reach the
  upload step; a failure is read from the log, not skipped.
- Local equivalent, once, on a Mac: steps 7-8 by hand, then `otool -l` on the app inside
  `target/keitora-bundle/<version>` is not needed because the bundle checks it.

**Docs:** in `packaging/README.md` add one short paragraph under "How a release is built": the
Mac bundle needs the helper folder, and where `release-check.yml` shows the exact commands.

**Check (crates):** none changed. Run `cargo fmt --all --check` and the git-grep id check.

**Commit:** `ci(release-check): build an unsigned Mac bundle with the helper`

---

## Phase-end run (once, after Step 8)

Run these once, in this order, on a Mac, and fix anything they report in the step that caused
it (a new commit on top is fine):

1. `cargo fmt --all --check`
2. `cargo clippy --workspace --all-targets --locked -- -D warnings`
3. `cargo test --workspace --locked --no-fail-fast`
4. `yarn test`
5. `git grep -nE '#[0-9]{3,4}' -- crates tools scripts .github packaging` prints nothing new, and
   `git log main..HEAD --format=%B | grep -E '#[0-9]'` prints nothing.

Expected: the workspace passes, including the test that failed before this phase (the
earlier run had 6,045 passed, 1 failed, 3 ignored).

Windows is checked by CI on the pull request (`ci.yml` `windows-latest`). Do not merge until
that leg is green. If a Windows test fails, the change in that step leaked out of its `cfg`;
fix it there.

## Done when

- [ ] `real_homes` lists `~/.local/state/<app id>`, `$XDG_STATE_HOME/<app id>` and the old
      app's Mac folders; tests prove an armed guard refuses them.
- [ ] `real_projects_open_a_shell_in_any_worktree_and_run_nothing_else` passes on a Mac that has
      `keitora` installed on its login `PATH`.
- [ ] `keitora-test-home` has no hard-coded `.exe` outside Windows-gated code, and
      `scripts/test-home.sh` builds a Test home on a plain Mac.
- [ ] `keitora-bundle` on a Mac: no `create-dmg` is used or downloaded; the DMG is made, signed
      when an identity is set, and published under the same file name as before.
- [ ] A Mac bundle without the helper is refused before anything is built.
- [ ] The packaged app, the DMG's app and the update archive's app all pass the layout and
      execute-bit checks; the updater refuses a staged bundle with a non-runnable app or helper.
- [ ] `otool -l` of the bundled app says `minos 12.0`; `Info.plist` says `12.0`.
- [ ] `release-check.yml` has a `mac-bundle` job whose first run reaches the upload step.
- [ ] Phase-end run is green; Windows CI is green.

## Risks and notes

- **`hdiutil`:** only ever attach at a private path and detach that same path. Do not run the
  ignored real-DMG test on a machine while a disk image you care about is busy; it will not
  touch it, but unmounting problems are easier to diagnose with nothing else going on.
- **Helper in CI:** the helper build downloads Zig and clones the fork. A fork host outage
  fails the informational job, not the repo's gate.
- **Changing `HostEnv`:** three struct literals need the new field; use
  `..HostEnv::for_tests()`.
- **Test home PATH on Mac** is `<bin>:/usr/bin:/bin`. A machine-wide `keitora` in `/usr/bin`
  would still be seen. That is accepted: it is the Test home's stated `PATH`.

## Open decisions (flag to the owner, do not guess)

1. DMG window layout (icon positions, background art) is dropped. Is a plain window acceptable?
2. If `SetFile` is missing, the volume icon is skipped with a note. Should that fail a signed
   build instead?
3. The Mac build also on pull requests (the proposal says so; `release-check.yml` says "never
   on PRs"). This phase adds it to `release-check.yml` only.
4. The helper is required on every macOS bundle, also a local one. A local developer builds it
   once. Is an opt-out flag wanted?
