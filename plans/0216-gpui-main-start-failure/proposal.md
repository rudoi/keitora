# 0216 — GPUI main identity: never fall back to the demo data

## The problem

Under the main identity (the installed Keitora after the cutover), every plain launch runs
the user's real projects (#214). When `choose_live_projects` fails, `main.rs` logs
`real_projects_fallback` and opens the demo data. The demo looks like real projects, and
the Preview switches that could turn it off are gone under Main. To the user it looks as
though their data vanished right after the cutover. Two causes:

1. **No lanes (`"none of your registered worktrees is on disk"`).** This is a fresh
   install: a missing registry loads as empty (`UserConfig::load_from`). It can also be a
   registry whose projects have no `keitora.toml` or no worktree on disk. That's a normal
   state, not an error.
2. **A real error:** no data folder, an unreadable registry, a data folder that overlaps a
   project, and so on.

## Design

### A. No lanes is an empty real home, not an error

- **`live_projects_launch`:** with no lanes, it returns the real-projects home
  (`Home::live_projects` with an empty lane list, so the permissions and `real_projects()`
  stay) and no session place. A new `Launch::lanes_pending()` marks it.
- **`focus::sandbox::plan`:** gets a case for that marker, `Plan::None` (no terminal
  server). Every other real-backend managed run with no place is still refused.
- **`RealBackend::with_sessions(home, opener, None)`** builds no session worker, so session
  actions answer `Unavailable`. Add project works (`registry_write`), and the project shows
  in the rail at once.
- **The focus stage:** with no terminal server it shows "Add a project to get started. Its
  terminals open the next time Keitora starts." instead of "no terminal server".
- **Both builds:** this applies to the preview's `live` too. An empty registry is the same
  there.

### B. A real error opens an error window under Main

- **What's chosen:** under `Build::Main`, a failed real-projects start no longer becomes
  `Options::default()`. `main` keeps `start_failure: Some(cause)`. Nothing else is chosen:
  no mock backend, no terminal server, no updater.
- **The window:** after the usual `shell::startup` (single instance, log), the app opens
  one small window, `start_failure::StartFailure`. It shows:
  - the title "Keitora couldn't open your projects";
  - the cause, selectable for copying;
  - **Retry** and **Quit** buttons.

  Later launches hand off to it (`serve_requests`), which brings it to the front.
- **Retry:**
  - It runs the same choice again (`choose_live_projects` with the same inputs) on a
    background thread.
  - If it still fails, the window shows the new cause.
  - If it succeeds, the app relaunches: it spawns its own exe with
    `KEITORA_GPUI_AFTER_PID=<pid>` and quits.
  - The new process waits (up to 10 s) for that PID to exit before taking the
    single-instance name. Otherwise it would hand off to the instance that's quitting, or
    find its pipe still served.
  - The wait is in `shell::instance` (`wait_for_exit(pid, timeout)`, Windows `OpenProcess`
    with `SYNCHRONIZE` plus `WaitForSingleObject`), and runs before `acquire`. The variable
    is cleared from the child's view: it's read once and never passed on to panes.
- **Quit** quits.
- **The preview keeps today's fallback.** There the Preview's Settings can turn the real
  projects off. It now logs and toasts the cause, so it isn't silent either.

## Not changed

- A new project's terminals still need a restart (the lane list is fixed at launch). A
  later change could rebuild the session setup in place.
- **#217:** macOS under Main runs no real projects at all.
- The updater doesn't run in the error window. If a broken release causes the failure, the
  installed app's start-up updater won't fetch a fix until Retry works. That's noted for
  follow-up.

## Verify

- **Backend:**
  - an empty registry (and a missing one) gives a real-projects home with no lanes, no
    session place, `lanes_pending()`, and the edit permission;
  - `plan` gives `Plan::None` for it and still refuses other no-place runs.
- **App:**
  - the decision function (`start_outcome(build, result)`) maps Main plus an error to the
    error window, the preview plus an error to the demo fallback, and Ok to the run;
  - the StartFailure view renders the cause, Retry with a failing re-check updates the
    cause, and Retry with a passing one asks to relaunch;
  - the focus stage's empty-home copy;
  - `wait_for_exit` returns at once for a dead PID and times out for a live one (the test's
    own child);
  - `KEITORA_GPUI_AFTER_PID` is parsed strictly.
- **Validation:** gated fmt, the clippy runs (the workspace, `perf,screenshot`,
  `main-identity`), the macOS cross-check, the main-identity keitora-gpui tests, and the
  workspace tests.

## Refine (adversarial review), taken into the design

- **A fresh install's data folder doesn't exist** when the real projects are chosen
  (`check_data_dir` refuses it before the lanes check). `real_projects::prepare_data_folder`
  now makes the installed app's own folder first. A throwaway one stays the caller's.
- **The error path skips everything a backend needs:** the real-backend choice (no
  `launch::choose` fall-through), the session plan, and the managed server.
- **The single-instance name:** the window takes `StateChoice::Live`, the real projects'
  own name, so later launches hand off to it.
- **The relaunch doesn't wait on a PID.** The fresh copy (`KEITORA_GPUI_AFTER_PID`) retries
  `acquire` every 50 ms for up to 15 s (`shell::retry_while`), and hands off only after that.
  Windows closes the quitting copy's mutex and pipe as it exits. No PID reuse, and Unix
  needs no code of its own.
- **The variable is read and removed first thing in `main`**, before any thread, so no
  editor, git or CLI spawn inherits it. A value naming this process, or one that isn't
  plain digits, is ignored.
- **`sandbox::plan` takes the marker** (`lanes_pending`), read before the launch is
  consumed.
- **Retry runs the same choice as start-up:** `real_projects::choose` (data folder, live
  homes, opt-ins from the store) is shared by both.
- **The relaunch is logged** (`relaunch` lifecycle record), and spawned with no arguments,
  so it's a plain launch again.

Changed from the first draft:
- **The empty home's copy stays on `Terminals::Failed`.** Its stage text is neutral
  (`tx1`), and with no server nothing can overwrite it. A session action answers
  `LANES_PENDING` ("opens the next time Keitora starts") instead of "no private herdr
  server".
- **The preview's demo fallback** stays as it was (logged). Its Settings switch is the way
  out there.
- **The updater isn't in the error window.** Background checks alone install nothing; an
  install goes through the banner. Backlogged as #219.

## Quality pass (`/code-review high` and `/simplify`)

Fixed:
- **The relaunched copy could end up with no single-instance pipe** (code review,
  important). The quitting copy's pipe stays served until its process exits, even after its
  mutex is let go. So the fresh copy now waits for that process to exit first
  (`relaunch::wait_for_exit`: Windows `OpenProcess(SYNCHRONIZE)` and `WaitForSingleObject`,
  15 s), and only then retries the name (for 5 s).
- **The relaunch is spawned detached** (simplify, reuse). The updater's detached spawn is
  now `install::spawn_detached`, shared, so the fresh copy doesn't die with the quitting
  one's console, group or job.
- **The start failure is its own run path, `run_start_failure`** (simplify, altitude and
  efficiency). It replaces four checks threaded through `main`'s backend choice, state
  choice, session plan and window opening. It also skips the updater set-up the window never
  used. The relaunch flag is local to it, not a global.
- **The start failure is logged** (`start_failure` lifecycle record, with each failed
  Retry's cause too). The window also takes the app identity, so it groups under Keitora's
  taskbar icon (code review).
- **"No lane yet" is decided once, by the home** (`Home::lanes_pending`: real projects whose
  lane list is empty). `Launch::lanes_pending` and the backend's "opens the next time
  Keitora starts" answer both read it. So real projects whose terminal server failed keep
  the "no private server" answer, not a restart that wouldn't help (simplify, code review).
- **The empty home's copy also covers worktrees that aren't on disk**, such as an unplugged
  drive (code review).
- **The window's cause can be copied** with a button, as the plan promised (code review).
- **Two doc comments had come apart from their items** (`no_private_server`, `startup`).

Noted, not changed:
- **The empty home still shows through `Terminals::Failed`.** With no source either way,
  nothing opens a pane, and the stage text is neutral. Only the smoke drivers read it as a
  failure, and they never run the installed app's plain launch.
- **`parse_after_pid` is one more digits-only parser** like three private ones elsewhere.
  It's small and its rules differ (non-zero, not our own PID).
- **The cause line is hand-built** rather than `dialog::frame::error_line`: the window
  isn't a dialog.
- **Retry runs the whole choice and drops it,** and the fresh copy runs it again. That's a
  few file reads per click, off the UI thread. Running the identical check is the point.

## Land prep (on gpui-poc 574beb39)

- **Rebase:** one conflict in `launch.rs`. Live agents' `claude_config_dir` handling now
  comes before the empty-home branch, which takes those dirs.
- **The sign-off scan** (`backend-real/tests/signoff_sites.rs`) now has the shared choice,
  `real_projects.rs`, as `choose_live_projects`' one caller, and `main.rs` as the only caller
  of that.
- **Green:** fmt, workspace clippy, keitora-gpui clippy (`perf,screenshot`), keitora-gpui
  clippy (`main-identity`), the whole keitora-gpui suite under `main-identity`, and the full
  workspace tests.
- **The macOS cross-check is red on trunk itself:** `RealBackend::settle_background_reads`
  (from trunk) is called only by Windows-only tests, so it's dead code in the macOS test
  build. Reported. Not this change.
