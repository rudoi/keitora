# 0191 — GPUI macOS parity: the login PATH, the app menu and the Dock badge

## What's missing (checked)

1. **The login-shell PATH.**
   - A Finder- or Dock-launched app gets launchd's minimal `PATH` (`/usr/bin:/bin:/usr/sbin:/sbin`).
   - The managed keitora-herdr server is spawned with the app's environment
     (`gpui/terminal/src/managed/unix.rs` `RealOps::spawn` → `ManagedHome::command`), so it and
     every shell in it inherit that `PATH`.
   - `claude`, `codex`, `gh`, `node` and anything from Homebrew or `~/.local/bin` aren't found.
   - The Tauri app gives every herdr call `keitora_tasks::unix_spawn_path()`: the login shell's
     PATH, then the usual extra dirs, then the process's (`src-tauri/src/backend/herdr/env.rs`).
   - The real backend's agent launches are sandbox-only, on Windows, so they're out of scope.
2. **The app menu.** GPUI sets none, so a Mac has no menu bar items, no Cmd-Q, Cmd-H or Cmd-M,
   and no "Check for Updates…". Tauri's macOS menu is:
   - **App:** About, Check for Updates…, Services, Hide, Hide Others, Quit
   - **File:** Close Window
   - **Edit:** Undo, Redo, Cut, Copy, Paste, Select All
   - **View:** Enter Full Screen
   - **Window:** Minimize, Zoom, Close Window
3. **The Dock badge already works** (`shell/badge.rs`, `NSDockTile.badgeLabel`). Two gaps:
   - its header comment says "GPUI has no dock badge yet";
   - it caps at "9+", while React/Tauri show the full count on macOS (`setBadgeCount(count)`).
     The "9+" cap is the Windows overlay icon's, which has room for two characters.

## Design

- **PATH:**
  - `ManagedHome` gains `with_spawn_path(Option<String>)`, applied as `PATH` on the Serve
    call only (the server and its panes; the CLI calls don't need it).
  - On Unix, `focus::managed::begin`'s thread resolves it with
    `keitora_core::agent_updates::version::base_spawn_path()` before `ensure`. The login shell
    runs once per process, cached, never on the UI thread.
  - A server adopted from an earlier launch keeps its own `PATH` until it is next replaced. A
    pane can't be handed an env on this server.
- **The app menu** (`gpui/app/src/app_menu.rs`):
  - `menus(app_name)` builds Tauri's items, minus About (GPUI has no About panel). It's pure
    and tested on every platform.
  - `install(cx)` on macOS sets the menus, registers global handlers and binds the shortcuts:
    Cmd-Q, Cmd-H, Cmd-Alt-H, Cmd-M, Cmd-W, Ctrl-Cmd-F.
  - **Quit and Close Window** go through the window's close guard (`shell::close`), so the "stop
    sessions?" question still asks. The last window closing quits, as now.
  - **Check for Updates…** runs the updates store's manual check (`UpdatesStore::check`), which
    shows its result.
  - **Edit** uses the text inputs' own actions with `OsAction` roles, so it's enabled in a text
    field.
  - **Hide, Hide Others, Minimize, Zoom and Full Screen** use GPUI's App and Window calls.
- **The badge:** `badge::label` takes the platform. macOS shows the full count; Windows keeps
  "9+". The stale comment goes.

## Verify

- Windows unit tests: the menu's structure and labels, the handlers (Check for Updates asks
  the backend; Quit asks the close guard), the Serve call's PATH, and the badge labels.
- `pwsh scripts/cross-check.ps1 -Target macos` and `-Clippy`: macOS type-checks and lints from
  Windows.
- The human's hands-on Mac run (`plans/0107-gpui-macos-linux/smoke.md`) gets the menu and PATH
  items.

## Quality pass (`/code-review high` and `/simplify`)

The first code review stopped on an API error; the re-run reviewed the change with the
simplify fixes in.

Fixed:
- **The menu's window actions did nothing** (code review, important). A menu item or shortcut
  dispatches to the window in front, and runs while that window is being updated. So Quit,
  Close Window, Minimize, Zoom and Full Screen couldn't update it, and failed silently. They
  now defer until it's done. A test dispatches Quit and Close Window to a guarded window: they
  ask while sessions run, and close when none do.
- **The login shell runs only to start a server** (code review, important; simplify). A
  status or stop never asks for it (tested), and adopting a running server never runs it.
- **A slow or stuck login shell can't hold the window back** (code review, important). The
  lookup waits at most 3 s; past that the server keeps the app's `PATH`, and the lookup
  finishes in the background, cached for the next start.
- **Check for Updates… waits its turn** (code review, important): not while unsupported, an
  update is underway, or a check runs, as Settings' Check now. The rule is the model's
  `check_allowed`, tested.
- **Close Window closes the window in front**; Quit asks every window (code review, nit).
- **The badge's platform is chosen where the Dock code is**, and the model takes it as an
  argument (simplify).

Noted, not changed:
- **A running server keeps the `PATH` it started with** until it's replaced; the smoke step
  says to quit an old one first.
- **Edit's items are the text fields' actions.** A terminal pane copies and pastes with its own
  keys, so they may be greyed out there; to check on the Mac.
- **The View item always reads "Enter Full Screen"**, and AppKit may add its own; to check on the
  Mac.
- **The window-guard loop isn't shared with the update quit's.** That one drains the list, so
  sharing it would complicate both.
