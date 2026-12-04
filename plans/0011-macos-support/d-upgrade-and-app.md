# Phase D: move from the old app, and fix the Mac app

Read `AGENTS.md`, then `proposal.md` sections 3 and 5. This file stands alone for building.

- **Part 1 (steps 1-12):** on the first Mac start, shut down the old app's terminal server and
  restart its sessions on the new one.
- **Part 2 (steps 13-19):** small Mac fixes in the app. They do not depend on Part 1. Build them
  in any order.

## Rules for every step

1. **Any doubt leaves the old server alone.** The app then starts as usual and says why.
2. **Never kill by PID.** The only stop is the old server's own `server stop` command.
3. **Save first, stop second.** If a save fails, nothing is stopped.
4. **Windows does not change.** The move starts only on Mac. Shared changes default to today's
   behavior, and each has a test that says so.
5. **Tests use fakes and temp folders only.** No test runs or contacts a real herdr or keitora,
   or reads `~/.keitora`, `~/.herdr`, `~/.claude` or `~/.codex`.
6. Names in tests: `proj`, `alpha`, `bravo`, `/Users/x`. No task or plan numbers in code or
   commits. Commits look like `feat(live): ...`.
7. Each step must compile and pass its own check before the next one starts.

**Check for a crate** (called "check `<crate>`" below):

```sh
cargo fmt --all --check
cargo clippy -p <crate> --all-targets -- -D warnings
cargo test -p <crate>
```

**Full run, once, after the last step** (also in Windows CI):

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
yarn test
```

## What this phase needs first

Phase B's names below come from `b-terminals.md`; they are not in the code yet. If one is missing
or named differently when you start, use the real one. If nothing does the job, stop and raise it.
Do not write a second copy.

| From | Contract |
|---|---|
| A | The test guard refuses `~/.local/state/<app id>`, and the old app's Mac folders. |
| B | `home_host` (`keitora-live/src/host.rs`) returns a working Mac host, and the new server starts, stops, adopts and recovers. |
| B | `server/mac/socket.rs` `probe` and `peer`. A probe answers Absent, Present or Doubt. A refused socket is tried five times before it counts as Absent. |
| B | `server/mac/process.rs` `facts` (path, user, start time in microseconds), `args`, and the list of descendants. Read-only. `None` means gone. An empty path or start 0 means doubt. |
| B | The gate sees the old server's sockets and panes on Mac, and closes its worktrees. B gives no way to stop the old server, on purpose. |
| C | The launcher's `can_launch()` is true on Mac; the launch line, vetting and environment work; a launch can resume an exact conversation. |

B's gate may call an old socket "not down" when an unrelated `herdr server` runs and a dead socket
file is left behind. The move never deletes that file. B names the PID in its message.

---

# Part 1: moving from the old app

## Facts from the code

### Old app (`git show v0.5.2:src-tauri/src/backend/herdr/...`)

`<kh>` is the Keitora home: `KEITORA_HOME`, else `~/.keitora`.

| Thing | Fact |
|---|---|
| Sockets | `<kh>/herdr/config/herdr/herdr.sock` and `herdr-client.sock`. `SocketPaths::live(kh)` in `server/isolation/rules.rs` already builds them. |
| Process | Started as `herdr server`, detached. The program came from `PATH`, Homebrew, or herdr's own folder. |
| `<kh>/herdr/keymap.json` | Version 2 object: `version`, `instance {pid, start_time}` (seconds), `generation`, `should_be_running [{project, worktree}]`, `entries [{project, worktree, workspace_id, pane_id, terminal_id, gen, cwd, server_generation}]`, `reserved`. An older file is just the array of entries. |
| `project` in it | The **resolved project name**, not the registry key. |
| `<kh>/herdr/resume.db` | Table `resume_sessions` (conversations) and table `session_flags` (`terminated`). |
| Agent quit | `agent_present` is false on the row. Such a session is not brought back. |
| Pane list | JSON `/result/panes`: `workspace_id`, `pane_id`, `terminal_id`, `cwd`, `agent`, `agent_status`, `agent_session {source, agent, kind, value}`. |
| Single app | The old app has no one-app lock. It may run beside the new one. |
| App path | Both apps share a bundle id, a program name (`keitora-app`) and an install path. The path cannot tell them apart. |
| `status.db` | The old app holds its lease while it runs. |

### New app

| Place | Fact that shapes the design |
|---|---|
| `keitora-app/src/boot.rs` `run_app` | Order: `first_run::at_start`, open home, `shell::startup` (lock), hooks, `home_host`, then `app.run` with `Live::open`. |
| `shell::startup` | If the lock call **fails**, it prints and goes on with `primary: None`. So "after the lock" does not mean "holding the lock". |
| `real/exec.rs` `Exec::build` | Starts the session worker, calls `start_recovery`, queues `Sessions::boot`. |
| `sessions/mod.rs` `boot` | Starts the server, clears the map, bumps the generation, calls `boot_recovery`. That call resumes sessions. |
| `sessions/flags.rs` | `<data>/herdr/sessions.json`, read **once** when the store opens. Memory is the truth after that, so it must be changed only through `FlagStore::update`. Keyed by **registry key** and worktree. |
| `FlagEntry` | Has `live`, `terminated`, `pane`. It has no "shell or agent" and no conversation. |
| `launch_target` | Launches an agent whenever `launcher.can_launch()` is true. A saved plain shell would come back as an agent. |
| `agent_for` | Takes the CLI from the registry, then `observe_claude` may replace the saved conversation with a newer transcript. |
| `launch_steps` | An agent that exits at once is run again one step weaker (resume, continue, fresh). That is the quiet new conversation we must not start. |
| `machine.rs` `resume_result` | A failed resume is dropped from the queue. It is not retried. |
| `server/owned.rs` `classify` | The allow-list of herdr commands. It has no `server stop`. Keep it that way. |
| `first_run` | Stays as it is. Its marker is **not** used by the move. |

## Decisions

| Question | Answer |
|---|---|
| Who runs the move? | Mac only; plain launch; installed build; `DataDir::Local`; `primary.is_some()`; `home_host` gave `Ok`; `home.real_projects()`. Otherwise it never starts. |
| Where does it live? | `keitora-live/src/migrate/` (logic) and `keitora-app/src/shell/migrate.rs` (window text and buttons). |
| Is it compiled on Windows? | The pure logic is, so Windows CI tests it. The real OS parts are `cfg(target_os = "macos")`. Nothing calls it on Windows. |
| What if the old server is absent? | Nothing to stop. See "Old server already gone". |
| May it retry? | Yes, on every start, until it is finished or the person says "Don't ask again". |
| What if the new server fails to start? | Nothing is stopped. Recovery is released so its own retry works. |
| Old files | Never changed or deleted. They are copied. |
| A session the new app already knows | The new app's entry wins, if it is live or terminated. |

## Where it runs in startup

```text
lock held -> home_host Ok -> Live::open_held -> new server starts -> HOLD
    -> window opens -> move runs on its own thread
    -> finished, or left alone -> release hold -> recovery runs once
```

### The hold

Add to `SessionTuning` (`sessions/recovery.rs`): `hold: bool`, false in `for_host`. Add
`Live::open_held(home, opener, host)`: same as `Live::open` with `hold: true`. `Sessions` keeps an
`AtomicBool` `held`.

While `held` is true:

| Call | What it does |
|---|---|
| `Sessions::boot` | Does `start_step`, `map.clear`, `bump_generation`. Skips `boot_recovery`. Stores its result for the release. |
| `gate_view`, `gate_phase` | Report `Phase::Paused`. This refuses launches, restarts and pane closes. |
| `admit_user` refusal | New text: "Keitora is moving your old sessions. Try again when it is done." |
| `user_restart`, `recovery_resume_now`, `recovery_focus`, `recovery_start_fresh` | Do nothing (`false` for start fresh). `daemon_restart` returns the refusal. |
| `server_gone` | Marks the server down. Does not tell recovery. |
| Agent-update pane, drive runner, transfer | Refused through the same gate. Check each caller in `flows/`; add the gate where one does not ask it. |
| `check_quit`, `stop_all` | Must not change any saved flag, because no pane is bound yet. |

`release_hold` is a session-worker job. It clears `held`, then:

- if `server_gone` ran while held, calls `start_step` again and bumps the generation;
- calls `boot_recovery(generation, live, true, 0)` once, as `boot` does today.

A second `release_hold` does nothing. With `hold: false` the code path is exactly today's.

**The hold must always end.** The move's thread holds a guard whose `Drop` queues `release_hold`,
so a panic also releases it. Waiting for a person's answer keeps the hold; the window shows why.

## Files

### New: `crates/keitora-live/src/migrate/`

| File | Holds |
|---|---|
| `mod.rs` | `Move::run(parts, ask) -> Outcome`: the driver. Small. |
| `machine.rs` | Pure `step(state, event) -> (state, action)`. No I/O. |
| `journal.rs` | `Journal` and its file. |
| `identity.rs` | `OldServer`, the checks, `Verdict::{Absent, Found, Doubt(String)}`. |
| `client.rs` | `MigrationCall`, argv, output parsing. |
| `keymap.rs` | Strict reader for both keymap formats. |
| `matching.rs` | Panes to worktrees. Pure. |
| `backup.rs` | Copies old files. |
| `apply.rs` | Writes `sessions.json` and `resume.db` entries. |
| `mac.rs` | `cfg(target_os = "macos")` real versions of the traits. |
| `fakes.rs` | `cfg(test)` fakes. |

Traits, all fakeable: `OldApp` (is it running), `OldSockets`, `Procs`, `OldCli`, `Clock`,
`Files` (so a test can make any write fail), and `Ask` (questions to the person).

### Changed

| File | Change |
|---|---|
| `keitora-live/src/lib.rs` | `pub mod migrate;` |
| `keitora-live/src/sessions/recovery.rs`, `mod.rs` | The hold, and the saved launch |
| `keitora-live/src/sessions/flags.rs` | `SavedLaunch` |
| `keitora-live/src/sessions/resume.rs` | `import_moved` |
| `keitora-live/src/real/mod.rs` | `Live::open_held`, `Live::start_move` |
| `keitora-live/src/server/herdr.rs` | Share its private command builder with `client.rs` |
| `keitora-live/src/server/mod.rs` | `choke_points` test: allow the builder's new home |
| `keitora-live/Cargo.toml` | `libc` on Mac, if phase B did not add it |
| `keitora-tasks/src/local_store.rs` | `terminated_list()` |
| `keitora-app/src/boot.rs` | Pick `open_held`; start the move after the window opens |
| `keitora-app/src/shell/migrate.rs` | New: banner and questions |

## State machine

```text
Waiting -> Found -> Saved -> Approved -> StopSent -> Stopped -> Written -> Resuming -> Done
any state before StopSent -> LeftAlone(reason)
```

| State | Meaning | Next |
|---|---|---|
| `Waiting` | Checking that the old app is gone | gone: look for the server |
| `Found` | The old server passed every identity check | save |
| `Saved` | Backup and the list of sessions are on disk | ask if needed |
| `Approved` | The person agreed, or there was nothing to ask | check the new server, recheck the old one |
| `StopSent` | Written **before** the stop command runs | confirm it ended |
| `Stopped` | Server, its known processes and both sockets are confirmed gone | write |
| `Written` | Saved sessions are in the new app's files | release the hold |
| `Resuming` | Recovery is reopening them; one result per session | all have a result |
| `Done` | Finished. Never runs again. | |
| `LeftAlone` | Nothing was stopped. Carries a reason. | next start tries again |

### After a crash, by journal state

| Journal says | On the next start |
|---|---|
| No file | Start at `Waiting` |
| `Waiting`, `Found`, `Saved`, `Approved`, `LeftAlone` | Start again at `Waiting`. Old answers are forgotten. Old backups stay. |
| `StopSent`, same server still alive | Save again, ask again, then send the stop again |
| `StopSent`, no server on either socket, and every recorded process is gone | Go to `Stopped` |
| `StopSent`, no server, but a recorded process is alive | Wait again; on timeout, report it and leave it |
| `StopSent`, a **different** server | Leave it alone. Write nothing. Tell the person. |
| `Stopped` | Write. Writing twice gives the same result. |
| `Written`, `Resuming` | Do not write again. Release the hold. Entries already live on the new server are taken back as usual. |
| `Done` | Do nothing |
| Unreadable, or a newer version | Do nothing. Report it. Do not rename or delete it. |

"Same server" means the same PID **and** the same start time **and** the same program path.

## Journal and backup

**`<data>/migration.json`**, mode 0600. `<data>` is the folder `run_app` already opened. Write a
temp file beside it, `fsync`, rename, `fsync` the folder. Write this in `journal.rs`:
`keitora_tasks::write_atomic` does **not** sync, and other code relies on it, so leave it alone.
Unknown fields are refused.

| Field | Content |
|---|---|
| `version` | 1 |
| `state` | as above |
| `server` | PID, start time, uid, program path, both socket paths |
| `processes` | PID and start time of each process under the server, taken just before the stop |
| `backup` | backup folder name |
| `sessions` | one entry per session to restart: key, project, worktree, dir, kind, CLI, conversation, terminated |
| `unmatched` | panes that cannot be reopened |
| `before` | hash of each new-app row and entry the move will change, as first seen |
| `results` | per session: waiting, resumed, failed (text), or the person's choice |
| `reason`, `updated_at` | |

Never log conversation ids or commands. Log state names, counts and reasons.

**`<data>/migration-backup/<unix seconds>/`**, mode 0700: `keymap.json`, `resume.db`,
`resume.db-wal`, the raw pane list, the new app's `sessions.json` and `resume.db`. Copy, `fsync`,
then read back and compare sizes. `sessions.json` may be missing; `keymap.json` may be missing only
if there was none. Copy the new `resume.db` with SQLite's `VACUUM INTO`, not a file copy, since it
is open. Keep all backups; nothing deletes them.

## Step by step: the move

### 1. Wait for the old app

The old app is "running" if **any** is true:

1. `NSRunningApplication` lists another app with bundle id `com.keitora.dispatch` (PID not ours).
2. Another process of our uid has a program file named `keitora-app`.
3. `keitora_tasks::no_live_writer(status_db, now, own)` is false, with `own` set to our own writer
   id. Use
   `Home::status_db_is_free_or_ours` (already `pub(crate)`), which does this.

Check 3 fails closed. If it stays false for 30 seconds with 1 and 2 both clear, leave alone with
reason "another Keitora may be using this data".

After an update the old app may still be closing. Poll quietly for 10 seconds, then ask:

> **Quit the other Keitora first** — It is still running, so its sessions can't be moved yet.
> [Check again] [Not now]

Repeat all three checks right before the stop.

Our own running helpers (`keitora-herdr`) and `keitora` CLI do not count.

### 2. Find the old server

Use `SocketPaths::live(<kh>)` only. Never search for other sockets. All must hold:

1. `<kh>/herdr/config/herdr` is a real folder, owned by us, and not a symlink.
2. Both files are sockets owned by us.
3. Peer PID on **both** sockets, the same, and not ours or our new server's.
4. Process uid is ours.
5. The program file is named exactly `herdr`.
6. The argument list after the program is exactly `["server"]`.
7. Start time reads. If `keymap.json` names the same PID, its time must equal ours in whole
   seconds, allowing 1 second. A different PID in the keymap is fine: that file may be old.

| Result | Meaning |
|---|---|
| Both sockets missing or refused | Absent |
| All seven hold | Found |
| Anything else, including one socket alive and one dead | Doubt: leave alone |

Run the whole check again **before and after** every CLI call and right before the stop.

### 3. The migration client

```rust
enum MigrationCall { Status, PaneList, ServerStop }
```

| Call | Arguments | Time limit |
|---|---|---|
| `Status` | `status server --json` | 3 s |
| `PaneList` | `pane list` | 5 s |
| `ServerStop` | `server stop` | 10 s |

- The enum has no strings inside, so nothing else can be asked for.
- Environment: `HerdrEnv::live_in`, so all `HERDR_*` values are stripped and the config folder is
  fixed. The client can then reach only that socket.
- Program: the verified process's own path, if the file still exists and can run. If an upgrade
  removed it, use the person's `herdr` found on the login shell's `PATH`. If neither exists: doubt.
- Never use the bundled `keitora-herdr`. Its protocol may differ.
- Do **not** add `server stop` to `owned::classify`. Do not change `LiveReadOnly`.
- A protocol error, bad JSON, a nonzero exit or a timeout is doubt. Errors are JSON on stderr.
- `ServerStop` is accepted only with a `StopPermit`. Its only constructor needs a fresh identity
  check and a journal already saved as `StopSent`.

### 4. Save the sessions

**Read the pane list** with a new strict parser in `client.rs`. `PaneInfo` in `herdr.rs` drops the
agent fields, so it can't be used. One unreadable entry is doubt for the whole list.

**Match each pane**, in this order:

1. `keymap.json` entry with the same `pane_id`, `terminal_id` **and** real `cwd` path.
2. Otherwise, `cwd` equals exactly one lane folder (compare with `path_key::disk_key`).

| Case | Goes to |
|---|---|
| Subfolder of a worktree, not in the keymap | unmatched |
| Two panes match one worktree | the keymap's pane wins; the other is unmatched. With no keymap entry, both are unmatched. |
| Worktree folder gone, or project not registered | unmatched |
| Project name used by two registry keys | unmatched |
| Project is `keitora_tasks::RESERVED_PROJECT_NAME` | unmatched, named "agent update" |
| `keymap.json` unreadable | rule 2 only; keep a copy of the bad file |

Rules 1 and 2 use real paths, so `/tmp` and `/private/tmp` are equal.

**Kind**: `agent` present means agent. Absent means shell. An agent name that
`CliKind::from_herdr_agent` does not know is unmatched.

**Conversation** for an agent:

1. The live pane's, only if `source` is `herdr:<agent>`, `kind` is `id`, and the value passes
   `is_safe_session_id`.
2. Else the stored row, if its CLI is the same, its id is safe, and `agent_present` is true.
3. Else none.

An id equal to a `cleared_id`, in the old or new store, is "none": the person cleared it.

**Ended flag**: a session in `session_flags` with `terminated` is saved as ended, even with no
pane. Read it from a scratch copy, as `first_run/resume.rs` does. A live pane whose session is
marked ended stays ended and goes to the question list as "will be closed".

Write backup, then the journal as `Saved`. Any failure here: leave alone.

### 5. Ask

If `unmatched` is empty and no pane "will be closed", go on without asking. Otherwise use
`dialog::confirm` with a danger button:

> **Some old terminals can't be reopened**
> These don't belong to a worktree Keitora knows. Anything running in them will stop.
> (list: folder, and "shell" or the agent's name)
> [Stop and restart the rest] [Leave everything running]

Enter, Esc and closing the window all mean "Leave everything running". Asked again next start.

Read the pane list again after the answer. If any pane was added, removed or changed match, kind
or conversation, save and ask again. After 3 rounds: leave alone.

### 6. Check, stop, confirm

1. New server: `Sessions::connected()` and a good status answer.
2. Old app still gone; identity still holds; `Status` answers.
3. Record the server's descendant processes (PID, start time). Read-only.
4. Journal `StopSent`. If that write fails, do not stop.
5. `ServerStop`. A failed or timed-out command is not proof either way; go on to confirm.
6. Every 250 ms, up to 30 s, until **four polls in a row** show: server process gone, every
   recorded process gone, both sockets missing or refused.

A process counts as gone if its PID is free or has a different start time. On timeout, name what
is still running, and stop there. The journal stays at `StopSent`. Never signal anything.

| After a timeout | Do |
|---|---|
| The old server still answers | Release the hold. The gate keeps its worktrees closed. |
| Server gone, a process remains | Ask: [Check again] [Not now]. "Not now" releases the hold with nothing written. |

Limit to state in the window text: a process that cut itself off from the server before the stop
cannot be seen. The check covers processes under the server at that moment.

### 7. Write

On the session worker, in this order:

1. `resume.db`: for each agent with a conversation, `ResumeStore::import_moved` (source
   `keitora:moved`). It replaces a row only if that row still equals the journal's `before`. If
   the new app changed it since, keep the new one and mark the session "ask".
2. `sessions.json`: one `FlagStore::update` for all. Skip any entry that is live or terminated.

| Old session | `live` | `terminated` | `launch` |
|---|---|---|---|
| Running shell | true | false | `Shell` |
| Running agent with a conversation | true | false | `Agent` |
| Running agent without one | true | false | `Ask` |
| Agent quit | false | false | none |
| Ended by the person | false | true | none |

Then journal `Written`, then release the hold.

### 8. Reopen

Recovery runs as usual, with its memory checks and limits. The saved launch decides how each
session starts. When each has a result, journal `Done` and clear the banner.

## Saved launch format

In `sessions/flags.rs`. The file's version stays 2.

```rust
#[serde(default, skip_serializing_if = "Option::is_none")]
pub launch: Option<SavedLaunch>,

pub enum SavedLaunch {
    Shell,
    Agent { cli: CliKind, session_id: String },
    Ask { cli: CliKind },
}
```

An entry with no `launch` behaves and serializes exactly as today. Older builds ignore the field.

| `resume_one` sees | Does |
|---|---|
| `None` | As today |
| `Shell` | Opens a plain shell even if `can_launch()` is true. Clears `launch`. |
| `Agent` | Uses that CLI and that id. Skips `observe_claude` and `resolve`. No fallback. |
| `Ask` | Starts nothing. `Failed("Its conversation isn't known.")` |

Implement with `launch_target(..., how: LaunchHow)`, where `LaunchHow` is `Usual`, `Shell` or
`Exact {cli, id}`. Every present caller passes `Usual`. In `launch_steps`, `Exact` turns
`Ran::Exited` into an error in place of `next_fallback`.

An `Exact` failure (early exit, refused program, not seen) keeps `live: true` and `launch`, so
nothing is lost. The pane shows:

> **This conversation didn't reopen** (reason)
> [Try again] [Start a new conversation] [Open a shell]

| Choice | Does |
|---|---|
| Try again | `LaunchHow::Exact` again |
| Start a new conversation | Clears `launch`, then the ordinary fresh launch (`fresh: true`) |
| Open a shell | Clears `launch`, then `LaunchHow::Shell` |

These are session-worker jobs through the launch path, **not** `recovery_start_fresh`: recovery
drops a failed entry, so it has nothing to promote. For `Ask`, hide "Try again". Terminating the
session clears `launch`. On the next start, an unanswered failure is tried once more.

After a good `Agent` start, clear `launch`. The normal resume store takes over.

## Old server already gone

After a restart of the Mac there is no server to stop. The sessions may still be worth restarting.
The old app would have restored `should_be_running` itself. **Default:** restore a session if it is
in `should_be_running`, its worktree is registered, it is not ended, and it has a present agent row
with a safe id. Keymap version 1 has no `should_be_running`; use its entries. Never guess a shell:
a command may have been running, and there is nothing to bring back. Show the count first:

> **Restart N sessions from the old Keitora?** [Restart them] [Not now] [Don't ask again]

"Don't ask again" sets `Done`. Skip `Found`, `Approved` and `StopSent`: go from `Saved` to
`Stopped` directly, after checking both sockets are absent on four polls.

If there is no old data at all, write `Done` with no question.

## What the person sees

| Time | Text |
|---|---|
| While working | Banner: "Moving your old sessions…" |
| Left alone | Banner: "Your old sessions are still running in the old terminal server. (reason)" [Try again] [Details] |
| Finished | Toast: "N sessions moved." |
| A process is left | Banner naming the program and PID, with "Keitora did not stop it." |

"Try again" runs the move without restarting the app, only if no new session has started since
the hold was released. Otherwise it says to restart Keitora. Quitting at any time is allowed.

## Failure cases

| Failure | Result |
|---|---|
| Lock not held | No move |
| Disk full before the stop | Nothing stopped |
| Disk full after the stop | Journal stays `StopSent` or `Stopped`; the data is in the backup; hold released; retried next start |
| Person quits while asked | Nothing stopped |
| PID reused | Start time differs: a different server, left alone |
| Old server restarts itself during confirm | Different server: left alone, told, nothing written |
| Power loss right after `server stop` | Next start sees `StopSent` and an absent server: goes on |
| Crash while writing | Writing again gives the same files |
| A worktree is removed midway | That session gets "worktree no longer exists"; the rest go on |
| Person goes back to the old app | Both may open the same conversation. Release notes say so. |

## Steps

Code that nothing calls yet fails clippy. Until step 11, make new items in `migrate/` `pub`, and add
the hold's callers in the same step as the hold.

### Step 1. Reading the old flags (`keitora-tasks`)

Add `LocalStore::terminated_list() -> Result<Vec<(String, String)>>` beside `terminated_in`.
Order by project, worktree. Tests: empty; mixed; order. Check `keitora-tasks`.

### Step 2. Saved launch (`keitora-live`)

`SavedLaunch` in `flags.rs`; `LaunchHow`; `resume_one`; the three choices; `import_moved`.

Tests: a version 1 and a version 2 file read and write the same bytes as before; `Shell` opens a
shell with a launcher that can launch; `Agent` runs that exact id and does not call
`observe_claude` (put a newer transcript in a temp folder); an early exit does not fall back and
keeps the entry; `None` still falls back; terminate clears it; `import_moved` keeps a changed row.
Check `keitora-live`.

### Step 3. The hold (`keitora-live`)

Tests, with the existing fake host: held boot starts the server and resumes nothing; each refused
call; `release_hold` resumes once; a second release does nothing; server lost while held, then
released; guard drop on panic releases; quitting while held leaves `sessions.json` byte-identical;
with no hold, the existing boot tests pass unchanged. Check `keitora-live`.

### Step 4. Process facts

Make B's `probe`, `peer`, `facts`, `args` and descendants reachable from `migrate/mac.rs`
(`pub(crate)`). Add only what is missing. Any new reader is tested on child processes the test
starts itself (`/bin/sleep`) and on sockets in a short temp folder. Check `keitora-live`.

### Step 5. Journal and backup

Tests: round trip; unknown field, bad JSON, newer version are refused and left untouched; file
mode; each failing write (inject at every `Files` call); read-back mismatch. Check `keitora-live`.

### Step 6. Keymap reader and matching

Tests: both formats; corrupt; missing; every row of the case table; symlinked folder; case
differences; reserved project; each conversation rule; both `cleared_id` cases. Check `keitora-live`.

### Step 7. Identity and client

Tests for identity: one per rule, each failing alone gives `Doubt`; the two absent cases. For the
client: exact argv and environment; missing program; bad JSON; timeout; a stop without a permit
does not compile (a doc test with `compile_fail`). Update `choke_points`; `classify` still refuses
`server stop`, with a test that says so. Check `keitora-live`.

### Step 8. Pure machine

Table tests: every state with every event. Safety tests, over random event orders with a fixed
seed: no `Stop` action before a saved `StopSent`; no `Write` before confirmation; no action ever
names a PID to signal; every path ends with one hold release. Check `keitora-live`.

### Step 9. Driver with fakes

Full runs: happy path; nothing old; server absent with data; unmatched, both answers; panes
changing while asked; old app starts again just before the stop; every failure in the table. Then
**kill the driver after each journal write and each action**, start again from the files, and check
the end state: no second stop to a different server, no lost session. Check `keitora-live`.

### Step 10. Real Mac parts

`mac.rs`: wire B's readers, `NSRunningApplication` behind a small function the app passes in
(`keitora-live` has no AppKit). Test sockets and processes with temp folders and fake programs: a
small script named `herdr` in a temp folder that serves both sockets is enough to test identity
and refusal. Nothing real is contacted. Check `keitora-live`.

### Step 11. App wiring

`boot.rs`: a pure `move_applies(os_mac, plain, installed, local, primary, host_ok, real)`; use
`open_held` when true; start the move after the window opens. `shell/migrate.rs`: banner and
questions through `dialog::confirm`. Enable `NSRunningApplication` in `objc2-app-kit`.

Tests: `move_applies` for each input false; Enter and Esc choose "Leave"; the list text; text
renders in the demo world. Check `keitora-app`.

### Step 12. Old settings test

`first_run.rs` reads WebKit settings on Mac. Add a test with a fixture shaped like real data, built
from placeholder values in a temp folder through `keitora_live::first_run::fixtures`. No copied
user file. Check `keitora-app`.

---

# Part 2: app fixes

## Step 13. Copy and paste in terminals

Today `on_key_down` returns early on Cmd. The Edit menu sends the text input's `Copy` and `Paste`,
which the pane does not handle.

In `focus/pane.rs`:

1. In `bind_keys`, on Mac only, bind `cmd-c` to `gpui_kit::component::input::Copy` and `cmd-v` to
   `Paste`, in `CONTEXT`.
2. Beside the other `on_action` calls (Mac only), add handlers for both.
3. Each handler: if `!terminal_has_keys(window)`, `cx.propagate()` and return.
4. Copy calls `copy_selection`. No selection: do nothing. Never call `send_key`.
5. Paste calls `paste_clipboard`, which already handles text, images and files.

Do **not** use `ClipboardChord` for Cmd. Its fallback sends the key with Cmd dropped, which would
type "c". Ctrl+C keeps sending an interrupt. Cut, Undo and Select All stay off in a terminal.

The window root, the text inputs and the menu all use the same `Copy` type
(`gpui_base::input::Copy`), so one handler is enough. The search field's `CopyHit` binding is deeper and
must still win.

Tests in `focus/tests.rs` (Mac): Cmd+C with a selection copies and clears it; without one sends
zero bytes and leaves the clipboard alone; Cmd+V pastes; both while disconnected; the search field
keeps its own copy and paste; the menu's actions do the same; Ctrl+C sends byte 3. A Windows test
checks the bindings are unchanged. Check `keitora-app`.

## Step 14. POSIX quoting (`keitora-terminal/src/file_drop.rs`)

Split out `quote_path(path: &str, posix: bool)`. `quote_path_for_injection` calls it with
`cfg!(unix)`. With `posix: false` the result is byte-identical to today.

With `posix: true`:

1. Remove control characters: C0, delete, and C1 (`\u{80}` to `\u{9f}`).
2. If every character is in `A-Z a-z 0-9 _ / . - + , : @ %`, and it doesn't start with `-`,
   return it as it is.
3. Else wrap in single quotes. Write `'` as `'\''`. Write `\` as `'\\'` (close, escape, reopen),
   which zsh, bash and fish all read the same way.

`=`, `~`, `$`, backtick and non-ASCII letters therefore get quotes.

Tests: run the pure function with both values on every system. Include space, `$`, backtick, `'`,
`"`, `\`, `;`, `&`, `*`, `~`, `!`, `#`, newline, leading `-`, accents, emoji. Fix expectations in
`clip_image.rs` (two tests) and `focus/tests.rs` that assume double quotes on Mac. Existing
double-quote tests move to `quote_path(_, false)`. On Mac, one test passes each result to
`/bin/sh -c 'printf %s ...'` and `/bin/zsh -f` and compares. Check `keitora-terminal`, then
`keitora-app`.

## Step 15. About Keitora (`keitora-app/src/app_menu.rs`)

Add action `About`; first menu item "About Keitora", then a separator. The handler defers, then
calls `NSApplication::sharedApplication(mtm).orderFrontStandardAboutPanel(None)`. It exists in
`objc2-app-kit` 0.3.2 and needs no new feature. The panel reads the name, version and icon from
Info.plist; check that the bundler writes them. Off Mac the handler does nothing.

Update the module comment and the test `the_menu_bar_is_the_default_one_without_about`; rename it.
`SHORTCUTS` does not change. Check `keitora-app`.

## Step 16. Fonts (`focus/pane.rs`, `TerminalPane::new`)

Put the fallback names in a function `terminal_fallbacks(mac: bool)`:

- Windows and others: `Cascadia Mono`, `Consolas` (unchanged).
- Mac: `SF Mono`, `Menlo`, `Monaco`, `PingFang SC`, `Hiragino Sans`, `Apple SD Gothic Neo`,
  `Apple Color Emoji`.

`gpui-pre-apple` reads this list (`open_type.rs`) and adds the system's own list after it. Test
both lists. By hand: emoji, Chinese, Japanese, Korean and box lines keep the cell width. If one
does not, drop that name and note it. Check `keitora-app`.

## Step 17. Time and process counters (`keitora-app`)

**`local_time.rs`**: on Unix, `local_offset_min_at` calls `libc::localtime_r` and returns
`tm_gmtoff / 60`; 0 on failure. Use `div_euclid(1000)` for negative times. Call `tzset` once
first. Test in a child process with `TZ` set, never by changing the test's own environment:
a summer and winter date in `America/New_York`, `Asia/Kolkata` (+330), UTC.

**`proc_stats.rs`** on Mac:

| Function | Source |
|---|---|
| `since_start` | `proc_pidinfo(PROC_PIDTBSDINFO)`: start time, against `gettimeofday` |
| `cpu_time` (perf) | `getrusage(RUSAGE_SELF)`, user plus system |
| `memory` (perf) | `proc_pid_rusage(RUSAGE_INFO_V2)`: `ri_resident_size` for `working_set`; `ri_phys_footprint` for the other two |

Say in a comment that the Mac numbers are not comparable with the Windows ones. Do not change
`baselines.json`.

**The status area does not use this file.** The rail dock reads the server's CPU and memory with
`sysinfo` (`keitora_core::perf::gauge`, `sessions/dock.rs`). Once phase B gives a real server PID,
check it by hand on Mac. Change `gauge.rs` only if it shows nothing. Its own tests run on Mac.

Tests: age grows and is under an hour; CPU time never drops; memory is above zero. Check
`keitora-app`, with and without `--features perf`.

## Step 18. Path case

| File | Change |
|---|---|
| `keitora-app/src/shell/identity.rs` `comparable` | `cfg!(windows)` becomes `keitora_tasks::path_key::FOLD_CASE` |
| `keitora-core/src/activity/mod.rs` `normalize_either_separator` | last argument becomes `FOLD_CASE` |

`comparable` also feeds `instance_name`, the one-app lock's name. `/Users` has a capital, so every
Mac lock name changes once. That is safe only because no Mac build of this app has been released.
**This step must ship in the first Mac release.** Windows names are identical. Tests on Mac: two
spellings of one path give one lock name; two different folders give two.

Do not change `path_key::comparable`; it is outside this phase. Check `keitora-core`, then
`keitora-app`.

## Step 19. Relaunch and quit

The update relaunch (`shell/close.rs` `quit_for_update`) already handles Mac. **The start-failure
window does not:** `run` never returns on Mac, so the code after it never runs and Retry just quits.

In `boot.rs` `run_start_failure`, make `on_ready` on Mac:

1. `instance::release()`,
2. `relaunch::spawn_after_this()`, printing an error,
3. `cx.quit()`.

Share the order with `quit_for_update` in one small function so it can be tested. Also install
`quit_with_last_window` there on Mac. Windows keeps its path.

Tests: the order, with recorded fake calls; a failed spawn still quits. Check `keitora-app`.

By hand, on a throwaway home: Retry after fixing the cause; update with sessions live; quit with
sessions live, for each answer; close the last window; Cmd+Q; quit from the Dock; reopen and see
the same panes.

---

# Phase end

Run the full workspace run above on Mac, and in Windows CI.

By hand, on a throwaway user account or machine, with a copy of old data:

- [ ] v0.5.2 with a shell, a Claude, a Codex and an ended session, updated to the new build.
- [ ] Each comes back in kind; the ended one stays ended; conversations are the same.
- [ ] A second herdr server on its own socket is untouched.
- [ ] Force-quit the new app at each stage, then reopen.
- [ ] Old app still open: asked to quit it.
- [ ] A pane in an unknown folder: "Leave everything running" stops nothing.
- [ ] No old process is left.
- [ ] Release notes: what is lost (an agent's turn in progress, a running shell command), and the
      warning about going back to the old app.

## Proposal claims the code contradicts

| Proposal | Code |
|---|---|
| `proc_stats` feeds the status area | The dock uses `sysinfo`; `proc_stats` feeds startup times and perf reports |
| Write `live` and "ended", then let recovery reopen | `sessions.json` has no kind or CLI; a shell would return as an agent |
| Stop and ask on a failed resume | Launches fall back to a new conversation, and `observe_claude` may swap the id |
| Three calls can confirm each agent ended | They give no agent PIDs; a process list is needed |
| Runs after the lock | A lock error continues without the lock |
| Relaunch is not a gap | Start-failure Retry never relaunches on Mac |
| `identity.rs` and `activity/mod.rs` together | `activity` is in `keitora-core`; folding case touches the lock's name |

The "ended" flag is in the old `resume.db`, in `session_flags`, with no function to list it all.

## Open decisions

1. **Old server already gone:** offer to restart its agent sessions? Default: yes, ask first.
2. **An agent with no known conversation:** ask. Default: yes.
3. **"Ended" session that still has a pane:** stop it after asking. Default: yes.
4. **Argument check "exactly `server`"** is stricter than the old app's own check. A server started
   by hand with extra flags is left alone. Default: keep strict.
5. **A process that detached itself** can't be confirmed. Default: accept and say so.
