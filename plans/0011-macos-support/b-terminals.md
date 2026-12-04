# Phase B: the Mac terminal server

## 1. What this phase delivers

On an Apple silicon Mac, the app starts its own terminal server, opens a plain shell in any
worktree, finds the same server again after a restart, recovers after a crash, and stops it
for an update. Nothing else on the machine is touched.

"Helper" below means the bundled `keitora-herdr`. "Server" means the helper running `server`.

**Before you start.** Phase A's test guard must be merged. It must protect `~/.local/state` and
the old app's folders. If it is not there, stop: no test here may start a server without it.

**Not in this phase.** Section 12 gives the exact boundary.

- Phase C: the agent launch line, agent vetting, the agent `PATH`, the bundled command, hooks,
  transfer, switch, drive, agent updates, and update panes.
- Phase D: finding, stopping or moving sessions from the old app's server.

**Rules for the work.** Windows behavior must not change. Do not copy `lifecycle.rs`. Any doubt
refuses. Put no plan, task, phase or step number in code, comments or commit messages. Use
only the placeholder names in `AGENTS.md`.

### Never do these

- Never run a helper from `/Applications`, or any test on a real home.
- Never read, connect to, or list `~/.keitora`, `~/.herdr` or `~/.local/state` in a test.
- Never kill by name. Never send a signal to a process group.
- Never delete a socket file. The helper removes its own leftover ones.
- Never call the helper's `live-handoff`, `update` or `session` commands.

## 2. Facts, and how sure we are

### Measured on macOS 26.3 with small throwaway programs

| Question | Answer | What it means |
|---|---|---|
| Connect, nobody listens | `ECONNREFUSED` | Usually a leftover file |
| Connect, listener is **busy with a full queue** | Also `ECONNREFUSED` | **Refused does not prove absent** |
| Connect, no file | `ENOENT` | Absent |
| Connect, a plain file is there | `ENOTSOCK` | Doubt |
| `LOCAL_PEERPID` on a connected socket | The listener's PID | Usable |
| `LOCAL_PEERPID` after the server died | `ENOTCONN` | Read fails, so refuse |
| `proc_pidpath`, app folder renamed | The **new** path | A moved app can still match |
| `proc_pidpath`, program file deleted | Returns 0, though it still runs | **"No path" is not "gone"** |
| `proc_pidinfo` on a zombie | Returns 0 | Looks gone |
| `bind`, path of 103 bytes / 104 bytes | Works / refused by the tool used | Limit is 103 |

The renamed and deleted cases were tested with a copied program, not the helper. Step 8 repeats
every row with the real helper.

### Read in the pinned helper's source

| Fact | Where (under the helper's `src/`) |
|---|---|
| No marker files on Unix | `ipc.rs`, `bind_local_listener` |
| Removes a socket after refused, missing or timed out | `ipc.rs`, `prepare_socket_path` |
| Sockets get mode `0600`, set **after** binding | `ipc.rs`, `restrict_socket_permissions` |
| Client socket is always `<stem>-client.sock` beside the API socket | `server/socket_paths.rs` |
| A **third** path: `<api socket>.agent` (a link for SSH agents) | `platform/ssh_agent.rs` |
| API socket opens first; the client socket opens later | `server/headless/bootstrap.rs` |
| "Detached" means `getsid(0) == getpid()` | `platform/mod.rs` |
| `HERDR_MACOS_SERVER_CONTEXT=user` is read once, then removed; failure only warns | `platform/macos/bootstrap.rs` |
| `status` prints its own setting as `socket` | `cli/status.rs`, `server_status_json` |
| `server stop` waits up to **15 s** for both sockets to close | `session.rs` |
| SIGHUP is ignored; SIGTERM and SIGINT stop it | `platform/unix_common.rs` |
| Every pane runs in **its own session** (`setsid`) | `vendor/portable-pty/src/unix.rs` |
| Panes start `[terminal] default_shell` as a login shell in `auto` mode on Mac | `pane.rs` |
| A bad shell path makes the pane fail; there is no fallback | `pane.rs`, `resolve_shell_for_login_mode` |
| The helper puts its own folder first on each pane's `PATH` | `integration/env.rs` |
| Live handoff would change the server's PID; Keitora never asks for it | `server/headless/lifecycle.rs` |

Do not edit that source. A helper bug means a change in its own repository and a new pin.

## 3. Decisions

1. **One lifecycle, two sets of rules.** Pure rules (paths, shells, names) sit behind
   `PlatformRules`. Operating system calls stay behind `ServerOps`.
2. **Where the sockets go.** Mac: `<server home>/k.sock` and `<server home>/k-client.sock`. The
   server home is already near the top of the data folder. With a 7-letter username the client
   path is 79 bytes. A home that is still too long is refused. There is no fallback in `/tmp`:
   other users can write there. Windows sockets do not move.
3. **Identity.** Peer PID and user on *both* sockets, plus the process's user, start time and
   program path. `status` is a health check only.
4. **Start record.** Mac writes `<server home>/server-start.json` right after a spawn. It closes
   the "refused but alive" hole. It can only cause a refusal. It never permits an adopt or kill.
5. **Start times.** Mac uses microseconds since 1970. Windows keeps FILETIME. A number from one
   system is never read on the other.
6. **Leftover sockets.** Keitora deletes none on Mac.
7. **Detached.** `setsid`, plus a thread that reaps the child.
8. **Kill-on-close.** `setpgid`, plus a small watcher process. It is for tests and the harness.
9. **Shell.** The account's login shell, then `SHELL`, then `/bin/zsh`. First usable one wins.
10. **`PATH`.** Asked from that shell once, off the main thread, with a 3 s limit.
11. **Other systems.** Code may be plain Unix where that is free. Linux still refuses to start a
    server.
12. **Moved or replaced apps.** A rename still matches, because the system reports the new path.
    A deleted or replaced program has no readable path, so it is refused with a clear message.
13. **Harness.** `IsolationOs`, `RealOs` (Windows) and the private-server harness stay Windows
    only. They are not renamed.

## 4. Safety: every condition for adopt, call, stop and kill

This section is the contract. Put each numbered line in a test.

### 4.1 Words

- **Facts** of a PID: alive or not, program path, start time, user.
- **Absent, Present, Doubt:** the three answers of an endpoint probe.
- **Ours:** all the checks in 4.3 pass.

### 4.2 Probe one socket (Mac)

Open a socket with `O_NONBLOCK` and `FD_CLOEXEC`, then `connect`. Send no bytes. Then:

| Result | Answer |
|---|---|
| Connected | Present |
| `ENOENT`, and `lstat` of the path also says missing | Absent |
| `ENOENT`, but `lstat` finds something (a dangling link) | Doubt |
| `ECONNREFUSED` five times, 100 ms apart, and `lstat` says it is a socket owned by this user | Absent |
| `ECONNREFUSED` on anything else (a link, another user's file) | Doubt |
| `EINPROGRESS`, `EAGAIN` or `EINTR` | Wait with `poll` up to 1 s, then read `SO_ERROR`; a timeout is Doubt |
| Anything else (`EACCES`, `ENOTSOCK`, `ENAMETOOLONG`, ...) | Doubt, with the error number |

**The home is empty** only if both sockets are Absent **and** the start record is clear:

- no record file: clear;
- record's process is gone, or has another start time: clear;
- record names a live process with that start time: **not clear**;
- record unreadable, malformed, not a plain file, or its process unreadable: **not clear**.

Not clear means refuse with `NotOurs`. Give the PID and say it may still be running.
A home that is not empty goes to adopt. It is never "started over".

### 4.3 Ours (adopt, and before every call)

All must hold, in this order. The first failure refuses. Nothing is ended.

1. The server home and the folder holding the sockets are real folders, owned by this user, and
   not writable by group or others. No link at either socket path.
2. Both sockets connect.
3. `LOCAL_PEERPID` reads on both and is above 1.
4. Both PIDs are the same.
5. `getpeereid` on both gives this process's effective user.
6. The process is alive and not a zombie. Its real and effective user are this user.
7. Its program path, from `proc_pidpath`, equals the bundled helper's path byte for byte. The
   helper's path comes from opening it and asking `fcntl(F_GETPATH)`, so both are spelled by
   the kernel.
8. Its start time is not 0. If a start time is already held, it is the same one.
9. If a start record exists, its PID and start time match. A clear record (4.2) is ignored.
10. Read the API socket's peer PID and the facts again. Nothing changed.

An adopt also needs `ServerLife::Detached` and a `status` answer: running, and `socket` equal to
our API socket. This is a health check. It proves nothing about who answered.

`ServerLife::KillOnClose` never adopts. Anything but an empty home gives `AlreadyRunning`.

### 4.4 Start

1. The home is empty (4.2).
2. The helper is a plain file that this user can execute, with a path `F_GETPATH` can read.
3. The app is not running from a disk image or a translocated copy.
4. Every socket path, including `<api>.agent`, is at most 103 bytes.
5. The folders in 4.3 line 1 are made with mode `0700`, then checked.

After the spawn, read the child's facts and write the start record (to a temporary file beside it,
then rename). Wait until 4.3 passes with the PID of *this child*. If a socket answers with another
PID, that is `NotOurs`. A leftover file is refused or answers with another PID, so it can never
look ready.

If the start fails, end only this child (4.6). Remove the record only once the child is gone.

### 4.5 Stop

1. Run 4.3 with the PID and start time held. If nothing is held (`stop_found`), run adopt.
2. Only then send `server stop` to that API socket. Allow 16 s on Mac; the helper needs up to 15.
3. Wait up to 5 s for that process to end. **Ended** means gone, a zombie, or the PID now has
   another start time. An unreadable program path is *not* ended.
4. If it still runs, go to 4.6.
5. Report "stopped" only when the process ended. Then remove the start record.

If line 1 refuses, send nothing and kill nothing. If line 1 finds it gone, that is success.
A server with an unreadable path must give `NotOurs`, never "already ended".

### 4.6 Kill

A kill is allowed in only these cases:

| Case | Allowed target |
|---|---|
| This call's start failed | The child this call spawned |
| A kill-on-close server ends | That child, and its recorded descendants |
| A detached stop timed out | The process that passed 4.3 earlier **in the same stop** |

The sockets may already be closed at that point, so they are not checked again. These are, right
before the signal, in this order:

1. The PID is above 1, is not this process, and is not this process's parent.
2. Watch the PID with `kqueue` and `NOTE_EXIT`. An error means no kill.
3. Read the facts: alive, this user, the helper's path, the held start time.
4. Ask `kqueue` with a zero timeout. An exit event means no kill.
5. `kill(pid, SIGKILL)` on that one PID. Never a negative PID.

There is no process handle on a Mac, so a tiny gap stays between 4 and 5. The PID would have to
end and be reused inside it. Lines 2 to 4 make that gap as small as the system allows.

For a recorded descendant, line 3 checks the user and recorded start time, not the program path.
The watcher (section 7) does lines 2, 4 and 5 only. Its watch began before the helper ran, so the
PID can't have been reused without an exit event.

Failure of any line gives an error. The server is left alone and the message names its PID.

### 4.7 Never

Never adopt, stop or kill: a server on any other socket; one run by another user; a stock herdr;
one found only by name, by `status`, by a PID in a file, or by a socket file existing.

## 5. New modules

All are under `crates/keitora-live/src/`.

| File | Built on | Holds |
|---|---|---|
| `server/platform/mod.rs` | all | `PlatformRules`, `OwnershipProof`, `current()` |
| `server/platform/windows_rules.rs` | all | `WindowsRules`: today's code, moved |
| `server/platform/mac_rules.rs` | all | `MacRules`: pure text rules |
| `server/mac/mod.rs` | Mac | `MacServerOps` |
| `server/mac/process.rs` | Mac | facts, kernel path, descendants, kill, exit wait |
| `server/mac/socket.rs` | Mac | probe, peer, folder checks |
| `server/mac/spawn.rs` | Mac | detached, kill-on-close, watcher, reaper |
| `server/start_record.rs` | all | the start record and its pure judge |
| `login_env.rs` | all; probe on Mac | login shell, `LoginPath` |

Rules build everywhere so Windows CI also tests them. Make them `pub`, or unused-code warnings
fail the build. "Mac" is `#[cfg(target_os = "macos")]`. Put tests at the end of each file: the
`choke_points` test in `server/mod.rs` scans everything before the first test module.
`login_env.rs` sits outside `server/` because it builds a command. That test allows only three
such places in `server/`, and this phase adds none.

Add `libc = "0.2"` to `keitora-live` under `[target.'cfg(target_os = "macos")'.dependencies]`. It
is already in `Cargo.lock`. All the calls needed are in version 0.2.186: `proc_pidpath`,
`proc_pidinfo`, `proc_bsdinfo`, `proc_listchildpids`, `kevent`, `waitid`, `getpeereid`,
`LOCAL_PEERPID`, `getpwuid_r`. `F_GETPATH` is there too.

### 5.1 Types

```rust
pub struct Peer { pub pid: u32, pub uid: Option<u32> }   // uid: None on Windows
pub struct ProcessId { pub pid: u32, pub start_time: u64 }
pub enum OwnershipProof { Markers, SocketPeers }

pub trait PlatformRules: Send + Sync {
    fn proof(&self) -> OwnershipProof;
    fn endpoint(&self, socket: &Path) -> Result<String, String>;
    fn same_endpoint(&self, a: &str, b: &str) -> bool;
    fn check_endpoints(&self, api: &Path, client: &Path) -> Result<(), String>;
    fn default_api_socket(&self, home: &Path) -> PathBuf;
    fn is_home(&self, p: &Path) -> bool;
    fn is_lane(&self, p: &Path) -> bool;
    fn same_path(&self, a: &str, b: &str) -> bool;    // grants something: exact
    fn same_image(&self, a: &str, b: &str) -> bool;
    fn profile_vars(&self) -> &'static [&'static str];
    fn shell(&self, vars: &[(OsString, OsString)]) -> Result<PathBuf, String>;
    fn server_config(&self, shell: &Path) -> String;
    fn stop_deadline(&self) -> Duration;
    fn stop_wait(&self) -> Duration;
}
```

| Rule | Windows (as today) | Mac |
|---|---|---|
| `proof` | `Markers` | `SocketPeers` |
| `endpoint` | `pipe_name` | the socket path; must be UTF-8, no NUL |
| `same_endpoint` | `same_pipe` | `keitora_tasks::path_key::same_path` |
| `check_endpoints` | pipe name at most `PIPE_MAX` | API, client and `<api>.agent` at most 103 bytes; client named as `client_socket_for` gives |
| `default_api_socket` | `<home>\config\keitora-herdr\herdr.sock` | `<home>/k.sock` |
| `is_home`, `is_lane` | drive path; `is_plain_drive_dir` | absolute, UTF-8, no `.` or `..` part, no control character |
| `same_path` | `normalize_path` equality | equal bytes, trailing `/` aside |
| `same_image` | `normalize_path` equality | equal bytes; never true for empty text |
| `profile_vars` | `USERPROFILE` | `HOME` |
| `shell` | `SystemRoot\System32\cmd.exe` | `SHELL` from `vars`, checked (section 8) |
| `server_config` | today's text exactly | adds `shell_mode = "login"` |
| stop times | 3 s and 3 s | 16 s and 5 s |

**Two kinds of path comparison.** One that *grants* (this is a lane, this pane is ours) uses
`same_path`: exact. One that *refuses* (too close to a live home) uses `overlaps`, which must
also ignore case. Wrongly refusing is safe. Wrongly granting is not.

Do not change `normalize_path` or `is_under` in `server/herdr.rs`. The harness needs them.

### 5.2 `ServerOps` changes (`server/ops.rs`)

| Today | Becomes |
|---|---|
| `pipe_probe(&str) -> PipeProbe` | `endpoint_probe(&str) -> EndpointProbe` |
| `pipe_server_pid(&str) -> Option<u32>` | `endpoint_peer(&str) -> Option<Peer>` |
| `process(pid)` | same; `ProcessFacts` gains `uid: Option<u32>` |
| `spawn_in_job` | `spawn_kill_on_close`, same arguments |
| `spawn_detached` | same |
| `kill(pid, image)` | `kill(ProcessId, image)` |
| `exit_waiter(pid)` | `exit_waiter(ProcessId)` |
| none | `kernel_path(&Path) -> io::Result<PathBuf>`; default returns the path unchanged |
| none | `private_dir(&Path) -> io::Result<()>`; default is `create_dir_all` |
| none | `check_private(&Path, sockets: &[&Path]) -> Result<(), String>`; default `Ok` |
| none | `replace_file(&Path, text)`: write beside, rename; default is `write_file` |

Windows `kill` and `exit_waiter` ignore the start time, as today. Rename `PipeProbe` to
`EndpointProbe`, and keep `pub type PipeProbe = EndpointProbe` so the harness is unchanged. Keep
`IsolationOs` as it is. `RealServerOps` remains the public name on both systems: re-export
`MacServerOps as RealServerOps` from `lifecycle.rs` on Mac.

**Adding `uid` to `ProcessFacts` breaks every struct literal.** Set `uid: None` in: `win.rs`,
`live_fakes.rs`, `gate_tests.rs`, `lifecycle/tests.rs`, and the harness's `isolated/tests.rs`.
Let the compiler find the rest.

### 5.3 What `MacServerOps::process` returns

Read `proc_pidinfo(PROC_PIDTBSDINFO)`, then `proc_pidpath`, then the info again.

| Finding | Returns |
|---|---|
| Info reads both times, same start time, path reads | alive, path, start, user |
| Same, but the path can't be read | alive, **empty path**, start, user |
| `pbi_status` is `SZOMB` | `None` |
| Info fails and `kill(pid, 0)` says `ESRCH` | `None` |
| Info fails and `waitid(P_PID, WEXITED, WNOHANG, WNOWAIT)` says it is our exited child | `None` |
| Info fails, anything else | alive, empty path, start 0, no user |
| Start time changed between reads | try once more, then the row above |

`None` means gone, and nothing else. A zombie also fails `proc_pidinfo`, and `kill(pid, 0)`
succeeds on it, so the `waitid` row is needed. Start time is
`pbi_start_tvsec * 1_000_000 + pbi_start_tvusec`. User is `pbi_uid` when `pbi_ruid` agrees, else
`None`.

## 6. Every function to change

### `server/lifecycle.rs`

| Item | Change |
|---|---|
| `server_config` | Moves to the rules. Windows text must stay byte for byte |
| `PIPE_MAX`, `AGENT_*` uses | `PIPE_MAX` moves to the Windows rules; agent items untouched |
| `overlaps` | On Mac also compare lower-cased text, both as written and by `path_key::disk_key` |
| `LiveShellSpec` | Add `login_path: Option<LoginPath>`; `None` at every existing use |
| `ServerHome` | Add `rules: &'static dyn PlatformRules` and `login_path`; rename `cmd_exe` to `shell` |
| `live_shell` | Lanes by `is_lane`; home by `profile_vars`; `update_home` is `None` on Mac |
| `to_stop` | Needs no `SHELL`: use `/bin/zsh` when missing on Mac |
| `assemble` | Home, shell, endpoints and lengths by rules; add each `profile_vars` home's `.keitora` and `.herdr` to the refused folders; Mac sets `SHELL` on the child |
| `server_command` | Mac: set `PATH` from `login_path`; current folder is the server home; for Detached only, `HERDR_MACOS_SERVER_CONTEXT=user`. Set these on the built command, after `server_command` in `rules.rs`, since its allowlist refuses other `HERDR_*` names |
| `started_log_line` | Takes the home path. Today it guesses with `ancestors().nth(3)`, wrong for `k.sock`. Same Windows line |
| `Started::start_time` | Comment only: the unit is the system's |
| `ensure` | Uses `ProcessId` |
| `spawn_and_verify` | Split out `home_state()`: Empty, Answers, or Doubt |
| `end_started`, `still_ours` | Use `ProcessId`; `same_image` against the kernel path |
| `runs_bin` | `same_image`; never true for an empty path |
| `prepare` | Markers deleted only for `Markers`; Mac uses `private_dir` and `check_private` |
| `wait_markers` | Becomes `wait_ready`: markers on Windows, peers of this child on Mac |
| `verify_start`, `verify_detached` | Write the start record first (Mac), then `wait_ready` |
| `adopt` | `Markers`: as today. `SocketPeers`: section 4.3 |
| `check_detached`, `check_ours` | Same split, with one shared helper `check_peers` |
| `stop_found` | Uses `home_state()`; Doubt is an error, never "nothing ran" |
| `stop_detached` | Uses `ended()` (4.5) and the rules' times. On Windows `ended()` is exactly `!still_ours` |
| `stop_job` | Also used on Mac; wording "Job" in messages becomes "group" on Mac only |
| `create` | `same_path` for the allowed check; `server_path` through `LoginPath` on Mac |
| `run_agent` | First line on Mac: refuse "agents can't be started on this Mac yet" |
| `stop`, `last_stop`, pane calls | No change |
| `exit_signal` | Passes `ProcessId` |
| `mod real` | `RealServerOps` keeps its behavior under the new names |
| `LiveGate::check` | Skip `autorun_clear` when `reads.has_autorun()` is false |

`PlatformRules` has no test constructor in shipping code. Inside `#[cfg(test)]`, add
`assemble_with(rules, ...)` so pure home tests can run with either rule set on any system.

### Other files

| File and item | Change |
|---|---|
| `server/paths.rs` `ServerPaths::new` | Default socket by the rules |
| `server/paths.rs` `pipes` | Becomes `endpoints`; tests follow |
| `isolation/rules.rs` `SocketPaths::pipes` | Keep for the harness; add `endpoints(rules)` |
| `isolation/rules.rs` `is_herdr_image` | Windows as is; add `is_stock_herdr_image(image, rules)`: last part exactly `herdr` on Mac |
| `isolation/mod.rs` | `EndpointProbe`, `uid`; export the Mac `RealLiveReads` |
| `isolation/live_reads.rs` | Windows body stays; add `isolation/mac_reads.rs` |
| `server/herdr.rs` `keitora_home` | On Unix, fall back to `HOME` after `USERPROFILE` |
| `server/herdr.rs` `DiscoveryInputs::from_process` | Same fallback for `releases_root` |
| `server/owned.rs` `OwnedPanes::check` | The scratch root check grants, so exact on Mac |
| `server/gate.rs`, `server/live_fakes.rs` | Section 10 |
| `server/installed.rs` `real_ops` | `Some` on Windows and Mac |
| `server/scratch.rs` | Section 11 |
| `host.rs` `home_host` | One body for Windows and Mac; Linux keeps the error |
| `app/src/boot.rs` | Call `managed_stop::check_managed_location` before `home_host`; make it `pub(crate)` |
| `core/src/herdr_bundle.rs` | Add `runnable(&Path) -> Result<(), String>`: plain file, and on Unix executable. Call it in `home_host`, **not** in discovery or stop |
| `core/src/run/*` | No change of layout. The frozen paths stay; only sockets move, on Mac |

`home_host` must still work without a lane's agent. On Mac pass `update_home: None` and
`cli_dir: None`; Phase C fills them in.

**Stop and `runnable`.** `--stop-managed-server` must find a server even if the program file lost
its executable bit. If the file is gone, `kernel_path` fails, so a running server is reported as
not stopped (exit 1). If the home is empty, the answer stays "nothing to stop" (exit 0).
`installed_server` today returns exit 0 when no bundled helper exists. On Mac, probe first: exit 1
if the home is not empty.

## 7. Starting and watching processes (`server/mac/spawn.rs`)

### Both kinds

Log files as on Windows (`server-stdout.log`, `server-stderr.log`); stdin is null. In `pre_exec`,
use only async-signal-safe calls: no allocation, no locks, no Rust I/O. Set `FD_CLOEXEC` on every
descriptor from 3 up. This keeps the app's lock and GPU handles out of the server.

### Detached

`setsid()` in `pre_exec`. Then start a thread named `keitora-server-reap` that owns the `Child` and
calls `wait()`. Keep the child in a shared slot so `kill` and the reaper can't race: the reaper uses
`waitid(..., WEXITED | WNOWAIT)`, takes the slot's lock, then reaps. If the thread can't start,
kill and reap the child and return an error. The app may quit while the server runs; `launchd`
then reaps it.

### Kill-on-close

`setpgid(0, 0)`, never `setsid`: a session leader calls itself detached, and `verify_status`
refuses that in this mode.

The watcher handles a launcher that crashes. It is made in `pre_exec`, not from a new program:

1. Before the spawn, the launcher saves its own PID.
2. The child makes a pipe and forks twice. The middle process exits; the child waits for it.
3. The watcher (the grandchild) calls `setsid`, closes every descriptor but its pipe end, opens
   `kqueue`, and watches the launcher and the child with `NOTE_EXIT`.
4. It writes one byte. The child reads it, then runs the helper. No byte means the spawn fails.
   So the server never runs unwatched.
5. If the child ends first, the watcher exits. If the launcher ends first, it asks `kqueue` once
   more with a zero timeout. Only if the child has no exit event does it `kill(child, SIGKILL)`.
6. If the launcher is already gone when the watch is added (`ESRCH`), treat it as "ended first".

Closing the descriptors matters: the standard library's `spawn` waits on a pipe the watcher would
otherwise keep open.

`MacGroup` implements `ServerProcess`:

| Method | Mac meaning |
|---|---|
| `pid`, `try_wait`, `wait_exit` | The child |
| `exit_waiter` | Exit wait below, with the exit code from the reaped child |
| `job_pids` | The child while it runs, plus recorded descendants still alive with the same start time |
| `terminate_job` | Record descendants, kill the child (4.6), then each descendant |
| `cpu` | An "unsupported" error; only the Windows harness uses it |
| `Drop` | `terminate_job`, then reap |

**Why record descendants.** Panes have their own sessions, so ending a process group would miss
them. Walk `proc_listchildpids` from the child *before* killing it, at most 4,096 processes. Keep
PID, start time and parent. Record again at each `job_pids`. Before killing a descendant, check user
and start time. A program that left the tree before the walk can survive. Say so in the doc
comment. A watcher kill relies on the terminal closing (SIGHUP) to end panes. So this mode is never
the app's default.

### Waiting for an exit

Make a `kqueue`, add `EVFILT_PROC` with `NOTE_EXIT` for the PID, **then** read the facts and
compare the start time. A mismatch or gone process is an error. The waiter blocks in `kevent`, and
retries on `EINTR`. It returns `None` for the code of an adopted server, since only a parent can
read it. Close the queue on drop.

## 8. Shell, `PATH` and environment

`login_env.rs`:

- `login_shell(account, shell_var, usable)` is pure. It returns the first usable of: the account's
  shell (`getpwuid_r`), `SHELL`, `/bin/zsh`. No usable one is an error.
- **Usable** means: UTF-8, absolute, no `.` or `..`, no control character, no `'`, an executable
  file, and not `false` or `nologin`.
- `shell_path(shell, limit, env)` runs `<shell> -l -i -c <script>` and reads `PATH` between two
  marks. Copy the mark idea from `login_path` in `keitora-tasks/src/config.rs`. Do **not** call
  that function: it has no time limit, reads the process environment, and shares our input.
- Give the probe: null stdin, its own session, and the Run settings' variables less `HERDR_*` and
  `KEITORA_*`. Read at most 1 MiB. At 3 s, kill the child, which we own and have not reaped. Never
  wait for output after that: a background program may hold the pipe open. Leave the reader thread.
- `LoginPath` is like `CliDir`: a closure run once, result kept. Build order: probed entries, then
  the app's own `PATH`, without empty, relative or repeated entries. If the probe fails, use
  `/opt/homebrew/bin:/usr/local/bin` after the app's `PATH` and log a warning without the value.

Who probes: only a run with `AgentDiscovery::Machine`. A Test home (`Only`) uses its own `PATH` and
`SHELL` and never asks the machine. `home_host` runs on the main thread, so it only *builds*
`LoginPath`; the session worker's `ensure` is the first to call it.

`home_host` puts the chosen shell into its `vars` as `SHELL`. Changing `vars` alone does not reach
the server, which inherits the app's environment, so `assemble` must also call `env.set_var`.
`HOME`, `USER`, `LANG` and the rest are inherited. `KEITORA_*`, `GIT_*` and `HERDR_*` are dropped,
as today. `KEITORA_PANE_ENV` behaves the same: the helper supports it on Unix.

An adopted server keeps the `PATH` it started with. A new shell's startup files may reorder
`PATH`. Both are fine for plain shells.

## 9. Recover, moved apps and the installer's stop

**Recover.** `sessions/recovery.rs` needs no change. It gets an exit from `exit_signal`, then calls
`ensure`. A killed server leaves socket files. They are Absent by 4.2 and the record is clear once
the process is gone, so `ensure` starts a new one. Each retry makes every check again.

**Messages** (exact text, so tests can match):

| Case | Message |
|---|---|
| Program path unreadable | `the terminal server's program was moved, replaced or deleted; quit its sessions, then end process <pid>` |
| Other program path | `<pid> runs <path>, not the bundled build` (as today) |
| Record not clear | `a terminal server (process <pid>) may still be running but doesn't answer` |
| Too long | `the terminal server's socket path is <n> bytes; macOS allows 103: use a shorter data folder` |
| Unsafe folder | `<folder> must be yours alone (chmod 700)` |

The app must show these, not retry silently. `host_error` already turns `NotOurs` and `Refused`
into refusals; no change there.

**Moved and reopened.** Moving `Keitora.app` while its server runs renames the program, so the path
the system reports changes too. Adopting it from the new place then passes. This is right: it is
the same program file. A *copy* elsewhere has another path and is refused.

**Update.** `HomeServer::stop_for_update` already stops the server before the app is replaced. Keep
that order. If the stop fails, the update must not go on.

## 10. The gate (`LiveGate`) on Mac

It keeps a lane closed while the **old app's** server may have a pane there. It only reads.

Add to `LiveReads`, with defaults that keep Windows as it is: `proof()` (`Markers`),
`has_autorun()` (`true`), `client_probe()`, `api_peer()` and `client_peer()` (`None`).

`old_herdr_is_down` for `SocketPeers`: both old sockets Absent. There is no start record, so a
refused socket gets the five tries of 4.2 **and** one more check. List this user's processes; if any
runs a program named `herdr` with arguments exactly `server`, the answer is not "down". Read
arguments with `sysctl KERN_PROCARGS2`; unreadable arguments count as a match. This can refuse for
someone's unrelated herdr when a leftover file exists. That is safe, and the message names the PID.
If both files are *missing*, no list is made: another home's herdr is never consulted.

`live_server` for `SocketPeers`: both connect, one PID, one user (ours), alive, start time read
twice and equal, program named exactly `herdr`. Then `status` and `pane list` as today, through the
read-only client. The path is not checked: the old app used the person's own herdr.

`autorun_clear` is not called on Mac. Login shells run the person's own startup files, as in any
terminal; that is wanted.

`RealLiveReads` on Mac uses `SocketPaths::live(keitora_home)`. Canonical paths use
`std::fs::canonicalize`. The overlap test ignores case, since it refuses.

## 11. `scratch.rs`

- `APP_IMAGE`: `keitora-app.exe` on Windows, `keitora-app` elsewhere. Update the test data with it.
- `OsProcesses::image_of` on Mac: the last part of the program path. `None` only when gone. Alive
  but unreadable gives `APP_IMAGE`, so the run stays protected.
- `sweep_targets_skipping` grants a close, so on Mac its keys use exact text. Same for `pane_under`
  and the root check in `sweep`. Add one function `grant_key(path)`: `normalize_path` on Windows,
  exact elsewhere. Tests that mix case or slashes become Windows-only, each with a Mac twin
  asserting that a different case does **not** match.
- `the_os_query_finds_this_process` now expects a name on Mac; Linux still `None`.

## 12. Boundary with the other phases

### Phase C gets

- `ServerHome::shell()`, `rules()`, `LoginPath` and an exact `PATH` for the server.
- A `create` with `agent: None` that works. `create` with an agent, and `run_agent`, refuse on Mac
  before any helper call.
- C owns `agent.rs`, `quoted`, `AGENT_EXIT_SUFFIX`, `pane_path_front`, `CliDir`, `update_home`,
  `managed_cli.rs`, `flows/**` and `sessions/launcher.rs`. B does not edit them, except the one
  refusal at the top of `run_agent`.
- C adds its launch line rule to `PlatformRules`. Until then `classify_call` keeps the Windows
  shape, and Mac never builds a `pane run`.

### Phase D gets

- `mac::socket::{probe, peer}`, `mac::process::{facts, args, exit_waiter}` and
  `gate::live_server`, all read-only, as `pub(crate)` unless D's code lives in another crate.
- `live_server` returns PID, start time, version and protocol on the old app's exact socket.
- B gives **no** way to stop or kill the old server. `MacServerOps::kill` checks the bundled
  helper's path, so it refuses a stock herdr by design. D writes its own narrow client.
- D may hold recovery back. B never starts recovery itself.
- Until D lands, an old server with panes in a worktree blocks that worktree, with the gate's text.

## 13. Steps

Every step compiles on Windows, Mac and Linux. After each, run the checks for the crates it
touched, and `cargo fmt --all --check`:

```sh
cargo clippy -p <crate> --all-targets --locked -- -D warnings
cargo test -p <crate> --locked
```

Adding `libc` changes `Cargo.lock`; run step 3's first check without `--locked`, then commit it.
If a shared trait changed, also run both lines for `keitora-fake-agents` and `keitora-harness`.
For a Windows check from a Mac, push the branch and wait for Windows CI. It must pass before the
next step begins.

**Step 1. Rules, no behavior change.** Crate: `keitora-live`.
Add `server/platform/`. Move the Windows rules. Route `paths.rs` and `lifecycle.rs` through them,
choosing Windows rules everywhere for now.
Tests, on every system: each row of 5.1 for both rule sets; lengths 102, 103, 104 for all three
socket paths, including a non-ASCII name counted in bytes; Windows config text equals a literal.
Existing Windows tests pass unedited.

**Step 2. New `ServerOps` shape.** Crates: `keitora-live`, `keitora-harness`,
`keitora-fake-agents`, `keitora-test-home`.
Make the 5.2 changes. Update `Bare`, `Fake`, `Counting` and `RealServerOps`; the three integration
files that name it; and `real_server.rs`, which calls `kill` and `pipe_probe` directly.
Tests: the Windows suite passes with renames only. `Bare` still refuses every optional call.

**Step 3. Mac process and socket calls.** Crate: `keitora-live`. Add `libc`,
`mac/process.rs`, `mac/socket.rs`. Nothing uses them yet.
Real tests in temporary folders, made short by using a folder under `/private/tmp`, mode `0700`:
- own facts: path, user, start time near now; the same twice;
- a child; the child as a zombie (`None`); after reaping (`None`); an unused PID;
- a copied program: path, after its folder is renamed, after its file is deleted (alive, empty);
- a socket: live (right peer and user), closed, missing, plain file, folder, dangling link;
- a listener with a full queue is refused: the probe alone says Absent. Keep this as a test that
  *documents the limit*, beside the start record test that catches it;
- a full queue drained within 300 ms gives Present;
- exit wait: before exit, after exit, wrong start time;
- kill refuses: PID 0, 1, self, parent, wrong path, wrong start time, already ended. Kill works on
  our own child.

Make child processes by running this test program again with one exact ignored test, as
`capture_probe` in `core/src/run/env.rs` does. Never run `<test program> server`: it would select
many tests.

**Step 4. Start record.** Crate: `keitora-live`. Add `start_record.rs`: read, judge, write, remove.
Tests on every system: no file, gone, reused PID, alive, unreadable, malformed, link, huge file (cap
4 KiB). The format is JSON with `version`, `pid` and `start_time`. An unknown version is not clear.

**Step 5. Mac spawn.** Crate: `keitora-live`. Add `mac/spawn.rs`.
Real tests: detached leads its own session, is reaped, and outlives the launcher process; its exit
is seen; kill-on-close does not lead a session; `terminate_job` ends a child and grandchild that
called `setsid`; a launcher ended with SIGKILL takes the server with it within 5 s; a server that
ends first makes the watcher exit; no inherited descriptor from 3 up; `spawn` returns at once.
Each test ends its own processes in a drop guard, even when it fails.

**Step 6. Shell and `PATH`.** Crate: `keitora-live`. Add `login_env.rs`.
Tests: the pure choice; a script shell in a temporary folder that prints a `PATH`, prints noise
around it, hangs, leaves a background child holding the pipe, prints 2 MiB, fails. The hang and the
background child both return inside 4 s. With zsh and bash, set `HOME` and `ZDOTDIR` to the temporary
folder so no real startup file runs. Fish runs only if it is installed, with
`XDG_CONFIG_HOME` in that folder.

**Step 7. Lifecycle on Mac.** Crates: `keitora-live`, `keitora-fake-agents`.
Wire `MacRules`, `SocketPeers` and `MacServerOps`. Do not open `home_host` yet.
Add a small program, `tools/keitora-fake-agents/src/bin/keitora-fake-herdr.rs`. It takes `server`,
`status server --json`, `server stop`, `pane list` and `workspace create`, and uses only
`HERDR_SOCKET_PATH`. Behavior switches come from a file beside it: slow start, only one socket, hang
on stop, ignore stop, wrong `status` socket, full queue. Copy it into a temporary folder for each
test.
Tests with fakes, in `lifecycle/mac_tests.rs`: every numbered line of section 4, one failing test
per line, each asserting **no helper call, no kill, no delete**. Tests with the program, in
`tools/keitora-fake-agents/tests/mac_server.rs`: start, adopt from a second process, stop, ignored
stop then kill, crash then start, two starts at once (one wins), a copy at another path refused, a
server on a different home left running throughout.

**Step 8. Real helper rig.** Crate: `keitora-fake-agents`. Runs only when
`KEITORA_TEST_HERDR_BIN` is set, else prints "skipped" as today. A fresh build lies under
`target/keitora-herdr/`; the person running the test names it. Use temporary homes and
kill-on-close, plus one detached test behind a guard that ends it.
Tests: both peer PIDs equal the child; every row of section 2's first table; a pane's shell is the
given one, as a login shell; `PATH`, `SHELL`, `HOME`; no `KEITORA_PANE_ENV` or
`HERDR_MACOS_SERVER_CONTEXT` in a pane; `server stop` under load; SIGKILL then recover; panes end
with the server; 1,000 probes make no visible slowdown and leave no open descriptors.

**Step 9. Gate.** Crate: `keitora-live`. Section 10, with `mac_reads.rs`.
Tests: `gate_tests.rs` gains a Mac set for `SocketPeers` that runs on every system; real sockets in
a temporary Keitora home.

**Step 10. `scratch.rs`, `installed.rs`, `herdr_bundle.rs`.** Crates: `keitora-live`,
`keitora-core`.
Tests: section 11; stop exit codes with the fake program (nothing, ours, foreign, program deleted,
leftover files, not executable); `runnable`.

**Step 11. Open it.** Crates: `keitora-live`, `keitora-app`.
Build `home_host` on Mac; check the app's location in `boot.rs`.
Tests: `host_tests.rs` twins; a run from `/Volumes/...` or a translocated path starts nothing;
a Test home never runs the login probe (a closure that panics). Then by hand, on a Test home only:
open two shells, quit, reopen, see the same shells; end the server by its PID, see it recover; log
out and back in, and note whether the server survived (`HERDR_MACOS_SERVER_CONTEXT`).

**Step 12. Twins and docs.** Section 14's table is complete. Update section 6 of
`docs/architecture.md`: "pipe" becomes "endpoint", and the Mac rules in five sentences.

**Phase end, once:**

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked --no-fail-fast
cargo clippy --workspace --bins --locked -- -D warnings
```

Run the real helper rig too. Windows and Mac CI must both be green.

Commit messages look like `feat(live): check both socket peers before adopting a server`.

## 14. Windows-only tests and their Mac twins

Counts are `#[test]` lines in the file today.

| File | Tests | Mac |
|---|---|---|
| `lifecycle/tests.rs` | 65 | Twins in `lifecycle/mac_tests.rs`, same names where the idea is the same |
| `lifecycle/tests/live_agents.rs` | 22 | Phase C; B adds one test that Mac refuses an agent with no call |
| `isolation/tests.rs` | 8 | Markers, pipe names and Job order: Windows only. Status, environment, server variables, CPU sums: run everywhere |
| `isolation/target.rs` | partly | Already has a Unix test; add case-insensitive refusal |
| `winproc.rs` | 3 | `mac/process.rs` tests |
| `host_tests.rs`: the live half of the contract, `on_a_fake_os` | 5 | Twins in step 11 |
| `owned.rs`, one block | 1 | Non-UTF-8 argument twin |
| `gate_tests.rs` | shared | Mac set in step 9 |
| `fake-agents/tests/real_server.rs` | 6 | Step 8; the agent parts are Phase C |
| `fake-agents/tests/server_env.rs` | shared | Step 7 fixes its lane and paths for Mac |
| `live/tests/home_dispatch.rs`, `home_drive.rs`, `src/home_dispatch_gated.rs` | 1 each or gated | Phase C: they launch agents |
| `sessions/tests.rs`, `live_flow_tests.rs`, `launcher.rs`, `flows/**`, `real/tests.rs` launches | many | Phase C, except plain-shell and recovery tests that need no agent: enable those in step 11 |
| `managed_cli_tests.rs`, `tasks_tests.rs` | few | Phase C |
| Harness private server | many | Windows only: speed tools, out of scope |

Lifecycle twins must cover each of these groups. Write "Windows only" beside any that can't apply:
config and session files before spawn; home refusals; allowlist shapes; environment scrub; adopt
and each refusal; start canceled by a stop; no lock held during a call; stop, stop refused, reused
PID; foreign panes; installer stop; exit signal; stream port. Drop only the marker-timing, 8.3 name
and UNC cases.

A test module with no twin gets a one-line comment above its `#[cfg(windows)]` giving the reason.

## 15. Review checklist

- [ ] No path from a socket file, a name, a record or `status` alone to adopt, stop or kill.
- [ ] An unreadable path is "not ours", and never "gone".
- [ ] Refused sockets are tried five times, and the start record is checked.
- [ ] Every kill goes through 4.6. No negative PID anywhere.
- [ ] No socket file is deleted by Keitora on Mac.
- [ ] Windows literals and times are unchanged; Windows CI is green on each step.
- [ ] No test uses the real home or a login shell's real startup files.
- [ ] `pre_exec` code makes only async-signal-safe calls.
- [ ] No plan numbers or real names in code or commit messages.

## 16. Where the code differs from the proposal

1. *"Refused or missing means absent."* A busy server also refuses. See 4.2.
2. *"Process group ended by the launcher."* Panes leave the group, so this misses them. See 7.
3. *"A server whose app was moved gets a clear message."* After a move the new path is reported and
   matches. Only a deleted or replaced program can't be matched.
4. *"Put the API socket near the top of the data folder."* The server home need not be in the data
   folder (Test homes). The top of the server home is used.
5. *"Check the longer client path."* There is a third path, `<api>.agent`.
6. *Stop times.* The 3 s call limit is shorter than the helper's own 15 s wait.
7. *`installed.rs` does nothing on Mac.* True, and it also says "stopped" when the helper file is
   missing.
8. *`gate.rs` markers.* Without them, "provably down" needs the extra process check in section 10.
9. *"`AutoRun`: not needed."* True, but the call must be skipped, not stubbed as "unset".
10. *`started_log_line`* works out the home from the socket's depth. The proposal does not list it.

## 17. Open decisions

Each has a default, so the work is not blocked.

1. **A server that can't be matched any more** (program deleted). Default: refuse and name its PID.
   The other choice is an "End it" button after a warning, which breaks the safety rule.
2. **Logout.** Default: ask for the user context. If the hand check shows it has no effect or does
   harm, remove that one line.
3. **An unrelated herdr plus a leftover old socket** blocks lanes (section 10). Default: accept it
   until Phase D clears the old socket.
4. **Account shell before `SHELL`.** Default: account first. A person who sets `SHELL` by hand may
   expect the reverse.
