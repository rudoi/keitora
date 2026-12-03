# 0132: the live home with managed terminals

- **Task:** #132.
- **Branch:** `llm/andrew/keitora/0132-gpui-live-home-terminals`. It is cut from #129's head
  (`ce949b0b`) and is rebased onto gpui-poc once #129 lands.
- **Research:** `research/live-home.md` (cited below as §n).
- **Authority:** the human signed off #103 ("i approve you using real data"). The orchestrator
  relayed these hard rules, which override everything else here:
  1. Audit the shared state first.
  2. Make no writes to the live registry, settings or any Tauri-owned file. Reads are
     read-only, with short transactions.
  3. Never touch the live herdr. The only live calls allowed are `status` and `pane list`.
  4. The preview keeps its own single instance and identity.
  5. Keep a light footprint during the smoke.
  6. Run one guarded live smoke after backups: a plain shell lane in one low-stakes worktree,
     then an echo, a terminate, and Stop all & quit. Never an agent CLI.
  7. Check everything after it. On any anomaly, stop and report; don't retry.

  Message the orchestrator before the live smoke, and stop at `review_gate`.

## What the audit found (§1, §3, §4)

**The live registry is written today.**
- On `--live-home`, `set_active_project`, `reorder_projects`, `remove_project` and
  `set_diff_base` write `%APPDATA%\keitora\keitora.toml` with no guard (`real.rs:791-836`,
  `:1278-1291`).
- A lane click in another project calls `set_active_project` (`rail.rs:1101-1177`).
- Tauri's registry watcher then switches the user's Keitora to that project and rewrites hook
  files. This breaks rule 2, even before any terminal is involved.

**Hook rows would collide.**
- Hook rows have no owner. The #129 launch reset and any agent hook in a preview pane would
  write the live project task DB's `worktree_sessions`.
- Tauri reads those rows only for worktrees its own herdr runs, and it never repairs or
  overwrites them (§1.3). But two writers in one worktree overwrite each other.

**The #129 overlay would claim Tauri's lanes.** While a server runs, it marks every row as
confirmed (`overlay.rs:97`). On live, the preview would show Tauri's sessions as confirmed and
post toasts for them.

**The proposed server home is already taken.** `%LOCALAPPDATA%\com.keitora.gpui-preview\herdr`
is the mock backend's detached managed server (`managed.rs:36`).

**These are already fine:**
- **Live herdr calls:** only `status server --json` and `pane list`, through `HerdrTarget`.
  Nothing in the live-home path starts, stops or attaches to the live herdr.
- **Identity:** the AUMID, the single-instance lock (`state-live.json` plus the exe) and the
  update channel stay the preview's. There is no tray.

## Design (§ "Recommended design", adopted)

**D1: the registry is read-only on live.**
- `set_active_project` becomes preview-local: the active key is kept in the preview's own live
  state, and reads take it from there.
- `reorder_projects`, `remove_project` and `set_diff_base` answer
  `Unavailable("the live registry is read-only in the preview")`.
- The guard sits at the backend boundary (`Home` knows it's live), so no caller can get around
  it.
- Tests run on a live-shaped home: a temp registry flagged live. The registry file's bytes must
  be unchanged after every refused or preview-local call.

**D2: the live-home server is its own scope.**
- Add `ServerScope::PreviewLive`, constructed only from a `LiveSignoff` token. That token
  exists only when `KEITORA_GPUI_LIVE_HOME=signed-off` is set, checked in both `cli.rs` and
  `launch::choose`.
- Its home is `<data>\live-herdr`. Its pipes are derived from that path and checked against the
  live and managed servers' pipes.
- It reuses `SandboxServer`'s guards: a kill-on-close Job, the PID, image and Job ownership
  check before every mutating call, never adopting a running server, and a Job-only stop.
- The sandbox home type stays sandbox-only.

**D3: live lanes are plain shells with no hook writes.**
- A shell launch mode skips `run_agent` and the #129 `reset_hook`, so the pane runs the
  server's configured `cmd.exe` and nothing else.
- The pane env carries inert `KEITORA_HOME`, `KEITORA_CONFIG_HOME` and, if needed,
  `KEITORA_PROJECT` (Q8), all pointed into `<data>\live-herdr\inert`. So even a hand-typed
  `keitora` in the pane can't reach the live config.
- **Exclusivity:** a launch is refused for a worktree where the live herdr already has a pane,
  checked with a read-only `pane list`.
- An allowlist of worktree folders from the read-only registry decides where a pane may start.

**D4: on live, the overlay confirms only the preview's own lanes.** Every other row reads as
the hook wrote it and stays stale. So the preview neither claims nor toasts Tauri's sessions.

**D5: a quiet mode for the smoke.** It turns off:
- the UBT process scan and tail;
- the agent-CLI version probe and update fetch;
- the perf subscribe;
- notifications.

The 2.5 s read-only task-DB poll stays.

**D6: the CLI.**
- `--live-home --terminals managed` is allowed only with the sign-off env var.
- `--session-smoke --live-home` needs `--smoke-lane`, implies quiet mode and runs in shell
  mode.
- `--screenshot` stays refused on live.

**D7: `live-smoke.ps1`** (§6, plus the orchestrator's guard rules).
- **Backups:** to a dated folder, before the run:
  - the registry;
  - the chosen project's task DB with its `-wal` and `-shm`, through a consistent read-only
    SQLite backup (Q5).
- **Snapshots and hashes:** taken just before and just after the GPUI process. Hashes are
  scoped to the files the preview could write (the registry, the chosen project's task DB, and
  anything under the live homes it opens), not a whole-tree pass started minutes earlier.
- **Expected noise:** live writers the script lists and tolerates:
  - herdr `resume.db` and its WAL;
  - Keitora's logs;
  - each task DB's `-wal` and `-shm`;
  - the status DB.

  A tolerated file still has its holders recorded.
- **Attribution:** the Restart Manager (no admin needed) lists the PIDs holding each changed
  file. A change fails the run when the preview could have caused it: its path is outside the
  noise list, or its holder is a preview PID. The chosen lane's `worktree_sessions` row is
  dumped read-only before and after, and must be unchanged.
- **After checks:**
  - the live herdr's PID and start time are unchanged;
  - the Tauri `keitora-app` PID is alive, with no new error lines in its log since the run
    started;
  - no `keitora-herdr` from `<data>\live-herdr` is still running;
  - the snapshot compare passes.

  Any failure stops the script with the run folder kept, and it never retries.
- **The smoke (scripted):** launch the shell lane, echo, terminate, then Stop all & quit.

**D8: the sign-off text is corrected.** Part 2 of `plans/0103-gpui-real-terminals/signoff.md`
gets:
- the `live-herdr` home;
- "no registry writes", which becomes true with D1;
- "no hook rows";
- a rollback that deletes `<data>\live-herdr` and the preview's live state, never `<data>\herdr`.

## Decisions on open questions

- **Q1 (namespace for real agents' rows on live):** out of scope; a later task.
- **Q2:** a lane click on live switches the preview's view only (D1). Hard rule 2 forces this.
- **Q4:** live sessions stay Job-bound and die with the app.
- **Q8:** confirmed in code during implementation. If `keitora session` falls back to walking
  up from the cwd, the pane also gets an inert `KEITORA_PROJECT`.
- **Asked of the orchestrator:**
  - **Q3:** the smoke's data dir. Temp is recommended.
  - **Q5:** a `py -I` sqlite3 `mode=ro` reader.
  - **Q6:** the worktree, which the human picks.
  - **Q7:** a snapshot pattern for `live-herdr`.

## Sequencing

1. D1, the read-only live registry, with tests. It can land on its own if the orchestrator
   wants it first.
2. D2 (scope and server) and D3 (shell mode, inert env, exclusivity), with fake-host tests and
   refusal tests.
3. D4 (the overlay on live) and D5 (quiet mode).
4. D6 (the CLI gate) and the `--session-smoke --live-home` path in shell mode.
5. D7 (`live-smoke.ps1`), dry-run against a sandbox laid out like the live home (no live data),
   then D8 (the sign-off text).
6. Message the orchestrator, then run the guarded live smoke once at the moment it confirms.
   Record the evidence and stop at `review_gate`.

## Answers and changes since the proposal

- **D1 shipped separately as #139** (landed on gpui-poc): the preview never writes the live
  registry. A live project switch is preview-only (`LiveActive`, shared with the settings
  services). Reorder, remove and set diff base are refused. Every registry and project-config
  writer is banned in the crate's clippy config, behind `Home::writable_registry`. #132 builds
  on it and does not repeat it.
- **The orchestrator's answers:**
  - Q1 (namespace for real agents' session rows on live): out of scope.
  - Q2: a click switches only the preview's view (done in #139).
  - Q3: the smoke runs with a temp `KEITORA_GPUI_DATA_DIR`. The script records that exact folder
    and deletes only it.
  - Q4: live sessions stay Job-bound.
  - Q5: the script reads with `py -I` sqlite3, using `file:…?mode=ro` URIs without `immutable`,
    so the WAL is respected, and with short reads. The consistent backup copies the db, `-wal`
    and `-shm` after the read, never through a write connection.
  - Q6: the human picked a quiet project's `main` worktree. Its name stays out of the repo; the
    script takes it as `-Project`/`-Worktree` arguments. Right before the smoke, the script
    checks the worktree has no live herdr pane (no Tauri session) and that no build is running.
  - Q7: `scripts/gpui-live-snapshot.ps1` lists `<data>\live-herdr` as a known isolated
    leftover folder, and still fails if a keitora-herdr from it is running.
- **Order:** build and validate everything in the sandbox first. Then message the orchestrator,
  and run the live smoke only at the moment it confirms.

## Refine cycle 1: binding revisions

The findings in `research/refine-1.md` (3 blockers, 10 majors) are binding as written there, and
replace the sections above where the two disagree. I checked the key claims against the code:
- herdr's `default_shell` is a bare program path (`pane.rs` `pane_shell_command_builder_for_target`
  adds arguments only for login shells and PowerShell), so cmd can't be given `/D`;
- the herdr API client's `pane list` only connects to the existing socket (`api/client.rs:123`)
  and starts no server.

**B1: a live plan and run of its own.** `--session-smoke --live-home` runs a separate plan:
- server ready;
- launch in shell mode;
- first snapshot at a prompt (no banner);
- echo;
- terminate;
- pane ended;
- stop all;
- all offline;
- server stop.

It has no relaunch, no restart and no background step. The sandbox's hook writer is never
reachable from it.

**B2: cmd AutoRun.** The live launch refuses when either
`HKCU\Software\Microsoft\Command Processor\AutoRun` or the HKLM equivalent is set (the app
checks, read-only), and the script checks it too. Today neither is set on this machine.

**B3: the exclusivity check.**
- The app does it, not the script.
- First it reads the live markers and probes the pipe without opening it. If the live server is
  down, the launch is refused and no herdr command runs.
- Then `status`: its socket and protocol must match the markers.
- Then `pane list`. An empty answer, an unknown answer, or a pane with no cwd counts as a
  conflict. Paths are matched under the worktree in both directions.
- The script also records the live pane count before the run, for the human to confirm.

**M1: the sign-off token.**
- `LiveSignoff` lives in `keitora-terminal`. Its constructor re-reads
  `KEITORA_GPUI_LIVE_HOME=signed-off` itself, and is clippy-banned outside `launch.rs` and the
  app's `main.rs`.
- The live server home is its own type, never `Home.sandbox`, since every write guard keys off
  `Home.sandbox`.

**M2: environments.**
- The live server and its panes get a scrubbed env: every inherited `KEITORA_*`, `HERDR_*`
  (except the bin path) and `GIT_*` is stripped.
- Then an inert `KEITORA_HOME`, `KEITORA_CONFIG_HOME` and `KEITORA_PROJECT` are set, under
  `<data>\live-herdr\inert`.
- A unit test checks the env of the built command.

**M3: no resume on live.** The checks live in `launch_target`, which resume also uses, and live
skips resume entirely.

**M4: live managed terminals in #132 run only with `--session-smoke`**, which implies quiet mode.
No interactive live sessions yet.

**M5: attribution.** A changed file outside the noise list fails the run only when preview
processes alone held it, or when the lane's row changed. Tauri's own writes while both hold a DB
are noise.

**M6: quiet-mode reads.**
- Quiet mode polls only the lane's project's task DB.
- The script fails if a `-wal`/`-shm` appears for any other project.

**M7: snapshot leftovers.**
- `gpui-live-snapshot.ps1` finds the live server by its marker's PID.
- It finds preview leftovers by the patched binary's path plus the `live-herdr` pipe names.

**M8: worktree and git state.** Compared before and after:
- `git --no-optional-locks status --porcelain=v2 -z --untracked-files=all --ignored`;
- `HEAD`;
- the worktree gitdir's `index`, `HEAD` and `logs\HEAD`;
- the worktree's `.claude` and `.codex`;
- the default preview data folder;
- the AUMID and AutoRun registry values.

**M9: scrubbing.** The live report replaces the real project key, worktree name and paths with
`proj/main` and placeholders before anything is written. Only the scrubbed report is ever
committed.

**M10: no hang.** The script waits on the app with a timeout. Past it, it kills only the PID it
started, which ends the Job.

**(g) Identity.** In quiet mode the notifier is never created, so no AUMID key is written.

**Minors:** applied as written (data-folder validation, the updater off, and the rest).

## Refine cycle 2: binding revisions (refinement ends here)

`research/refine-2.md` found 1 blocker, 7 majors and 10 minors. Its findings, and its nine-step
implementation order, are binding as written. They replace the cycle-1 revisions where the two
disagree:

- **B4: zero-DB quiet mode.**
  - A read-only SQLite open still writes the DB's `-shm` file (and creates the `-wal`), under
    `%USERPROFILE%\.keitora`. The live smoke needs no task DB, so the preview opens none: a
    quiet-mode scope at the backend boundary refuses or empties every DB reader.
  - The script reads a DB only by copying its files with a plain shared read, then querying the
    copy. This replaces Q5's `mode=ro` read.
  - Attribution becomes simple: no preview process ever holds a live DB.
- **M11: the sign-off token** is `LiveSignoff` in `keitora-ui-model`, which all three crates
  already depend on.
  - It reads the process env itself.
  - Its test constructor sits behind a `test-support` feature.
  - Call sites are enforced by a source-scan test, because clippy bans are per crate.
- **M12/M13: the server home** is an enum in `keitora-terminal` with a `LiveShellHome` arm.
  - That arm runs the cwd allowlist, the AutoRun check and the exclusivity gate inside `create`,
    so every launch and resume passes them.
  - `backend-real` has a `SessionMode` whose live arm has no sandbox root, so the hook reset
    can't be reached.
- **M14: the exclusivity gate**, as refine-2 specifies:
  - the pipe probe uses `WaitNamedPipeW`, never `CreateFileW`, which would be a client
    connection;
  - the markers are checked before `status`;
  - `pane list` is parsed strictly, so a dropped entry is a conflict;
  - the client is Tauri's pinned herdr;
  - the script runs no herdr command.
- **M15:** `launch::choose` resolves the lane read-only from the registry before the backend
  starts.
- **M16:** a scope filter in `State::load` limits every reader to the lane's project.
- **M17:** whether `status` and `pane list` write herdr's client log under the live home is
  checked once against a scratch home. If they do, the orchestrator must accept that before the
  live smoke.
- **Minors:** applied as written.
