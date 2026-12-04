# Evidence: background attention on the real backend (sandbox)

`session-smoke.json` is the report from the guarded sandbox run
(`plans/0103-gpui-real-terminals/e2e.ps1`) on the final, rebased code (`gpui-poc@b4f81087` plus
this branch). It was a debug `perf` build running `--backend real --sandbox --terminals managed`
on the sandbox's own Job-scoped keitora-herdr.

## All 18 steps passed

- The #103 session steps: launch, terminate, launch again, restart, with an echo after each
  launch (11.9 / 12.5 / 11.4 ms).
- **`background_attention`** (2.7 s), the new step:
  - With OS notifications on, it launched `other-proj/other-proj`, a project that isn't the
    active one.
  - It waited until the rail's overview showed that lane `idle` with its agent `starting`.
  - It wrote `waiting` into that lane's hook row, at the task DB path the backend reports.
  - The app posted exactly one notification for the lane, as a background one: "Keitora —
    other-proj/other-proj".
- **`background_off`** set notifications back to how they were and dismissed the toast.
- Stop-all and the server's stop: its PID was gone and its Job empty.

## Live state

- **The live herdr server:** same PID and start time before and after.
- **`gpui-live-snapshot` compare:** "live servers, the Keitora home and herdr folders unchanged"
  (`snapshot-compare.txt`).
- **Live `*.db`/`*.toml` hash diff:** one file differed, `%USERPROFILE%\.keitora\herdr\resume.db`.
  It wasn't this run:
  - Its last write (21:28:35 local) came during the before-hash pass (21:23–21:31), before the
    sandbox existed (21:32:02) and before the app ran (21:32:06–21:32:19).
  - It is the live Tauri Keitora's resume store, and its WAL kept moving after the run (21:39).
  - Nothing in `gpui/` or `keitora-core` opens it.
  - An earlier run of the same flow (on the commit before the review fixes) had zero live file
    changes.
- **Guard note:** each hash pass takes about 8 minutes on this machine, so the user's own
  Keitora writing during a pass shows up as a change. A tighter guard would hash only the
  sandbox-adjacent files, or read the WAL checkpoints. That is left for the next E2E owner.

The OS toast posted by the run named only the sandbox's placeholder project. The run wrote
nothing outside its temp folder except the Windows notification registration (HKCU AUMID),
which already existed with the same value.
