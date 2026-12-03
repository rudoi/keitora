# 0233 — Main identity: the managed keitora CLI on the panes' PATH, as Tauri does

0231 refreshes an existing managed copy (`%LOCALAPPDATA%\Keitora\bin\keitora.exe`). A fresh
GPUI install under the main identity, with no desktop (Tauri) history, has no copy, so `keitora`
can't be typed in Keitora's own terminals. The human chose to match Tauri exactly: mirror the
CLI into the managed folder without a prompt and put that folder first on the PATH of the panes
the app opens. Nobody's persistent PATH changes.

## What Tauri really does

- `install_keitora_cli` / `keitora_cli_status` (`src-tauri/src/host.rs`) and the prompt
  `src/lib/useKeitoraCliInstall.ts` (Install / Not now, then a `~/.local/bin/keitora` symlink)
  are **unix only**: `locate_keitora_binary` returns `None` on Windows, so the prompt never shows
  there. The GPUI app already has this as `cli_notice::OfferLink`; it stays as it is.
- On Windows Tauri never edits the user's PATH (no `HKCU\Environment` write or
  `WM_SETTINGCHANGE` anywhere in the repo). Its herdr agent panes get
  `PATH = <alias dir>;<agent dir>;<process PATH>` (`backend/herdr/env.rs::pane_env_with`,
  later repeats dropped). The alias dir is `keitora_tasks::windows_keitora_bin_dir()`: memoized
  once per process, it mirrors `bundled_cli(current_exe)` to `<data local>\keitora\bin\keitora.exe`
  when `mirror_is_stale` (length or modified time differ) through `mirror_file`; a failed mirror
  keeps a copy already there (`refresh_alias`), and with none it logs and returns `None`, so the
  pane opens with no alias dir. Its plain shell panes get no `PATH` on Windows.

## What the GPUI app does now

The real-projects panes run on the live shell server (`keitora_terminal::sandbox_server`,
`SandboxServer::create`): every lane shell, boot and restart, agent launch and agent update
pane goes through that one create.

1. **`keitora_terminal::sandbox_server`**:
   - `CliDir`: a folder lookup run once, at the first create that passes its checks (Tauri's
     per-process memo, lazily at the first spawn), and kept for the server's life. A lookup that
     gives no plain `X:\` folder (none, relative, UNC, or holding a `;`) adds nothing.
   - `LiveShellSpec::cli_dir`, accepted only with `LivePanes::Real` (the smoke's inert lanes
     refuse it). The home keeps it with the server's own `PATH`.
   - `create`: past every check and the gate, the folder goes first on the pane's `PATH`: a plain
     shell or update pane gets `<cli dir>;<server PATH>`, an agent `<cli dir>;<agent dir>;<server
     PATH>` (`pane_path_front`, the `agent_pane_path` join: empty entries and later repeats,
     compared as Windows compares paths, dropped, so a folder already listed appears once). The
     caller's env still may not set `PATH`. Without a folder every pane is as before.
   - This goes past Tauri, by the brief: plain shells and update panes get the folder too.
2. **`gpui/backend-real/src/managed_cli.rs`**: `mirror_for_panes(dir, bundled)` is
   `refresh_alias` with the link refusal: refuse when the folder or its parent is a symlink or
   junction; leave a fresh copy alone; otherwise `mirror_file` (rename-aside); on failure keep and
   use a copy already there, else log and give `None`. `pane_cli_dir()` runs it for this build:
   only `managed_dir` (main identity, Windows, absolute `LOCALAPPDATA`, no
   `KEITORA_GPUI_DATA_DIR`) and a shipped CLI (`hooks::shipped_cli`); the preview gets `None`.
3. **`gpui/app/src/focus/sandbox.rs::real_live_host`**: a real-projects spec gets
   `cli_dir: CliDir::new(pane_cli_dir)`; the smoke's inert lanes and sandboxes get none.

Nothing changes the app process's own PATH, the user's PATH, or the registry. The
`--terminals managed` server (opt-in, mock-backed panes, not real projects) is left alone.

## Tests

- `managed_cli_tests.rs` (temp folders, plain bytes): a fresh main-identity folder gets the copy
  with no prompt; a fresh copy is left alone; a stale copy is replaced; a failed mirror keeps a
  copy already there or gives no folder; a junction folder or parent is refused (Windows); the
  preview gets no folder.
- `sandbox_server/tests/live_agents.rs` (fake ops): a lane shell, an agent and an update pane on
  real projects start their `PATH` with the folder, looked up once; a folder already on the
  server's `PATH` is listed once; no usable folder leaves the panes as before and they still open;
  a refused create looks nothing up; the inert home refuses a folder. Sandbox panes are unchanged
  (their existing tests).

## Decisions for the human

- Plain shells, restarts' shells and update panes get the folder too (Tauri's Windows plain
  shells don't), per the brief.
- The folder is looked up once per terminal server, at its first pane, as Tauri does once per
  process. A copy replaced later is picked up by 0231's refresh, not by the panes' lookup.
- A junction or symlink folder is refused (Tauri doesn't check); the panes then open without it.
- The managed folder comes from `LOCALAPPDATA`, as in 0231 (Tauri reads the known folder).

## Validation (2026-12-02, after the rework, rebased onto 07288752)

All at `-j 2`, each run gated on a quiet minute: `cargo fmt --check`; workspace clippy
`--all-targets`; clippy on `keitora-gpui` with `perf,screenshot` and with `main-identity`;
`cargo test -p keitora-terminal` (758 lib + 8 integration, 2 ignored); `-p keitora-ui-backend-real`
(726 lib + 68 integration); `-p keitora-gpui` (1259, 1 ignored); the main-identity filtered
backend-real (39: `managed_cli`, `cli_notice`, `health`) and model (26: `brand`) tests. No
failures.
