# 0185 — GPUI app logging

## Goal

The GPUI app installs no logger today. The `log::` records from keitora-core, keitora-tasks,
the real backend and GPUI itself go nowhere, and a panic in a release build (no console)
leaves no trace. Port the Tauri app's logger (`src-tauri/src/logging.rs`) to the GPUI app.
It writes a rotating log file, installs a panic hook and records a few lifecycle events.

## Decisions

### Where the file goes: beside the run's state file, not `~/.keitora/logs`

The Tauri app writes `<KEITORA_HOME>/logs/keitora.log`. The preview doesn't write there,
even under its own file name, while both apps run side by side:

- The preview identity (`shell::identity`, ADR 0002) promises the app never writes under the
  live Keitora home. A data folder inside it is refused. A log in `~/.keitora/logs` would be
  the one exception.
- A sandbox run or a dev build with `KEITORA_GPUI_DATA_DIR` would log into the user's real
  home. Its records would mix with the installed preview's, and dev runs would rotate the
  installed preview's files.
- Two apps rotating files in one folder is safe only while their file names never collide.
  That holds for a fixed file name. It doesn't hold for every future file, like crash dumps.

So the log folder is `logs/` beside the run's state file, which `shell::plan` already picks. `Plan`
and `Startup` gain `logs: Option<PathBuf>`, set exactly when `state` is:

| Run | State file | Log file |
|---|---|---|
| plain (mock) | `<data>\state.json` | `<data>\logs\keitora-gpui.log` |
| real projects / `live` | `<data>\state-live.json` | `<data>\logs\keitora-gpui.log` |
| `sandbox DIR` | `<sandbox>\gpui-state.json` | `<sandbox>\logs\keitora-gpui.log` |

`<data>` is `%LOCALAPPDATA%\com.keitora.gpui-preview` for the installed preview. For a dev or
mock run it's `KEITORA_GPUI_DATA_DIR`. A plain run and a real-projects run of the same build
share one log file. Each start line names its mode, so they stay apart in the log.

The file name is `keitora-gpui.log`, distinct from `keitora.log`. If the preview ever moves
into the shared home at cutover, the name still won't collide. Revisit the folder at
cutover, not now.

### Which runs write the file

Only a run that persists (`plan.state` is `Some`) writes the file: the app itself (plain,
`live`, `sandbox`). Screenshot, perf, smoke and session-smoke runs are console runs that
already report on stderr. They log to stderr only, so a test or perf run never appends to
the installed preview's log. A run with no data folder also logs to stderr only.

### Filter

`RUST_LOG` when set, else `warn,keitora=info`. GPUI's own crates log at `info`, so they would
bury our records. Their warnings and errors still pass. The `keitora` directive is a prefix,
so it covers `keitora_gpui`, `keitora_core`, `keitora_tasks` and `keitora_ui_*`. The
`lifecycle` target always reaches the file at `info` and above, whatever `RUST_LOG` says, as
in the Tauri app.

### Port, don't share

The code is copied into `gpui/app/src/logging.rs`:
- `RotatingFile`: 5 MiB cap, 4 rotated files, a retry backoff after a failed rotation.
- `format_line`.
- The tee logger.
- The panic hook.

The only change is a file name and folder passed in rather than a global. Moving
`RotatingFile` into keitora-core for both apps would touch the Tauri app, which retires at
cutover. That goes to the backlog.

New deps on `keitora-gpui`: `log = "0.4"`, `env_logger = "0.11"` (already in Cargo.lock),
`chrono = "0.4"` (already in the workspace, for the UTC timestamp).

### When it starts

`logging::init(dir: Option<&Path>)` runs right after `shell::startup`. By then the run's
state file is known and a second launch has already handed off and exited. Earlier failures
(bad arguments, a refused sandbox) are console errors before any window and stay
`eprintln!`.

A real-projects launch that falls back to the demo data happens before init. Its reason is
kept and logged as a lifecycle event once the logger is up. That event is what a user
debugging "my projects didn't show" needs.

A panic before init gets Rust's default hook (stderr) only. That window covers argument
parsing and home choice, with no GPUI yet.

### Lifecycle events (target `lifecycle`, `key=value`)

- `start version=… pid=… mode=mock|live|sandbox|real-projects view=… log_dir=…`
- `real_projects_fallback reason="…"` when the setting couldn't start the real projects.
- `window_open_failed error="…"`
- `exit` when `run` returns. Plus `update_install` when a staged installer is started on the
  way out.
- `panic: {info}` (level error, from the hook, which then calls the previous hook).

## Tests (red first, `gpui/app/src/logging.rs`)

Ported from the Tauri tests, against temp dirs only:
- rotation at the cap;
- keeping N files;
- reopening an over-cap file rotates it;
- a failed rotation backs off;
- lines are escaped;
- a lifecycle record reaches the file through an `Off` or `Warn` inner filter;
- other records honor the filter.

New tests:
- `log_dir` for each `StateChoice` (folder beside the state file, `None` when the run doesn't
  persist);
- the default filter string;
- the format of the `start` record.

`init` itself (global logger, panic hook) isn't called in tests. Tests build the logger
struct directly, as the Tauri tests do.

## Out of scope / backlog

- Share `RotatingFile` between the Tauri and GPUI apps (keitora-core).
- Turn the app's ~78 `eprintln!` runtime warnings into `log::warn!`. Many are console
  messages for a dev run and want reviewing one by one.
- A "show logs" entry in Settings or the help menu.

## Refine (adversarial review)

Changed by the review:
- **One file per build and mode.** A dev build without `KEITORA_GPUI_DATA_DIR` resolves the
  installed preview's folder (only `real_projects::data_folder` checks for an installed
  build). Its instance name differs, so it runs beside the installed app. Several processes
  rotating one file churn its history, because each tracks only its own size. The name now
  carries the mode and, for a dev build in the installed folder, `-dev`:
  - `keitora-gpui.log`
  - `keitora-gpui-live.log` (real projects / `live`)
  - `keitora-gpui-dev.log`
  - `keitora-gpui-dev-live.log`

  A sandbox (`gpui-state.json` in its root) and a `KEITORA_GPUI_DATA_DIR` run use the plain
  names in their own folders. The table above reads with these names.
- **The rail-only dev view logs to stderr only.** It persists but takes no single-instance
  lock, so it could share a file with the app.
- **`exit` is recorded from `cx.on_app_quit`.** On macOS, `quit` terminates inside the
  platform, so `run` never returns. `update_install` (Windows: the installer starts after
  `run`) stays after `run`.
- **A refused sandbox terminal host** (after init, before any window) is also a lifecycle
  record. Without one, a release build would leave no trace of it.
- **`KEITORA_GPUI_LOG`, not `RUST_LOG`.** A user's `RUST_LOG=debug`, meant for other tools,
  would otherwise fill the installed preview's 5 MiB files.
- **The panic record uses `try_lock`** while the thread is panicking. A panic raised while the
  file lock is held can't deadlock.

Confirmed fine:
- No chosen folder lands in the live home. `KEITORA_GPUI_DATA_DIR` inside it is refused, a
  sandbox root is checked by the live-path check, and the live home's own state goes to
  `<data>\state-live.json`.
- `keitora` prefix-matches every `keitora_*` target.
- `max(Info)` lets lifecycle records through.
- No profile sets `panic = "abort"`. The hook runs before any abort, and the line is written
  unbuffered.
- Two runs of one build in one mode (two dev builds without the env var) can still share a
  file. Rename works on Windows, since std opens files with `FILE_SHARE_DELETE`, so the cost
  is only churned history. That's accepted.

`chrono` is per-crate (keitora-core, backend-real) and already in Cargo.lock, not a workspace
dependency.

## Quality pass (`/code-review high` and `/simplify`)

Fixed:
- **Only the lock's holder writes the log** (altitude). `shell::plan` picks the file beside the
  state file, and `startup` keeps it only when the run holds the single-instance lock. A
  development build in the installed folder names its file after its lock
  (`keitora-gpui-dev-<8 hex>.log`), so two builds from different worktrees never share one.
  This replaces the rail-only special case and the bare `-dev` name. Plan tests cover each
  home, a dev build and the lock-less runs (code review: the wiring had no test).
- **A panic on another thread is written** (code review, important). `try_lock` dropped it on
  any contention. A thread-local "writing" flag now skips only a record raised inside this
  thread's own write; everyone else waits for the lock, and a poisoned lock still writes.
- **macOS update records** (code review, important). `update_install` / `update_install_failed`
  come from one `updates::start_committed`, which the Windows exit path and macOS `run_now`
  both call.
- **Rotation** (code review, pre-existing in the Tauri logger):
  - A shift that fails gives up before `.1` is overwritten.
  - A reopen that fails puts the file back rather than writing into `.1`.
  - The unused `keep == 0` branch is gone.
- **The start record** says `log_file=none` and prints to stderr when the file couldn't be
  opened, and it carries `view=`.
- **Lifecycle values** are bare only when they are plain characters. Anything else, including
  every Windows path, a tab or a quote, is quoted the same way.
- Simplify:
  - The mode lives on `StateChoice::mode` and comes back in `Startup`.
  - `Place` became a `PathBuf`.
  - `start_record` was folded into `init`.
  - The module's constants are private.
  - `write!` builds the record.
  - One `match` in `init`.

Skipped:
- **Lifecycle records on stderr in place of the `eprintln!` beside them**, and a logger
  installed before arguments are parsed. Both change the console output of every refusal.
  They belong with the backlogged move of `main.rs`'s `eprintln!`s onto `log`.
- **Cheaper per-record formatting** (a reused buffer, a `BufWriter`). The volume is a few
  records a second at most, and the unbuffered line is the crash guarantee.
- **`written = 0` after a rotation.** The size is read back because another process (the
  accepted two-dev-builds case) may have written the new file already.
