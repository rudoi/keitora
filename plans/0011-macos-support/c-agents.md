# Phase C: agents on Mac

Part of the Mac plan in `proposal.md`. This file is written to be built from alone. Every
symbol named here was read in the code. Where the code and the proposal disagree, this file
says so (section 3) and the code wins.

Goal: on a Mac, Claude, Codex and Antigravity start in a lane, report status, resume, and take
part in transfer, switch, drive and agent updates. Windows behavior does not change.

## 1. Read this first

### 1.1 Rules for every step

- **Windows arm is the old code, moved and not edited.** Each Windows-or-Mac split keeps the
  current Windows lines word for word. Existing Windows tests stay as they are.
- **No plan or task ids** in code, comments, test names or commit messages (AGENTS.md).
  Placeholder names only: `proj`, `alpha`, `/Users/me`, `/Applications/Keitora.app`, `claude`,
  `codex`, `agy`.
- **Fail closed.** Any doubt about a path, a word or a shell refuses, with a message that starts
  with the path.
- Pure rules take the platform as a parameter (`Flavor`, section 4.1), so Mac rules are tested
  on a Windows machine too, and the other way round.
- New logic ships with `#[cfg(test)]` tests in the same step. Each step must compile and pass
  its own crate checks (section 8) before the next starts.

### 1.2 What C needs from Phase A

- Test-home fake agents have Mac names with no `.exe`: `claude`, `codex`, `agy`, `npm/codex`,
  `npm/npm`, and the registry paths `install_fake_agents` writes follow
  (`tools/keitora-test-home/src/layout.rs` `FAKE_NAMES`; `agents.rs` lines that join
  `claude.exe`, `npm/codex.exe`, `agy.exe`).
- Step C12 also needs those files to carry mode 0755 on Unix (both the placeholder files and the
  copied fake exe). If A did not do it, C12 does it.
- `keitora_on_path` and `real_pane_vars` do not read the real machine in tests (the one failing
  test in the proposal).

### 1.3 What C needs from Phase B (written in `b-terminals.md`)

Steps C1, C2, C4 to C11 compile and test on a Mac with nothing from B. Only C3 and the
server-level tests in C12 need these. If B named them differently, use B's names.

| Need | Used by |
|---|---|
| `ServerHome` builds on a Mac with no `SystemRoot` or `cmd.exe` check, and keeps the pane shell: `pub fn shell(&self) -> &Path` (absolute path of the shell the server starts in panes, the user's login shell) | C3 |
| `normalize_path`, `is_under`, `is_absolute_home` in `server/herdr.rs` are right for Mac text (`/`, case folded like `path_key::FOLD_CASE`). `Server::create` and `run_agent` compare lane folders and the agent with `normalize_path` | C3 |
| `Server::process_image(pid)` gives the real file path of the running process (`proc_pidpath`) | C4 |
| `home_host` has a Mac arm that calls `LiveShellSpec { app_dir, update_home, cli_dir, .. }`. The `PATH` it puts in `vars` is the login shell's `PATH` | C2, C5 |
| A Mac fake `ServerOps` and a Mac `rig()` for `server/lifecycle/tests` | C12 |
| A Mac `common::start` for `crates/keitora-live/tests/common` (real helper, kill-on-close) | C12 last item |

Checks by hand on the real helper, after B (nothing here can be unit tested):

1. After `exec '<agent>'` the pane's process is the agent. What does `pane process-info` report
   for `shell_pid` and `foreground_processes`? C4 handles both answers (section 4.4); write down
   which one is true.
2. When the exec'd agent exits, the pane closes (leaves `pane list`). The early-exit watch
   (`EARLY_EXIT_WINDOW`) and `Ran::Exited` rely on it.
3. zsh, bash and fish each start the agent from the typed line, with an apostrophe-free path
   that has spaces, `$`, a backtick and non-ASCII letters.

## 2. How agents run today (verified)

- The terminal server's allowlist (`classify_call` in `server/lifecycle.rs`) takes a typed agent
  run as `pane run <pane> "<abs path>"[ <tail words>] & exit`. `quoted()` checks the text,
  `Server::run_agent` builds it from `AGENT_EXIT_SUFFIX` (`" & exit"`).
- `check_live_agent_path` and the backend launcher (`RealCliLauncher::vet` in
  `sessions/launcher.rs`) both call `vet_live_agent` in `server/agent.rs`. The launcher refuses
  first. Both judge a Windows drive path, `.exe`, `.cmd` or `.bat`, no cmd metacharacter, no `;`.
- `Server::create` sets the pane `PATH` with `pane_path_front` (agent folder, managed CLI folder,
  then the server's `PATH`, joined with `;`).
- `FlowGuard::require_flows` (`flows/guard.rs`) returns `Unavailable` on every OS but Windows.
  That is the one switch that turns off transfer, switch, drive swap and agent update
  (`real/exec.rs`, `real/surface/sessions.rs`, `flows/transfer.rs`, `flows/drive_swap.rs`,
  `flows/drive_live.rs`, `real/mod.rs::require_update_home`). Nothing else in those flows is
  Windows-only. `keitora_core::transfer` already spawns Codex on Unix in its own process group
  (`AppServer::spawn_command` calls `process_group(0)`; `teardown_child` kills the group).

## 3. Where the code and the proposal disagree

1. **`agent_update_asks: cfg!(windows)` is not a gap.** The dialog asks to stop sessions first
   only because Windows cannot replace a running exe (`should_ask_to_stop`, `ask_to_stop_copy`
   say so: "Windows can't replace..."). A Mac replaces files freely. Decision: keep it off on
   Mac; add a doc comment and a pin test (C10). Open decision 1 gives the other choice.
2. **Apostrophes and control characters are not enough for the launch line.** In fish, a
   backslash escapes inside single quotes. Refuse backslash too. Also refuse `:` (it would split
   the pane `PATH`) and U+2028, U+2029.
3. **`exec` changes what "the agent is running" means.** After `exec`, the pane's shell process
   becomes the agent, so `shell_pid` is the agent's pid. Today's checks drop `shell_pid`
   (`pane_io.rs` `runs_agent_cli`, `runs_besides_shell`, `real/mod.rs` `Foreground`), so they
   would never see the agent. The proposal does not list this. C4 fixes it.
4. **Image names lie on Mac.** Codex and Claude from npm or Homebrew are scripts or symlinks to
   versioned files, so the process image is `node` or `2.1.139`. `image_is_binary` and
   `is_shim` (extension based) fail. C4 gives `is_shim` a Unix rule.
5. **`quoted()` in the server allowlist is Windows-shaped** (quote marks, `& exit`). It is not
   in the proposal's list. C3.
6. **`UPDATE_PANE_SHELLS` is `[Cmd]`**, the Windows pane. Mac needs `[Posix, Fish]` (C7). The
   `HOST_SHELLS` list also holds PowerShell, which a Mac pane never runs.
7. **`SYSTEM_VARS` is shared with the test-home launch** (`tools/keitora-test-home/src/launch.rs`,
   `tools/keitora-fake-agents/tests/console.rs`). Do not change it. C9 adds `LIVE_SYSTEM_VARS`
   in `flows/guard.rs` and leaves the shared list alone.
8. **There is no file-share lock on Mac.** `hold_live` cannot pin a file against rename and
   delete. C8 gives a weaker, honest rule (identity recheck). It is less strong than Windows.
9. **The shipped CLI is `keitora-cli`**, not `keitora` (`keitora_tasks::bundled_cli`). The pane
   folder holds a link named `keitora` to it (C5). On Mac no copy is made and nothing goes stale,
   so the health probe in `managed_cli.rs` (`CliParts::production`) stays off.
10. **`npm_global_prefix` is Windows-shaped.** On Mac npm's bin folder is `<prefix>/bin` and its
    own `npmrc` is under `<prefix>/lib/node_modules/npm/`. C7 adds a Unix version.

## 4. Design

### 4.1 One platform parameter

In `server/agent.rs` add:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flavor { Windows, Unix }

impl Flavor {
    pub(crate) const HOST: Flavor =
        if cfg!(windows) { Flavor::Windows } else { Flavor::Unix };
    /// The byte that separates `PATH` entries.
    pub(crate) fn path_sep(self) -> u8 { /* b';' or b':' */ }
}
```

Every judging function gets an `_in(flavor, ..)` form. The old public name calls it with
`Flavor::HOST` and keeps its signature, so other callers do not change. The Windows branch of
each `_in` is the old body.

### 4.2 Rules for an agent path on Mac (`Flavor::Unix`)

A live agent path is accepted only if all hold, checked in this order. Each failure message
starts with the path, as today.

1. UTF-8.
2. Starts with `/`.
3. No control character (this includes NUL, newline, DEL), and none of `'`, `\`, U+2028, U+2029
   ("holds a character the shell would read").
4. No `.` or `..` part (`has_relative_part`, unchanged).
5. No `:` ("would split the pane's PATH").
6. File name is exactly `claude`, `codex` or `agy` (case as written; no extension stripping;
   `claude.exe` is refused).
7. Not inside a forbidden folder, compared as written and as the disk names both
   (`resolve_path`, so a symlink into a forbidden folder is caught), case folded
   (`path_key::normalize_path(text, false, FOLD_CASE)` and `path_key::is_within`). Folding on a
   case-sensitive volume only over-refuses. That is the safe side.
8. Is a file (`is_file`, follows symlinks) and is executable (`keitora_tasks::is_executable_file`).
   A symlink is fine: Homebrew and nvm link `codex` to a script.

The agent's own name (rule 6) is taken from the path as given, never from the symlink target.
The target is only used for rule 7.

### 4.3 What reaches a shell, and how each part is quoted or refused

| Typed or embedded text | Where | Rule |
|---|---|---|
| Agent path | `exec '<path>' ...` typed into the pane | Rules 4.2. Wrapped in single quotes. A path with `'` or `\` is refused, never escaped, because zsh, bash and fish escape differently. Spaces, `$`, backtick, `!`, `*`, `~` are literal inside single quotes in all three. |
| Tail words | same line | Each word must pass `live_tail_ok` (the exact grammar `build_agent_args` makes) and also match `[A-Za-z0-9_.=-]+`, not starting with `=`. Resume ids are already `is_safe_session_id`, at most 64 bytes. |
| Whole line | same line | Fixed shape `exec '<path>'( <word>)*`. No suffix, no `;`, no newline. Parsed back by `quoted()` before it is sent. |
| Update program | `'<path>' <args>; echo "<sentinel>$?"` | Same path rules (4.2 steps 1 to 5, 7, 8) with stems `npm`, `claude`, `agy`. Args must equal one of the fixed update arguments (`typed_update_kind`). |
| Update line | typed into the update pane | Parsed back by `update_line` (C9) before typing. |
| Pane `PATH` | passed as `--env PATH=...` argv, never typed | Entries absolute, no control character, no `:` inside one, repeats dropped. Relative and empty entries are dropped (on Unix they mean the current folder). |
| Pane working folder | `--cwd` argv | Plain absolute folder (4.2 steps 1 to 4), equal to a lane folder. |
| Hook program | inside `"..."` in a hook file command run by `/bin/sh` | Refused if it holds `"`, `$`, backtick, `\` or a control character (C6). |
| "Open shell" folder and variables | `.command` file | Each value single-quoted, `'` becomes `'\''`. Names must match `[A-Za-z_][A-Za-z0-9_]*`. Control characters refused (C11). |

Shells: only zsh, bash and fish run an agent. The shell is the file name of `shell()`
(from B), with any leading `-` removed. `sh`, `dash`, `ksh`, `nu`, `pwsh` and others are
refused with: `the pane's shell <name> can't start an agent: set your login shell to zsh, bash
or fish`. A shell lane with no agent still opens in any shell.

### 4.4 "Is the agent running" after `exec`

New helper in `sessions/pane_io.rs`:

```rust
/// The pids that may be the agent: every foreground pid, plus (on Unix) the pane's own
/// shell pid, less any pid that is still a shell. Windows: the listed pids less `shell_pid`.
pub(crate) fn candidate_pids(io: &dyn PaneIo, procs: &PaneProcesses) -> Vec<u32>
```

Unix rule, for each pid in `procs.pids` followed by `procs.shell_pid`, once each:

- A pid that is not `shell_pid` counts (as today).
- `shell_pid` counts only when its image is known and its file name is not a shell
  (`ShellFamily::classify(name).is_none()`). An unknown image is a shell (safe side).

Use it in `runs_besides_shell`, `runs_agent_cli`, `names_image` (all in `pane_io.rs`) and in
`real/mod.rs` `Foreground` (the code that reads `procs.shell_pid` near `SCRIPT_HOSTS`). This
works whichever way the helper reports an exec'd pane (check 1 in 1.3).

`is_shim(exe)` on Unix (a new body behind `cfg(unix)`; the Windows body is unchanged): true when
the file starts with `#!`, or when the file name after `canonicalize` differs from the file name
in the path. Both mean the process image will not carry the CLI's name. The check reads the file
(first two bytes) and the link, so it is only called at launch time as today. A `via_shim`
Unix pane counts any non-shell candidate as the agent in `Foreground` (Windows keeps its
`SCRIPT_HOSTS` rule).

### 4.5 Child environment for Codex flows (Mac)

`LIVE_CHILD_VARS` is Windows names. Mac list (names, each kept only when the app has it, exact
case): `HOME`, `USER`, `LOGNAME`, `SHELL`, `TMPDIR`, `LANG`, `LC_ALL`, `LC_CTYPE`,
`LC_MESSAGES`, `CODEX_HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME`,
`XDG_STATE_HOME`, `HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`, `ALL_PROXY`, `http_proxy`,
`https_proxy`, `no_proxy`, `SSL_CERT_FILE`, `SSL_CERT_DIR`, `NODE_EXTRA_CA_CERTS`. `PATH` is
built (4.6). Nothing else: no `HERDR_*`, `KEITORA_*`, `CLAUDE_CODE_*`, `SSH_AUTH_SOCK`, tokens.
`LIVE_SYSTEM_VARS` is empty on Mac. `HOME` matters most: Codex and npm find `~/.codex` and
`~/.npmrc` from it. (Open decision 3 is the proxy and certificate names.)

Lookup on Unix is exact case. Windows keeps the case-insensitive `lookup`.

### 4.6 `PATH` building

- `pane_path_front_in(flavor, front, base)` and `agent_pane_path` keep their meaning: front
  folders in order, then each entry of the server's own `PATH`, empty entries and repeats
  dropped. Unix splits on `:`, drops entries that are not absolute, hold a control character or
  are not UTF-8, and compares repeats with `normalize_path(.., false, FOLD_CASE)`.
- The server's own `PATH` is the login shell's, read by B with a time limit. C only consumes
  `LiveAgents.server_path`.
- The agent's folder goes first, so `#!/usr/bin/env node` in an npm shim finds the `node` that
  sits beside it (nvm).
- `CliDir::get` accepts a folder only when `is_plain_dir` and it has no `:` (Windows: no `;`).

### 4.7 Bundled `keitora` command in panes

`managed_cli.rs` today gives panes a folder only on Windows (`pane_cli_dir`, a copy under local
app data). On Mac:

- Folder: `<data_dir>/pane-bin`, inside the run's own data folder (never a shared one).
- Entry: a symlink `keitora` to the shipped CLI (`crate::hooks::shipped_cli()`, which is `None`
  for a dev, debug or translocated build, so those panes keep their old `PATH`).
- Made once per server life, at the first create (`CliDir` already does that).
- Safety: refuse if `<data_dir>/pane-bin` is a symlink or not a folder; create it with mode
  0700; replace `keitora` only when it is already a symlink (`install_symlink` in
  `keitora_core::hooks::cli_install` already refuses a regular file); leave it alone when it
  already points at the shipped CLI.
- Moved app: the next app start retargets the link at the first create. In-place update: same
  path, nothing to do. Dangling link after a move: also handled for `~/.local/bin/keitora` by
  `install_link_if_absent` (replaces only a dangling link); C6 adds a test.

### 4.8 Update line on Mac

Typed by `render_run_line(cmd, Posix | Fish, false)`:
`'<program>' <args>; echo "__KEITORA_AGENT_UPDATE_DONE:$?"` (zsh, bash) or `...$status"` (fish).
`FlowGuard::update_line` (Unix arm) accepts exactly: strip the suffix `; echo "<SENTINEL>$?"`
or `; echo "<SENTINEL>$status"`, then `'`, program up to the next `'`, then nothing or a space
and the arguments. The program passes the path rules; the arguments equal an update's. A
program holding `'` cuts early and leaves a remainder that no longer matches, so it is refused.

## 5. Changes per file

Names of new items are suggestions; tests may name them differently.

### `crates/keitora-live/src/server/agent.rs`

- Add `Flavor` (4.1), `is_plain_dir` / `is_plain_dir_in`, and Unix arms in `plain_agent_text`,
  `live_stem`, `lies_in`, `vet_live_agent`, `pane_path_front`, `CliDir::get`. Keep
  `is_plain_drive_dir`, `is_drive_path`, `AGENT_METACHARS` for Windows.
- `live_agent_forbidden`: on Unix also push the enclosing `.app` folder of `app_dir` (the first
  ancestor whose extension is `app`), so nothing in `Keitora.app` can be an agent. Both vets
  call this function, so they stay equal.
- Add `AgentShell { Zsh, Bash, Fish }` with `AgentShell::of(path: &Path) -> Option<AgentShell>`
  (file name, leading `-` removed, exact lowercase).
- Add `AGENT_EXEC_PREFIX: &str = "exec "`, `fn tail_word_ok(&str) -> bool` and
  `pub fn unix_run_line(path: &str, tail: &[&str]) -> Result<String, String>` (builds
  `exec '<path>' words..`, re-checks path and words).
- Add `#[cfg(test)] mod tests` (this file has none today).

### `crates/keitora-live/src/server/lifecycle.rs`

- `live_shell`: `is_plain_drive_dir` becomes `is_plain_dir` in both places (lane folders and
  `update_home`). Message "not a plain absolute path" is unchanged.
- `quoted()`: add the Unix arm (4.3). Windows arm unchanged.
- `Server::run_agent`: build the line by flavor (`unix_run_line` after
  `AgentShell::of(self.home.shell())`). Windows keeps `"path" ... & exit`.
- `Server::create`: for a vetted agent on Unix, refuse early (before `workspace create`) when
  the pane shell is not zsh, bash or fish. Use `pane_path_front` as today.
- Doc comments that say `"…"` and `& exit`: say which flavor.

### `crates/keitora-live/src/real/mod.rs`

- `live_agent_forbidden_of`: no change in call (the bundle rule lives in the shared function).
- `taskkill`: on Unix return `PathBuf::new()` (the core launcher ignores it on Unix).
- `system_env`: use `LIVE_SYSTEM_VARS`.
- `Foreground` block (about line 1080): use `candidate_pids`; Unix `via_shim` rule (4.4).
- `live_app_env`: unchanged code, new `LIVE_CHILD_VARS` per OS.

### `crates/keitora-live/src/sessions/pane_io.rs`

- Add `candidate_pids`; use it in `runs_besides_shell`, `runs_agent_cli`, `names_image`.
- `is_shim`: add the Unix body (4.4).
- `cli_exe` (test helper, `cfg(all(test, windows))`): make it `cfg(test)`, `.exe` on Windows, bare
  name on Unix.

### `crates/keitora-live/src/sessions/launcher.rs`

- No production change (the vet is `vet_live_agent`). Update docs that say `claude.exe`.
- `FakeLauncher`: default extension `"exe"` on Windows and none on Unix; `with_cmd_shims` is
  Windows-only in meaning (on Unix it equals `new`).
- Tests: see C12.

### `crates/keitora-live/src/managed_cli.rs`

- Add (cfg Unix) `pane_cli_dir_in(data_dir: &Path, bundled: &Path) -> Option<PathBuf>` and
  `pane_cli_dir_for_data(data_dir: PathBuf) -> Option<PathBuf>` (calls `shipped_cli`).
- `managed_dir(false, _)` stays `None`; `CliParts::production` stays `None` on Mac.
- `host.rs` Mac arm (B's): `cli_dir: Some(CliDir::new(move || crate::managed_cli::pane_cli_dir_for_data(data.clone())))`
  with `data = homes.data_dir.clone()`. If B's arm is not merged yet, leave this line for the
  merge and test the function alone.

### `crates/keitora-live/src/flows/guard.rs`

- `require_flows`: `cfg!(any(windows, target_os = "macos"))`. Rename `WINDOWS_ONLY` to
  `UNSUPPORTED_OS` with text `the live flows run on Windows and macOS only`. Update its two
  readers (tests and the one in `a_home_without_live_flows...`).
- Add `LIVE_SYSTEM_VARS` and the Mac `LIVE_CHILD_VARS` (two `cfg` items; same name, different
  size). `FlowGuard::new` and `real/mod.rs::system_env` use `LIVE_SYSTEM_VARS`.
- `LiveFlows::app_var`: exact-case lookup on Unix.
- `update_home`: `is_plain_dir`; message for Unix: `your home folder <p> isn't a plain absolute
  folder, and an agent update's pane opens only there: update the CLI from a terminal`.
- `path_npm_for`: Unix body (4.9 below).
- `update_program`: do `replace('/', "\\")` and `cmd_safe` only on Windows; on Unix use
  `posix_safe` (C7).
- `update_line`: Unix arm (4.8).
- `live_child_env`: `agent_pane_path` already flavored.
- `hold_live`: Unix body (C8). `vet_live_codex`: unchanged.
- Tests: add a Unix twin of the `windows` test module (C12).

`path_npm_for` on Unix: split the app `PATH` on `:`; skip entries that are empty or not
absolute; take the first `npm` for which `is_executable_file` holds. If its folder is the CLI's
folder (`path_key::same_path`), use it. Otherwise compute `npm_global_bin_unix` (C7) and use it
when that folder is the CLI's folder. Otherwise refuse with the same message shape as today
(npm path, where it installs, where the CLI is).

### `crates/keitora-live/src/flows/agent_update.rs`

- `run`: pick the allowed shells by OS: `UPDATE_PANE_SHELLS` on Windows,
  `UPDATE_PANE_SHELLS_UNIX` elsewhere. The `windows` argument is already `cfg!(windows)`.
- `AgentUpdatePane::shell` is already generic (image file name). Doc "cmd.exe" becomes "the
  shell".
- `type_line`: call the recheck (C8) before typing.

### `crates/keitora-live/src/hooks.rs`

- No production change. Tests only (C6).

### `crates/keitora-live/src/cli_notice.rs`

- Test only: a dangling link is offered again (C6).

### `crates/keitora-live/src/opener.rs`

- `OsOpener::new(env, scratch: Option<PathBuf>)`; Mac arm of `open_shell` writes a `.command`
  file (C11). Add pure `shell_script`. Caller: `crates/keitora-app/src/boot.rs` line ~637
  passes `settings.homes.as_ref().map(|h| h.data_dir.join("open-shell"))`.

### `crates/keitora-core/src/hooks/claude.rs`

- Add `pub fn bin_is_quotable(bin: &str) -> bool` (Unix: false for `"`, `$`, backtick, `\`, any
  control character; Windows: always true). Use it in `resolve_keitora_bin` (each branch, also
  `on_path`), `resolve_global_keitora_bin` and `KeitoraBinSources::runnable`.

### `crates/keitora-core/src/agent_updates/{model.rs, pane.rs, mod.rs}`

- `model.rs`: add `npm_global_bin_unix(npm_dir, user_home, var, read) -> String` and
  `posix_safe(cmd: &UpdateCommand) -> bool` (program has no `'`, `\`, control character; args no
  control character).
- `pane.rs`: add `pub const UPDATE_PANE_SHELLS_UNIX: [ShellFamily; 2] = [Posix, Fish];` and
  re-export it from `mod.rs` beside `UPDATE_PANE_SHELLS`.

### `crates/keitora-core/src/transfer/{seams.rs, app_server.rs}`

- `VettedExe`: add `with_recheck(self, f: Arc<dyn Fn() -> Result<(), String> + Send + Sync>)`
  and `recheck(&self) -> Result<(), String>` (`Ok` with no check set). `Debug` and `Clone` keep
  working.
- `SystemLauncher::version`, `spawn_app_server`, `run_summary` call `exe.recheck()` first: a
  failure is `None`, `SpawnError::Other(msg)`, `Err(msg)`.

### `crates/keitora-app/src/focus/mod.rs`

- No behavior change (section 3, item 1): add a doc comment on `agent_update_asks` that it is
  Windows because a running exe cannot be replaced there.

### `tools/keitora-test-home/src/agents.rs`

- `install_fake_agents`: set mode 0755 on Unix after writing or copying each file (skip if A
  did).

## 6. Steps

Each step ends with its checks (section 8) green and one commit. Commit text is plain
Conventional Commits, no ids, with the `Co-Authored-By` trailer.

### C1. Path rules by flavor

Files: `server/agent.rs`. No other file.
Do: add `Flavor`; add `_in` forms and Unix arms for `is_plain_dir`, `plain_agent_text`,
`live_stem`, `lies_in`, `vet_live_agent`, `pane_path_front`, `CliDir::get`; Unix arm of
`live_agent_forbidden` adds the `.app` bundle.
Compiles: old names keep their signatures; only new items are added.
Tests (new `mod tests` in `agent.rs`, run on every OS, built with `tempfile`):
- Unix path rules over text: accepts `/Users/me/bin/claude`; refuses relative, `~/x/claude`,
  `/a/../claude`, `/a/./claude`, a path with `'`, `\`, newline, tab, NUL, U+2028, `:`.
- Unix stem: `claude`, `codex`, `agy` pass; `Claude`, `claude.exe`, `claude.cmd`, `codex2`, `npm`
  refused for the agent stems.
- `vet_live_agent_in(Unix, ..)` on real temp files (cfg unix): executable file passes; same file
  at mode 0644 refused "is not executable"; a folder refused "is not a file"; a symlink to an
  executable passes; a symlink into the forbidden folder refused with "holds no user CLI"; upper
  case spelling of a forbidden folder refused.
- `live_agent_forbidden` (unix): `app_dir = /Applications/Keitora.app/Contents/MacOS` forbids
  `/Applications/Keitora.app`.
- `pane_path_front_in(Unix, ..)`: front first, repeats and empty entries dropped, a relative
  entry (`.`, `bin`) dropped, a non-UTF-8 entry dropped and the rest kept, a case-only repeat
  dropped.
- `pane_path_front_in(Windows, ..)` returns the same strings as before for the old fixtures
  (copy the three cases in `lifecycle/tests/live_agents.rs`, run on any OS).
- `is_plain_dir_in`: both flavors, both ways.
- `CliDir`: a Unix folder with `:` yields `None`; a plain one yields `Some`; lookup runs once.

### C2. Use the flavored checks at the server's front door

Files: `server/lifecycle.rs` (`live_shell` only), `real/mod.rs` (`taskkill`).
Do: `is_plain_dir` in `live_shell` (both calls); `taskkill` returns `PathBuf::new()` on Unix.
Tests: in the Windows-gated lifecycle tests nothing changes. Add one Unix test in `agent.rs` or
the Mac rig file (C12) that `live_shell` refuses a relative lane folder and accepts an absolute
one. If B's rig is not there yet, test `is_plain_dir` use through a tiny unit test of the two
filters in `lifecycle.rs`'s own test module (no server).

### C3. Launch line (needs B: `pane_shell`, Mac `assemble`)

Files: `server/agent.rs`, `server/lifecycle.rs`.
Do: `AgentShell`, `tail_word_ok`, `unix_run_line`, Unix arm of `quoted()`, `run_agent` and
`create` by flavor (4.3).
Tests (agent.rs, any OS, pure):
- `unix_run_line("/Users/me/bin/claude", [])` is `exec '/Users/me/bin/claude'` exactly.
- With codex words it is `exec '<p>' -c check_for_update_on_startup=false resume abc-123 ...`
  (build the words with `keitora_core::resume::build_agent_args`, never by hand, for every CLI,
  both autonomy values, fresh, continue, resume).
- Path with a space and `$` and backtick and a non-ASCII letter: kept, single quoted.
- Path with `'`, `\`, newline: `Err`.
- A word with a space, `;`, `$`, `'`, `"`, newline, or starting with `=`: `Err`.
- `quoted()` round trip: every line `unix_run_line` makes passes `classify_call(["pane","run",
  "p1", line])`. A line with a suffix `; x`, a second command, a missing closing quote, an
  extra space, or a tail not in the grammar fails.
- `AgentShell::of`: `/bin/zsh`, `-zsh`, `/opt/homebrew/bin/fish`, `/bin/bash` pass; `/bin/sh`,
  `/bin/dash`, `/usr/bin/pwsh`, `nu`, `ZSH` refused.
Server tests (need B's rig, in `lifecycle/tests/live_agents_unix.rs`): a created agent pane gets
`PATH` with the agent folder first; `run_agent` sends exactly the `exec` line; refused when the
agent is not the one the pane was made for, when the gate flips busy, when the shell is `sh`.

### C4. "Agent running" after exec

Files: `sessions/pane_io.rs`, `real/mod.rs`.
Do: `candidate_pids`, new `is_shim` body on Unix, and their uses (4.4).
Tests (`pane_io.rs`, use `FakeHost` images as the existing tests do):
- Unix: pane where `shell_pid` equals the only pid and its image is `/Users/me/bin/claude`:
  `runs_agent_cli` true, `seen` is `Runs`.
- Unix: `shell_pid` image is `/bin/zsh` and no other pid: not running (bare shell).
- Unix: `shell_pid` image unknown: not running.
- Unix: `shell_pid` plus a child `node` with `via_shim`: running; without `via_shim`: not.
- Windows semantics unchanged: the existing tests stay (they run on Windows CI; on Mac the
  Windows-only ones stay gated).
- `is_shim` (unix, real files): `#!/usr/bin/env node` script true; a Mach-O-like binary named
  `claude` false; a symlink `claude` to `versions/2.1.139` true; a symlink to a same-named file
  false.
`Foreground` in `real/mod.rs`: extend its existing test (if none runs on Mac, add one using the
fake host) for the exec'd pane.

### C5. Bundled command in panes

Files: `managed_cli.rs` (and the one `host.rs` line when B's arm exists).
Do: `pane_cli_dir_in`, `pane_cli_dir_for_data` (4.7).
Tests (`managed_cli_tests.rs`, `cfg(unix)`, temp folders):
- Creates `<data>/pane-bin/keitora` -> bundled; mode of the folder is 0700.
- Second call changes nothing (same link).
- Bundled path changed (moved app): link retargeted.
- `<data>/pane-bin` is a symlink: `None`. It is a regular file: `None`.
- `keitora` already a regular file: kept, folder not returned (`None`) and the file untouched.
- No bundled CLI (`None`): `None`, nothing created.
- `managed_dir(false, Some(abs))` still `None` (exists today; keep).

### C6. Hooks and the user link

Files: `keitora-core/src/hooks/claude.rs`; tests in `keitora-live/src/hooks.rs` and
`cli_notice.rs`.
Do: `bin_is_quotable` and its uses (section 5).
Tests:
- core (cfg unix): resolvers skip `/tmp/a$b/keitora`, `/tmp/a"b/keitora`, ``/tmp/a`b/keitora``,
  `/tmp/a\b/keitora` and fall through to the next source; accept
  `/Applications/Keitora.app/Contents/MacOS/keitora-cli`; Windows paths unchanged (cfg windows
  test or a text test with `bin_is_quotable` stubbed to the Windows rule is not needed: the
  Windows arm is `true`).
- `hooks.rs` (any Unix; reuse `world`, `pass`, `bin_at`, `on_path`): in-place update, same bundled
  path, new file contents: no entry rewritten. Moved app: old path gone, after the gone wait
  every entry names the new bundled path. Name both tests by what they show.
- `cli_notice.rs`: `decide(false, ..)` with a dangling `~/.local/bin/keitora` offers the link
  again; a working link offers nothing.

### C7. Update rules for Unix (core)

Files: `agent_updates/model.rs`, `pane.rs`, `mod.rs`.
Do: `npm_global_bin_unix`, `posix_safe`, `UPDATE_PANE_SHELLS_UNIX`.
Tests (`model.rs` tests, any OS):
- `npm_global_bin_unix`: default (`/opt/homebrew/bin` -> `/opt/homebrew/bin`); nvm
  (`~/.nvm/versions/node/v22/bin`); `NPM_CONFIG_PREFIX=/Users/me/.npm-global` ->
  `/Users/me/.npm-global/bin`; `~/.npmrc` with `prefix=~/.npm-global` and with
  `prefix="${HOME}/g"`; builtin npmrc under `../lib/node_modules/npm/npmrc`; blank values skipped;
  trailing slash trimmed.
- `posix_safe`: program with `'`, `\`, newline refused; plain path accepted; args with a newline
  refused.
- `pane_shell_family` with `UPDATE_PANE_SHELLS_UNIX`: `zsh`, `bash`, `fish` pass; `pwsh`, `cmd`,
  `nu` refused with the existing message.

### C8. Hold on Unix

Files: `keitora-core/src/transfer/seams.rs`, `app_server.rs`; `keitora-live/src/flows/guard.rs`
(`hold_live`).
Do: `VettedExe::with_recheck` and `recheck`; `SystemLauncher` calls it; Unix `hold_live` opens
the file read-only, records `(dev, ino, len, mtime)` of the open file, keeps the file in the
hold, and sets a recheck that `stat`s the path (following links) and compares. A change gives
`<path> changed after it was checked`.
Compiles: Windows `hold_live` unchanged. `WINDOWS_ONLY` text change lands in C9.
Tests:
- core: a `VettedExe` with a recheck that fails makes `SystemLauncher::version`,
  `spawn_app_server`, `run_summary` fail with that text (use a fake launch that must not run).
  No recheck: unchanged.
- live (cfg unix, temp files): fresh hold rechecks `Ok`; file replaced by rename of another file:
  `Err`; file appended: `Err`; symlink re-pointed: `Err`; file deleted: `Err`.

### C9. Turn the flows on

Files: `flows/guard.rs`, `real/mod.rs`, `flows/agent_update.rs`, `sessions/live_flow_tests.rs`
(the line that reads `SYSTEM_VARS`).
Do: everything listed for `flows/guard.rs` and `flows/agent_update.rs` in section 5.
Tests (new `mod unix` beside the existing `mod windows` in `guard.rs` tests; mirror each
Windows test with Mac names, same assertions):
- live guard only vets the user's `codex` (executable, outside forbidden); `codex` in a forbidden
  folder refused ("holds no user CLI"); `claude` refused for Codex.
- `live_child_env`: `PATH` is `<codex dir>:<app entries>`; vars are the Mac list that the app
  has; `HOME` present; no `HERDR_`, `KEITORA_`, `CLAUDE_CODE_` names; no variable outside the
  list.
- `live_transfer_home` is narrow-write and contains only the expected Codex home.
- `update_program` / `update_line` round trip for each of: npm update of Claude and Codex,
  `claude update`, `agy update` (build the line with `render_run_line(.., Posix, false)` and
  `Fish`). Refuse: bare name, forbidden folder, other program, altered args, relative program,
  missing file, a line with a suffix after the sentinel, a program path with `'` (the line cuts
  early and fails).
- `path_npm_for`: npm beside the CLI; npm whose prefix (via `NPM_CONFIG_PREFIX`) is the CLI
  folder; npm that installs elsewhere refused with the reason; relative `PATH` entries skipped;
  empty `PATH` is `Ok(None)`.
- `update_home` accepts `/Users/me`, refuses a relative home.
- `a_home_without_live_flows_refuses_every_flow_by_name` expects the new text on unsupported OS
  and the old text on Windows and Mac (the "runs only on the home's live lanes" case).
- Update the assert in `live_flow_tests.rs` to use `LIVE_SYSTEM_VARS`.

### C10. Update dialog on Mac

Files: `keitora-app/src/focus/mod.rs` (comment) and its test.
Test: the default of a new shell is `cfg!(windows)`; with `asks = false` the dialog goes straight
to running (exists in `daemon_updates.rs`: check it is not Windows-gated; if it is, ungate it).

### C11. Open shell on Mac

Files: `opener.rs`, `keitora-app/src/boot.rs` (one argument).
Do: pure `shell_script(dir, env) -> Result<String, String>`, writer, and the Mac arm. With an
empty `env` keep today's `open -a Terminal <dir>`.
Script text (single quotes only, built by one `sq()` helper):

```
#!/bin/sh
rm -f -- "$0"
cd -- '<dir>' || exit 1
export NAME='value'
case "$SHELL" in /*) ;; *) SHELL=/bin/zsh ;; esac
exec "$SHELL" -l
```

Rules: `dir` UTF-8, absolute, no control character; names match `[A-Za-z_][A-Za-z0-9_]*`; values
UTF-8 with no control character (so no newline, NUL, CR). The script goes under `scratch`
(`<data_dir>/open-shell`), made 0700, file created with `create_new` and mode 0700, name from
pid and nanoseconds; files older than a day in that folder are removed first (best effort); the
file is removed when the spawn fails. Spawn: `open -a Terminal <file>`. The app's own
`HERDR_*` names need no removal: Terminal is started by the OS and inherits nothing.
Without a `scratch` the old refusal text stays.
Tests (any Unix):
- `shell_script` quotes `it's` as `'it'\''s'`, keeps `$HOME`, backticks, `!` and spaces literal.
- Refuses a name `A-B`, `1A`, ``A;B``; refuses a value or dir with newline, CR, NUL, ESC.
- Output passes `sh -n` (syntax check only, nothing runs). One more test runs the script body
  with the last line replaced by `printf '%s\n' "$KEITORA_HOME"` and an apostrophe in the
  value, and checks the output equals the value.
- Writer: mode is 0700, second file gets another name, an old file is swept, a fresh one is
  kept.
By hand: Terminal opens in the folder with the variables; the file is gone.

### C12. Mac twins of the Windows-only tests

Do these in this order. For each file: change the gate, run the file's tests on a Mac, fix the
cause, repeat. A test that cannot run on Mac keeps `#[cfg(windows)]` and gets a one-line reason
comment above it that starts `Windows only:`.

Gate to use where the test is about launch rules and flows: `#[cfg(any(windows, target_os =
"macos"))]`. Replace names with helpers: `pane_io::cli_exe(bin, cli)` for fake agent paths, and
`temp folder / "claude"` style names on Mac.

| File | Windows-gated now | What to do |
|---|---|---|
| `sessions/launcher.rs` tests (13) | `Tree` fixture writes `claude.exe`, `codex.cmd`, `.bat`, `.ps1`; `launcher()` | Add a `unix` test module with its own `Tree` (executable `claude`, `codex`, `agy`; one non-executable `claude`; a `claude.ps1`). Cases: saved path wins; blank, bare, relative, `~/` saved path falls back to discovery; saved path failing the vet (not executable, missing, forbidden) falls back, and the saved refusal wins when nothing is found; path with `'`, `\`, `:` refused by the launcher in the vet's words; forbidden folder through a symlink and in other case; Antigravity saved and found; wrong CLI's file refused ("is not agy"). `.cmd`, `.bat`, junction cases stay Windows with a reason. |
| `sessions/tests.rs` (about 125) | live-launch tests; `claude(sb)` helper | After `cli_exe` is generic, change the gate on all of them in one pass; run `cargo test -p keitora-live sessions::tests`; fix only literal `.exe`, `D:\` text or `cmd` words. |
| `sessions/live_flow_tests.rs` (1) | live update hold test | Mac twin: the hold ends at submit for `claude update`. Use `claude`. |
| `sessions/mod.rs`, `real/mod.rs`, `real/exec.rs`, `flows/turns.rs` (`cfg(all(test, windows))` helpers) | helpers only the Windows tests use | Gate like the tests that use them. |
| `flows/tests.rs` (about 30) | flows over fakes | Same single pass as `sessions/tests.rs`. |
| `flows/guard.rs` tests | `mod windows` | Done in C9 (`mod unix`). Keep `an_update_cmd_exe_would_misread_is_refused` Windows with reason `cmd metacharacters`. |
| `managed_cli_tests.rs` (3 windows) | copy and lock tests | Stay Windows (a running exe lock). Mac tests are C5's. Add the reason comment. |
| `real/tests.rs` (about 14, and contracts at lines 525 and 530) | `sessions_contract!`, `agent_updates_contract!` with `launches: #[cfg(windows)]` | Change to `#[cfg(any(windows, target_os = "macos"))]`. |
| `tests/live_canary.rs` line 192 | `sessions_contract!(real, launches: #[cfg(windows)], fakes: #[cfg(any())])` | Same gate change. The canary must still end with the canary folder empty: the pane-bin folder (C5) lives in the Test home's data folder, never in the process-wide folders; the test confirms it. Placeholder agents must be executable (A or `install_fake_agents`). |
| `server/lifecycle/tests/live_agents.rs` | Windows rig | New `live_agents_unix.rs` over B's Mac rig: vet, grammar, `exec` line, PATH, gate re-check, flip-busy, update pane folder, `CliDir` once. |
| `tests/home_drive.rs`, `tests/home_dispatch.rs`, `src/home_dispatch_gated.rs` (`.exe` at line 230) | `#![cfg(windows)]`, real server | Last, and only after B's Mac `common::start`. Replace `cfg(windows)` with the two-OS gate, use `herdr_bin()` for the Mac helper (skip with a note when `KEITORA_TEST_HERDR_BIN` is unset), use fake agent names from A, and check the banner and the early exit with a real `exec`. Until B lands, add a reason comment and list them in the final report. |

Rule for the exit report: every `#[cfg(windows)]` left in the files above has a `Windows only:`
reason, or a Mac twin with the same assertions.

## 7. Safety summary (checklist for the reviewer)

- No path or word is escaped. Each is refused unless it is plain, then wrapped in single quotes
  (paths) or matched against a small set (words, names).
- The line typed into a pane is rebuilt from parts and parsed back by the server's allowlist; a
  line that does not parse is never sent.
- The agent is the user's own CLI, outside Keitora's folders (data folder, server folder,
  `.app` bundle, `~/.keitora`, `~/.herdr`), executable, named exactly.
- The pane `PATH` has only absolute entries.
- Hooks never embed a program path with a shell-special character.
- Flows run Codex with an exact, short environment. No Keitora, herdr or Claude Code variable
  reaches it.
- The weakest point: Unix has no file-share hold. C8 narrows the vet-to-run gap with an identity
  recheck; it does not close it.

## 8. Checks

Per step (the crates it touched; `-p` names):

```
cargo fmt --all --check
cargo check -p keitora-live --all-targets
cargo test  -p keitora-live <module filter from the step>
cargo clippy -p keitora-live --all-targets
```

Swap the crate for `keitora-core`, `keitora-app` or `keitora-test-home` as the step says. Core
steps: filters `agent_updates::`, `hooks::`, `transfer::`. Live steps: `server::agent`,
`sessions::launcher`, `sessions::pane_io`, `flows::guard`, `managed_cli`, `opener`, `hooks`,
`cli_notice`. App step: `focus::`.

Before each commit: `git grep -nE '#[0-9]{3,4}' -- <changed files>` is empty, and
`git log -1 --format=%B | grep -E '#[0-9]'` is empty.

Windows: each step changes nothing on Windows except new tests and `cfg` splits. Push to CI and
read the Windows job before the next step. Do not skip it.

End of phase, once:

```
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets
yarn test
```

By hand at the end (needs B and the real helper): zsh, bash, fish each launch Claude, Codex and
Antigravity from a lane; status shows; quit and reopen resumes; agent exit closes the pane;
`keitora` runs in a pane; an agent update runs and reports its exit code; a transfer to Codex and
back works; "Open shell" opens Terminal with the home's variables.

## 9. Decisions made here

1. Agent path rules are stricter than the proposal: also refuse backslash, `:`, U+2028 and
   U+2029, and require an executable file.
2. One launch line for all three shells: `exec '<path>' <words>`.
3. Only zsh, bash, fish start an agent. Any other login shell refuses the agent with a message.
   Shell lanes still open.
4. Forbidden folders include the whole `.app` bundle.
5. The pane `keitora` is a symlink in `<data_dir>/pane-bin`, made by the app at the first create,
   and only in a shipped (non-dev, non-translocated) build.
6. `via_shim` on Unix is "script or renamed file"; a shim pane counts any non-shell process as
   the agent.
7. Agent update dialog does not ask to stop sessions on Mac.
8. Unix file hold is an identity recheck, not a lock.
9. `SYSTEM_VARS` is untouched; flows use `LIVE_SYSTEM_VARS`.
10. Open shell on Mac uses a self-deleting `.command` file under the home's data folder.

## 10. Open decisions for the owner

1. **Ask before an agent update on Mac?** Kept off (section 3, item 1). The alternative is to ask
   anyway, so sessions restart on the new version; then change the field to
   `cfg!(any(windows, target_os = "macos"))` and rewrite `ask_to_stop_copy` (its text blames
   Windows).
2. **Other login shells.** Refuse the agent (this file), or open a plain shell and show a toast.
   The toast needs a change in the session launch path.
3. **Proxy and certificate variables** in the Codex flow environment (4.5). They help on proxied
   networks. A proxy URL can carry a password. Drop them if that is a concern.
4. **Terminal app.** "Open shell" uses Terminal.app. Honoring another terminal needs a setting.
5. **Executable bit on the agent.** Required here. The saved-path fallback then skips a
   non-executable saved file and uses discovery.
