# Real terminals on the real backend: live sign-off checklist

The branch adds real terminals to the real backend for sandboxes only. A sandbox's sessions run on
**that sandbox's own** keitora-herdr server: a private home inside the sandbox, a kill-on-close
Job, and an ownership check before every action. `--live-home` together with
`--terminals managed` is **refused in code** (`gpui/app/src/cli.rs`) until you sign off here. Nothing
in this change has ever run against your live data.

## What was verified for you (sandbox, scripted)

`plans/0103-gpui-real-terminals/e2e.ps1` ran the scripted `--session-smoke` in a quiet window. The
report is `evidence/session-smoke.json`.

**All 16 steps passed:**
- server ready;
- launch → first snapshot → echo;
- terminate → the pane ended → the terminated flag is on disk;
- launch again (resume) → echo;
- restart → echo;
- stop all → all offline;
- server stop, with its PID gone and its Job empty.

**Latency:**
- stdin → echo: 4.6 / 9.3 / 5.5 ms;
- launch: about 250 ms;
- restart: about 300 ms;
- server start: about 370 ms;
- server stop: about 460 ms.

These are a debug build. The release focus-typing perf run is the orchestrator's quiet pass.

**Untouched:**
- the live herdr server's PID and start time were identical before and after;
- `gpui-live-snapshot.ps1` compare: "live servers, the Keitora home and herdr folders unchanged";
- the SHA-256 of every live `*.db` and `*.toml` under `%USERPROFILE%\.keitora` and
  `%APPDATA%\keitora` was unchanged.

The refusals are covered by tests, on fakes:
- stop-all, `daemon_shutdown`, terminate and restart answer `Unavailable` and make no call
  without the sandbox's own server;
- the same holds when the server answering the pipe isn't the one this app started inside its
  Job, or runs another build.

## Part 1: what you run now (still sandbox, interactive)

This exercises the real UI by hand, with no live data.

1. Close any `keitora-gpui` you have open. Your Keitora and your live herdr can stay open.
2. Build: `cargo build -p keitora-gpui --features perf -j 4`.
3. In one PowerShell window:
   ```powershell
   $t = Join-Path $env:TEMP "keitora-gpui-signoff"; New-Item -ItemType Directory -Force $t | Out-Null
   $env:KEITORA_CONFIG_HOME = "$t\cfg"; $env:KEITORA_GPUI_DATA_DIR = "$t\data"
   pwsh -File scripts\gpui-live-snapshot.ps1 -Out "$t\before.json" -HerdrFolders
   pwsh -File scripts\gpui-sandbox.ps1 -Dir "$t\sb"
   $bin = Join-Path $env:LOCALAPPDATA 'keitora-gpui-poc\herdr-build\target-stream\release\keitora-herdr.exe'
   target\debug\keitora-gpui.exe --backend real --sandbox "$t\sb" --terminals managed --herdr-patched-bin $bin
   ```
4. In the app:
   - launch a lane;
   - type in its pane;
   - Kill & Restart;
   - terminate it from the rail, then launch it again;
   - quit with "Stop all & quit".

   The lane runs the sandbox's fake agent: a banner, then a `cmd` prompt.

   To try a real agent CLI with your own account, copy it into `$t\sb\bin`, configure that
   lane's provider path in the sandbox registry (`$t\sb\config\keitora\keitora.toml`), and add
   `--sandbox-real-account` to the app's command line. That gives the panes your real
   profile and app data folders, so the CLI finds your own sign-in and tokens, and a `PATH`
   of `$t\sb\bin` followed by the app's own `PATH`, so the CLI finds the tools it calls
   (`node`, `git`, ...). The sandbox's `bin` always comes first. Only do it if you want to.
   Without the flag a pane gets the sandbox's own home (`$t\sb\user`, its `AppData` and agent
   homes, and `$t\sb\tmp` as `TEMP`) and a strict `PATH` (`$t\sb\bin`, then the system
   folders), and a real CLI there starts signed out.
5. Then run:
   ```powershell
   pwsh -File scripts\gpui-live-snapshot.ps1 -Out "$t\after.json" -HerdrFolders
   pwsh -File scripts\gpui-live-snapshot.ps1 "$t\before.json" "$t\after.json"
   Remove-Item Env:\KEITORA_CONFIG_HOME, Env:\KEITORA_GPUI_DATA_DIR
   ```
   The compare must report unchanged. Delete `$t` afterwards.

**What Part 1 touches:** only `$t`, the sandbox's own server in `$t\sb\herdr`, and the processes
in its Job. They all end with the app.

## Part 2: live home (signed off; built as the live shell lane)

You signed this off. The follow-up (`plans/0132-gpui-live-home-terminals/`) lets `--live-home` run
with `--terminals managed` only as the scripted session smoke for one lane:
`--session-smoke --smoke-lane <project>/<worktree>`. It runs only when **you** set
`KEITORA_GPUI_LIVE_HOME=signed-off` in that shell, and the app re-reads that from its own
environment. The lane runs on a Keitora-owned server of its own, never your live herdr. That
server lives in the run's throwaway data folder (`KEITORA_GPUI_DATA_DIR`), under `live-herdr\`.
It is not the preview's `herdr\` folder, which belongs to the mock backend's managed server.

**What the live run touches:**
- **Read only:**
  - your registry (`%APPDATA%\keitora\keitora.toml`), scoped to the lane's project;
  - that project's `keitora.toml`;
  - the lane worktree's git state, through `GIT_OPTIONAL_LOCKS=0`;
  - your live herdr, through its socket markers, its process, a pipe probe that never opens the
    pipe, `status` and `pane list`.

  No task DB is opened: each one is redirected to a file that doesn't exist.
- **Write:**
  - the run's throwaway data folder only: the preview's rail state, the server's home in
    `live-herdr\`, and `sessions.json` there;
  - nothing in your projects, worktrees or task DBs. The lane is a plain cmd with inert Keitora
    homes and no agent, so no hook row is written.

  No registry or settings writes (#139), and no installs.
- **Never:**
  - your live herdr server or its sessions: the ownership check refuses any server this app
    didn't start inside its Job;
  - a lane in a worktree where your live herdr already has a pane;
  - a lane while cmd's AutoRun is set.

**How it runs:** `plans/0132-gpui-live-home-terminals/live-smoke.ps1` does the backups, the
before/after checks and the run (see its header).

**Rollback:**
1. The app quits on its own after "stop all". If it hangs, the script stops only the PID it
   started, which ends the Job and its server. Confirm no `keitora-herdr.exe` from the build
   still runs.
2. If the script reports a change to the registry or a task DB that your own Keitora didn't
   make, close Keitora and restore the file from the run folder's dated backup.
3. Delete the run folder, which holds its data folder. The preview's default data folder is
   never used.
4. Your live herdr is never stopped or restarted as part of a rollback.

## Hook routes (for the live follow-up)

A session pane's environment carries the home's `KEITORA_HOME` and `KEITORA_CONFIG_HOME`, so its
agent's hooks write that home's task DBs. On the sandbox that's the sandbox's own; on the live
home it would be yours, as your Keitora's sessions are today. No `HERDR_*` variable is passed into
a pane.

## Flows: transfer, drive and agent updates (#104)

The flows run on the same sandbox, its own server, and **fake agent CLIs only**: `codex.exe`,
`claude.exe` and `npm\npm.exe` in the sandbox's `bin` are copies of the build's
`keitora-sandbox-fake.exe`. The flow guard refuses any other exe, including a real CLI you copy in,
until a later live-home task. Nothing here touches your live herdr, your Keitora, `~/.claude`,
`~/.codex`, or your real worktrees.

### Part 1: what you run now (sandbox, interactive)

1. As in Part 1 above, but build the fake too, and build the sandbox after it so it installs the fakes:
   ```powershell
   cargo build -p keitora-gpui -p keitora-sandbox-fake --features keitora-gpui/perf -j 4
   pwsh -File scripts\gpui-sandbox.ps1 -Dir "$t\sb"
   ```
   Check that `$t\sb\bin` holds `codex.exe`, `claude.exe`, `npm\npm.exe` and `keitora-fake-agent.cmd`.
   Then start the app exactly as in Part 1.
2. **Transfer Claude → Codex.** Launch a Claude lane: its pane shows `keitora fake agent: claude ready`. From
   the lane menu, choose Transfer to Codex. The overlay walks Preflight → Importing → Persisting, then
   restarts the pane. The pane shows the fake Codex banner, with `resume mock-thread-1` in its
   arguments, and the lane's glyph is Codex.
3. **Cancel.** Start another Claude → Codex transfer and press Cancel while it says Importing. You get
   an info toast, the lane stays Claude, and `$t\sb\config\keitora\keitora.toml` is unchanged.
4. **Transfer Codex → Claude and the handoff.** On the Codex lane, choose Transfer to Claude. The pane
   restarts on the fake Claude. About a second after the lane reads idle, the handoff summary appears
   in it as one echoed line. Then try the same on a lane running the generic `keitora-fake-agent.cmd`:
   nothing is typed, and the handoff file stays under `$t\sb\transfer\`.
5. **Switch.** On a Claude lane, choose Switch to Antigravity. The pane restarts fresh, with no resume
   argument.
6. **Drive.** In a second PowerShell, point the CLI at the sandbox only:
   `$env:KEITORA_HOME="$t\sb\home"; $env:KEITORA_CONFIG_HOME="$t\sb\config"`. Then, from a sandbox
   worktree, run `keitora drive <other worktree>` (the repo's `keitora` CLI). Within about 3 s the
   driven lane shows the drive badge, and its running pane shows the DriveBanner. Click Pause, Resume,
   Take over and Release, and check that `keitora drives` agrees after each.
7. **Drive requests.** Run `keitora drive read <worktree> --lines 20`: it prints the pane's last lines.
   Run `keitora drive send <worktree> "hi" --wait`: it exits 5 with "Refused send …", the expected
   answer, because this app doesn't run `send`, `reset`, `wake` or `swap` yet. Clear the two variables
   afterwards.
8. **Agent update.** The agent update banner reflects the sandbox's Codex (the fake, found through
   the npm tree) and the check's answer. Its button is still a stub: the update dialog and its
   stop, run and restart belong to the settings drawer (#95). So the run, stop and restart are covered by
   tests here, not by this UI. Those tests type the vetted `npm\npm.exe install -g @openai/codex@latest`
   line into a sandbox pane and nothing else.
9. Finish with the snapshot compare from Part 1. It must report unchanged.

**What Part 1 touches:** `$t` only, the sandbox's server and Job, and the fakes' record files in
`$t\sb\bin`.

### Part 2: owed after a separate live-home task (not run by this branch)

These checks need a real Claude and Codex, so they wait for the live-home follow-up. That follow-up
lets the flow guard accept your real CLIs, and only behind its own sign-off. Steps owed to you then:
1. Transfer a real Claude conversation to Codex in a scratch worktree, and check that Codex resumes it.
2. Transfer back, and check that the summary lands only once Claude is ready (this app has no engine
   idle yet).
3. Run a real agent update from the update dialog once it exists (#95), with your sessions stopped
   first on Windows.
4. Check that a real Codex's update screen raises the pane hint.

**Rollback:** close the app (its Job stops the sandbox server), then delete `$t`.

- [ ] Flows Part 1 done; the compare was unchanged.

## Sign-off

- [ ] Part 1 done; the compare was unchanged.
- [ ] I authorize the Part 2 follow-up (live home with managed terminals, behind
      `KEITORA_GPUI_LIVE_HOME=signed-off`).
