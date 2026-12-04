# Prototype: start the installer just before exit (V1, V23)

Branch `prototype/updater-spawn`, code in `plans/0111-gpui-updater/prototype/` (a standalone
throwaway crate, not a workspace member). Verdict: **the order works.**

- `parent` stands in for the app: it holds an exclusive lock on a file (as the instance lock is a
  held handle), spawns `fake_installer` with `/P /R /NS` and
  `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`, then calls
  `process::exit(0)` at once.
- `fake_installer` records its arguments, waits until it can open the lock file exclusively (the
  parent is gone), sleeps 300 ms and records when it finished.

Results (Windows 11, run from the agent's shell):

| Run | Spawn | Installer saw | Parent's lock | Installer outlived the parent |
|---|---|---|---|---|
| with breakaway | refused (the shell runs inside a job that forbids breaking away), **retried without it**: ok | `["/P", "/R", "/NS"]` | already released when it first looked (0 ms) | yes (finished 300 ms after starting) |
| without breakaway | ok | `["/P", "/R", "/NS"]` | already released (0 ms) | yes |

Findings:
- The breakaway flag can be refused; the retry without it must stay (V23). A detached child
  survives its parent's exit in either case here.
- The parent's exclusive handle is not inherited by the child (std opens files non-inheritable),
  so the instance lock is free by the time the installer runs; spawning and exiting at once
  leaves no window where both run with the lock.
- Not answerable without running the real NSIS installer (owed to the human's smoke): whether
  `/NS` stops the Start-menu shortcut write (V17), and `/R`'s relaunch.
