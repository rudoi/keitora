# 0011: A fully working Mac app

## Goal

On an Apple silicon Mac, a person can download Keitora, install it, run shells and agents in
every worktree, quit and come back to the same sessions, and get updates. It should do
everything the Windows app does, except where this plan says otherwise.

## What we tested

Tested on an Apple silicon Mac running macOS 26.3, from the commit that merged the GPUI app.

| Check | Result |
|---|---|
| Release build of the app | Works |
| Build of `keitora-herdr`, the terminal helper | Works (0.9.5-keitora.ff4c42535533) |
| DMG from `keitora-bundle` | Fails: `create-dmg` stops while ejecting a disk |
| DMG made by hand with `hdiutil`, helper added, ad-hoc signed | Made; its checksum and signature are valid |
| App opened directly on a Test home | Window shown; still running after 20 seconds |
| Terminals | Fail: "the home's terminal server runs on Windows only for now" |
| `cargo test --workspace` | 6,045 passed, 1 failed, 3 ignored |

Not tested: clicking through the app, installing from a DMG, Developer ID signing,
notarization, updates, and CI on the merge commit (GitHub returned errors).

Passing tests prove less than they seem to: the server lifecycle and isolation tests are
compiled on Windows only.

## Scope

**In:** terminals, shells, agents, agent hooks, conversation switching and agent updates on Mac;
moving over from the Tauri app; the installer; small Mac gaps in the app; Mac test tools; signed,
notarized releases with updates.

**Out:** Intel Macs (no helper build or update file exists for them), Linux, the iOS client, the
Mac App Store, and the Windows-only speed tests.

## What is missing

### 1. Terminal server

`home_host` in `keitora-live/src/host.rs` returns an error on every system but Windows. The
Windows version needs these replacements:

| Windows today | Mac replacement |
|---|---|
| Named pipe (`pipe_name`, `pipe_server_pid`) | Unix socket; peer PID from `LOCAL_PEERPID` |
| Marker files that hold a PID | None: the helper writes those on Windows only, so use the socket's peer PID |
| Process facts by handle (`isolation/win.rs`) | `proc_pidpath` and `proc_pidinfo` (path, start time) |
| Detached start flags | `setsid`, plus a thread that reaps the child |
| Kill-on-close Job | Process group ended by the launcher, plus a watcher for a launcher that crashes |
| Wait on a process handle | `kqueue` with `NOTE_EXIT` |
| `cmd.exe` as every shell | The user's login shell |
| `AutoRun` registry check | Not needed |
| `X:\` paths and `.exe`/`.cmd` checks | Absolute paths and the executable permission |
| `;` between `PATH` entries | `:` |

Safety rules stay the same: never adopt, stop or kill a server unless its program path, start
time and socket all match. Any doubt refuses.

**A Mac `ServerOps` alone is not enough.** These also hold Windows rules:

| Place | Windows rule |
|---|---|
| `lifecycle.rs`: `live_shell`, `assemble`, `server_config` | Drive paths, `USERPROFILE`, `SystemRoot`, `cmd.exe` |
| `lifecycle.rs`: `prepare`, `wait_markers`, `adopt` | Markers and FILETIME times |
| `lifecycle.rs`: `check_detached`, `check_ours`, `stop_job` | Pipe names and Jobs |
| `lifecycle.rs`: `runs_bin`, `create`, `run_agent`; `herdr.rs`: `normalize_path`, `is_under` | Lower-cased paths with backslashes |
| `lifecycle.rs`: `LiveGate::check` | `AutoRun` |
| `gate.rs`, `live_reads.rs` | Markers, pipe probe, `herdr.exe` |
| `agent.rs` | `X:\`, `.exe`, `;` |
| `installed.rs`: `real_ops` | No Mac stop, so `--stop-managed-server` does nothing |

Rules for the Mac version:

- **Socket path.** The default client socket is 97 bytes plus the username; a 7-letter name gives
  104 and the limit is 103. No Rust code checks this today. Put the API socket near the top of
  the data folder, check the longer client path, and refuse a home that is still too long. The
  client socket must keep the name the helper derives.
- **Identity.** Peer PID on *both* sockets, same user, exact program path and start time. The
  `status` answer is the client's own setting, so it proves nothing. `LOCAL_PEERPID` named the
  listening process in a small test on macOS 26.3; prove it on the real helper.
- **Start times** carry a unit per platform: microseconds since 1970 on Mac.
- **Leftover sockets.** A socket file does not mean a running server. Refused or missing means
  absent; any other error means doubt, and doubt refuses.
- **Detached start:** `setsid`. **Kill-on-close start:** `setpgid` instead, because the helper
  calls itself detached when it leads a session, and that check would refuse it.
- **Agent launch line.** Today it is `"path" args & exit`. In Mac shells `&` would put the agent
  in the background and close the shell. Use `exec '<path>' args`; refuse apostrophes and control
  characters. Test zsh, bash and fish. Other shells open plain, with a message.
- **Environment.** Set `PATH` from the login shell with a time limit. Set
  `HERDR_MACOS_SERVER_CONTEXT=user`, which the helper offers so a server isn't tied to the login
  session; check it by hand.
- **Moved or translocated apps.** Refuse to start a server from a disk image or translocated
  copy, as the updater already does. A server whose app was moved gets a clear message.
- **Test guard.** `run/guard.rs` protects `data_local` and `state`, but the Mac default is
  `~/.local/state`. Protect that, and the old app's Mac folders, before any more tests start
  servers.

### 2. Agents and related features

- `server/agent.rs` accepts only Windows drive paths and Windows program names.
- `flows/guard.rs` turns off conversation transfer, switching, driving and agent updates.
- `focus/mod.rs` never asks about agent updates on Mac (`agent_update_asks: cfg!(windows)`).
- `managed_cli.rs` gives panes the bundled `keitora` command on Windows only.
- `scratch.rs` knows no running process on Mac, so it can't protect another app's files.
- Apps opened from the Dock get a short `PATH`. The server must start with the login shell's.

Also Windows-shaped, so removing a `cfg` check isn't enough:

- `LIVE_CHILD_VARS` and `SYSTEM_VARS` list Windows names and leave out `HOME`.
- `hold_live`, the npm lookup, the update line and `UPDATE_PANE_SHELLS`.
- Most launcher tests, and the real backend's launch contract in `live_canary.rs`.
- `opener.rs` refuses "Open shell" on Mac when the run has its own home.
- Hooks and the `~/.local/bin/keitora` link: test an in-place update and a moved app.

### 3. Moving from the Tauri app

After an upgrade, the old app's herdr server keeps running with nothing managing it. It is a
separate server from the new app's, so its sessions would be orphaned, and the gate
(`server/gate.rs`) would block their worktrees.

**Decision: on the first start, shut the old server down and restart its sessions on the new
one.** The first-run code can't do this as it stands:

- Recovery reopens only sessions marked `live` in `sessions.json`. The importer copies only
  `resume.db` rows, so nothing would reopen, and "ended by the person" is lost.
- `first_run::at_start` runs before the one-app lock and before any server exists.
- Its marker is written even when a step fails, so a failed move is never retried.
- The live client may only run `status` and `pane list`, and drops each pane's conversation.

The move is a separate state machine with its own journal. It runs after the lock, with the new
server ready and recovery held back:

1. **Wait for the old app to be gone.** If it runs, ask the person to quit it. It watches for
   unexpected stops and may start its server again.
2. **Find the old server** on the old app's exact socket
   (`<Keitora home>/herdr/config/herdr/herdr.sock`). Require: peer PID on both sockets, same
   user, arguments exactly `server`, program named `herdr`. The path can't decide: the old app
   used the person's own herdr, which an upgrade can move. A server on any other socket is never
   touched. Any doubt: leave it alone and say why.
3. **Save** each pane's worktree, kind (shell or agent), conversation and "ended" flag, and a
   backup of the old data. Match panes through `keymap.json`; prefer the pane's live
   conversation over the stored one.
4. **Panes that match no worktree** can't be reopened. Show them and ask before going on.
5. **Check the new server** runs.
6. **Stop** the old one through its own stop call. Recheck PID and start time first. Never kill
   by PID after a timeout: report it and leave it.
7. **Confirm** the server *and each agent* ended, and the socket stays dead.
8. **Write** `live` and "ended" to `sessions.json`, then let recovery reopen them.

Each step is journaled, so a crash resumes at the right place. A failed resume during the move
stops and asks; it doesn't quietly start a new conversation. A plain shell comes back as a plain
shell. Step 6 uses a narrow migration client that allows `status`, `pane list` and
`server stop`, on that one socket only.

What is lost: an agent's turn in progress, and any command running in a plain shell.

Mac only: Windows keeps leaving the old server alone. Going back to the old app afterward may
reopen the same conversations; the release notes warn about it.

`first_run.rs` can already read the old Mac settings; it needs a test on real-shaped data.

### 4. Installer

- `create-dmg` looks for a leftover `/Volumes/Keitora`, but then ejects the *first* disk image
  on the machine. In our test it tried to eject an unrelated one; macOS refused because that
  disk was in use.
- Replace it with our own `hdiutil` step that mounts at a private path and ejects only the disk
  it mounted.
- Check that the bundled files are complete, and refuse a release without the helper. Today
  `--sidecar-dir` is optional.
- The wrong-disk bug hits people's Macs, not fresh CI machines, which have no `/Volumes/Keitora`.
- Our step must redo: volume name, Applications link, icon, signing the DMG and its file name.
- Build for macOS 12.0. Today the program says 11.0 and Info.plist says 12.0.
- The updater checks that files exist, not that they can run. Check executable permissions in
  the bundler and the updater, and add the helper to the updater's required files.

### 5. Small gaps in the app

- `local_time.rs` uses UTC on Mac.
- `proc_stats.rs` reports no CPU, uptime or memory on Mac, so the status area lacks them.
- **Copy and paste:** the terminal ignores Cmd keys, and the Edit menu isn't connected to it.
  Cmd+C must never send an interrupt.
- **Dropped files:** `file_drop.rs` quotes for Windows. On Mac, `$`, backticks and other symbols
  reach the shell. Quote for POSIX shells.
- **Menu:** no "About Keitora".
- **Fonts:** fallbacks are Windows fonts. Add Mac ones; check emoji and Chinese, Japanese and
  Korean text.
- **Paths:** `identity.rs` and `activity/mod.rs` compare case on Mac; use `FOLD_CASE`.
- **Not gaps:** `relaunch.rs` and `post_close` differ on Mac on purpose. Test the update
  relaunch, and quitting with live sessions.
- Check by hand: menus, shortcuts, copy and paste, typing in other languages, Dock badge,
  notifications, full screen, dark mode, reduced motion, several displays, screen capture
  permission, sleep and wake.

### 6. Tests and tools

- The failing test is
  `real_projects_open_a_shell_in_any_worktree_and_run_nothing_else`: it finds the `keitora`
  command installed on the machine and sees an extra `KEITORA_BIN`. `keitora_on_path` reads the
  login shell's `PATH`, even for a test home. The test must not read the real machine.
- `keitora-test-home` hard-codes `.exe` names.
- `test-home.ps1` and `bundle.ps1` need PowerShell. Add a way that works on a plain Mac.
- The server tests and fixtures need Mac versions.
- `keitora-harness` private-server runs and `session-smoke` are Windows-only.

- At least 95 safety tests (lifecycle, live agents, isolation) aren't compiled on Mac, so they
  look absent, not skipped. Each Windows-only test module needs a Mac twin or a written reason.
- Fixing `keitora_on_path` alone isn't enough: `real_pane_vars` and `SpawnEnv::path` also
  differ on Mac.
- `plans/0107-gpui-macos-linux/smoke.md` uses old names. Copy its useful checks into a new
  checklist for this work.

### 7. Releases and updates

- `release.yml` needs Mac jobs: build the helper, bundle, sign, notarize, verify, publish. The
  v0.5.2 workflow has the signing steps to reuse.
- `publish` expects exactly two files. It should need all five: the Windows installer and its
  signature, the DMG, and `Keitora.app.tar.gz` and its signature.
- The release environment still has settings with the names the old Mac job used. Their values
  are untested.
- Remove "macOS releases are paused" from the README, CONTRIBUTING, packaging docs and ADR 0002.
- The two-file rule is also in `tests/tauri_updater.rs`, `scripts/release-version.lib.ts` and
  its tests, `release_check.rs`, `scripts/release.ts` and `.claude/commands/release.md`.
- **Holding releases:** make the Mac job a hard requirement of `publish`. After that, a
  Windows-only release can't publish. Until this merges, nothing stops one: a `v*` tag publishes.
- A Windows-only release shows v0.5.2 Mac users an update error, not "up to date".
- Passing the helper between CI jobs may drop its executable permission: pack it in a tar file.
- Keep the v0.5.2 steps that import the certificate and write the notary key. `APPLE_SIGNING_IDENTITY`
  comes from `MACOS_SIGNING_SHA1`; `APPLE_API_KEY_PATH` is a file made from `APPLE_API_KEY_P8`.
- Notarization runs twice in a row (app, then DMG); set time limits.
- Pull requests build the Mac app unsigned and check its layout, with a throwaway updater key so
  the update file is made too. `release-check.yml` gains a Mac build.
- `mac.rs` accepts any signer with the right bundle id; require Apple's chain and our team.
- `tauri_updater.rs` uses fake files: it doesn't prove that v0.5.2 can unpack and start the new app.

## Design

- **Keep one server lifecycle.** `ServerOps` already hides the operating system. Add a Mac
  version of it, and move the remaining Windows rules (pipe, shell, paths, markers) behind small
  platform modules. Do not copy `lifecycle.rs`.
- **Rename ideas, not behavior.** "Pipe" becomes "endpoint" in shared code: a pipe on Windows, a
  socket on Mac. Windows behavior must not change.
- **Socket length.** Mac allows 103 bytes. Use a short fallback inside the home, and refuse a
  longer path with a clear message.
- **Tests.** Shared rules run on every system. Mac-only code gets real process and socket tests
  in temporary folders. No test touches the user's home or servers.
- **Unix where it is free.** Code may be written for Unix, but only Mac is promised.

## Order of work

Grouped into phases. Each step checks and tests only the crates it touched. The full workspace
tests and clippy run once at the end of each phase.

| Phase | Steps |
|---|---|
| **A. Safe base** | Test guard; failing test; `.exe` names; Mac launch script; Mac CI build; unsigned installer with our own DMG step |
| **B. Terminals** | Platform modules; Mac server ops; sockets and identity; shells; stop, adopt, recover; Mac test twins |
| **C. Agents** | Launch line; vetting; environment; bundled command; hooks; transfer, switch, drive, updates |
| **D. Upgrade and app** | Move from the old app; copy and paste; quoting; menu; fonts; stats; time |
| **E. Releases** | Helper job; signing; notarization; publish; docs; checklist |

A's installer work comes early so packaging problems show up soon. The signed trial needs the
release secrets, which only tag runs can use, so it waits for the person.

## Done when

- [ ] From a signed, notarized DMG on a Mac without developer tools: install, open, no warning
      beyond the normal download prompt.
- [ ] A shell opens in every worktree with the user's shell and `PATH`.
- [ ] Claude, Codex and Antigravity launch, report status and resume.
- [ ] Quit and reopen: the same panes come back on the same server.
- [ ] Killing the server: it recovers and resumes.
- [ ] Another herdr server on the machine is never touched.
- [ ] v0.5.2 updates to the new version; settings carry over; old sessions restart on the new
      server, and no old process is left behind.
- [ ] The new version updates to a later one, and the helper survives.
- [ ] Every Windows-only test module has a Mac twin or a written reason; all tests pass on both.
- [ ] Cmd+C, Cmd+V, image paste and dropping a file with `$` in its name work.
- [ ] VoiceOver, typing in other languages, and Option keys are checked by hand.
- [ ] The hands-on checklist is filled in.

## Risks

- **Killing or adopting the wrong process.** Highest risk. Match path, start time and socket.
- **Breaking Windows** while sharing code. Windows CI must pass on every stage.
- **An update that loses sessions.** Save before stopping, and start the new server first.
  Test on a throwaway home with a copy of real data.
- **The helper may have Mac bugs.** Fixing them means a change in its own repository and a new
  pin.
- **Signing settings may be out of date.** Try them in a build that isn't published, early.

## Decisions

1. **Intel Macs:** not supported for now.
2. **Old sessions:** shut down and restarted (section 3).
3. **Releases:** all held until Mac works.

## Size

Large: new operating system code, many crates and the release process. Suggested: every stage.
