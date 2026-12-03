# 0189 — GPUI first-run migration from the Tauri app

Scope: code only. Built and active only in the `main-identity` build (plans/0188), which installs
over the Tauri Keitora as "Keitora" (`com.keitora.dispatch`, `%LOCALAPPDATA%\Keitora`).

## Goal

On the first start of the installed main-identity app, carry over what the Tauri app left
behind, so the user lands in the GPUI app on their real projects with their look, their
conversations and working agent hooks, without anything of the Tauri app being changed or lost.

## Where things are (verified)

| What | Tauri (source) | GPUI main identity (target) |
|---|---|---|
| Keitora home | `<KEITORA_HOME>` else `~/.keitora` (`keitora_tasks::keitora_home`) | unchanged, shared |
| Registry | `<KEITORA_CONFIG_HOME>\keitora\keitora.toml` else `%APPDATA%\keitora\keitora.toml` | unchanged, shared (read only here) |
| Resume DB | `<keitora home>\herdr\resume.db` (`HerdrEnv::resume_db_path`, a `keitora_tasks::LocalStore`) | `<data>\live-herdr\herdr\resume.db` (`LiveShellLayout::herdr_home`, the #177 `ResumeStore`) |
| Webview prefs | Windows: `%LOCALAPPDATA%\com.keitora.dispatch\EBWebView\Default\Local Storage\leveldb` (WebView2 default user-data folder under the Tauri identifier; nothing in `src-tauri` overrides it). macOS: WKWebView store under `~/Library/WebKit/com.keitora.dispatch/WebsiteData` | `<data>\state-live.json` (the real-projects run) and `<data>\state.json` (the demo-data fallback) |
| Data folder | — | `shell::identity::data_dir`: `%LOCALAPPDATA%\com.keitora.dispatch` (the same folder that holds `EBWebView`, which is never touched) |
| Preview data | `%LOCALAPPDATA%\com.keitora.gpui-preview` (or `<XDG state>/com.keitora.gpui-preview`) | — |
| Session hooks | `.claude\settings.local.json`, `.codex\hooks.json` per worktree; Antigravity's global hooks file | same files, rewritten by the existing writer |
| Stock herdr | the Tauri app's server, home `<keitora home>\herdr`, socket `config\herdr\herdr.sock` | the GPUI app runs its own bundled keitora-herdr in `<data>\live-herdr` |

**`keymap.json` is not key bindings.** `<keitora home>\herdr\keymap.json` is the Tauri herdr
backend's `SessionKey -> pane` map (`src-tauri/src/backend/herdr/keymap.rs`): pane and terminal
ids on the Tauri app's own server, a generation counter and a recovery set. The Tauri app has no
user-customisable bindings: `src/lib/keybindings.ts` is a hardcoded table, and the GPUI keymap
(`gpui/model/src/keymap.rs`) is the same table with the same defaults. So there is nothing to map,
and the file is skipped (see the table). If custom bindings are ever wanted, that is a feature for
both apps, not a migration.

## Import table

Every row reads the source and never writes it. "Absent" means the key or row doesn't exist in the
target yet: **data already in the GPUI store always wins.**

| Item | Source path per OS | Target | Mapping | Conflict rule | Skipped, and why |
|---|---|---|---|---|---|
| Resume rows | both: `<keitora home>/herdr/resume.db` (+ `-wal`) | `<data>/live-herdr/herdr/resume.db` through `ResumeStore::import` | Every row of `resume_list()`, key (resolved project name, worktree) as is (both stores key the same way). A live id is stored with its own source, `agent_present` and `observed_at`, and its cleared id, through `LocalStore::resume_import` (one `INSERT … ON CONFLICT DO NOTHING`, so a row lands whole or not at all), so a fresh start the user asked for in Tauri stays asked for. A row that fails is logged and the others still come over. | A key the GPUI store already has is kept, untouched. | The source is copied (db and `-wal`) into a scratch folder in the data folder and opened there, so SQLite never takes a lock or checkpoints the Tauri file. The scratch folder is emptied first (a killed run's stale `-wal` would be replayed over a fresh copy). A copy or open failure (corrupt DB) skips the step and logs it. |
| Theme | Win: WebView2 LevelDB key `keitora.theme`; mac: WebKit `ItemTable` key `keitora.theme` | `theme` | String, kept only if `ThemeMode::parse` accepts it (same values in both apps). | Present key kept. | An unknown value. |
| Terminal font size | `keitora:termFontSize` | `termFontSize` | String number, clamped with `font_size_from_stored` (same 8–32 range). | Present key kept. | Not a number. |
| Board "show done" | `keitora.board.showDone` | `boardShowDone` | `"1"`/`"0"` to a JSON bool. | Present key kept. | Any other value. |
| Inspector collapsed | `keitora:inspectorCollapsed` | `inspectorCollapsed` | `"1"`/`"0"` to bool. | Present key kept. | Any other value. |
| Diff side-by-side, hide whitespace | `keitora:diffSbs`, `keitora:diffHideWs` | `diffSbs`, `diffHideWs` | `"1"`/`"0"` to bool. | Present key kept. | Any other value. |
| Rail open groups | `keitora:railExpanded` | `expanded` | JSON list of registry keys (same registry), checked with `is_stored_expanded`. | Present key kept. | `null` or not a list of strings. |
| Debug flag | `keitora:debug-wheel` | — | — | — | A developer flag, not a setting. |
| `keymap.json` | `<keitora home>/herdr/keymap.json` | — | — | — | It is the Tauri server's pane map (above), meaningless to another server. |
| Preview settings | `<preview data>/state-live.json` → main `state-live.json`, `<preview data>/state.json` → main `state.json` | same keys | Raw JSON values of `theme`, `termFontSize`, `terminal.send_f6`, `updates.auto_check`, `terminal.snapshot_history_rows`, `boardShowDone`, `inspectorCollapsed`, `diffSbs`, `diffHideWs`, `window`. Runs **after** the Tauri prefs, so it only fills keys Tauri didn't have (the GPUI-only ones, the window placement). | Present key kept. | `preview.json` (permissions follow the main-identity default below, not the preview's opt-ins), `expanded` (the Tauri value is the user's daily one), logs, `updates/`, `live-herdr/` (the preview's own server and resume store: its conversations are the preview's lanes' and not worth merging), the instance lock. |
| Permissions | — | — | Nothing written: the main build grants every permission by itself (see below). | — | `preview.json` (the main build never reads it). |
| Hooks | every worktree of every registered project, plus the global Antigravity file | the same files | The live-launch fill path (`hooks::fill_checked`, shared with `fill_for_launch`): `keitora_core::hooks::fill::fill_worktree_hooks` with `replace_gone`, so a missing Keitora entry is added and one naming a gone `keitora` (the replaced Tauri install's) is replaced at once, with the binary the hook writer's `bin_sources` resolves under `HookPolicy::RealProjects` (the app's shipped CLI, `keitora` on PATH, the `[cli].path` override). An entry naming a live `keitora` is kept, as the writer always does. The global Antigravity file comes along with Antigravity worktrees; when none runs Antigravity, an existing file is filled alone (`fill::fill_antigravity_file`) with the registry-level override only. Every other entry and key is kept. | — | Worktrees whose folder is missing (no folder is ever created). The Antigravity file when `KEITORA_HERDR_NO_INTEGRATION` is set. The Tauri app's per-launch Claude settings file under the Keitora home (a Tauri-only fallback, read only here). |

### Reading the webview store

- **Windows (WebView2, LevelDB).** A small read-only reader in `backend-real` parses the folder's
  `*.log` files (write-ahead log: 32 KiB blocks, full/first/middle/last records, write batches)
  and `*.ldb`/`*.sst` tables (footer, index block, data blocks with prefix-compressed keys,
  uncompressed or Snappy blocks, decoded by a ~50-line Snappy decoder; no new crate). The newest
  sequence number per key wins, and a deletion hides older values. Chromium's localStorage keys
  are `_<origin>\0<enc><key>` and values `<enc><bytes>`, `enc` 1 = Latin-1, 0 = UTF-16LE. Only the
  Tauri origins (`http://tauri.localhost`, `https://tauri.localhost`) and only the keys above are
  read. Files are read with Rust's default share mode and never opened for writing; nothing is
  copied. A file that doesn't parse is skipped and logged, and the others still count.
- **macOS (WKWebView, SQLite).** Every `*.localstorage` and `localstorage.sqlite3` under
  `~/Library/WebKit/com.keitora.dispatch/WebsiteData` (depth-limited) is copied to scratch and read
  from `ItemTable(key, value)`, values UTF-16LE. Only the app's origin: an older store's file name
  (`tauri_…`), a newer one's `origin` file naming `tauri`. The most recently changed store (the
  file or its `-wal`) wins a key.
- **Reliability decision.** Only these documented formats are read. If Chromium or WebKit change
  them, the step reads nothing and logs it; the user gets defaults, which is the same as no
  migration. CRC checks are not verified (a corrupt block fails bounds checks and is skipped).

## The stock herdr server: leave it running

The Tauri app's herdr server outlives the app, and its panes may hold live agent sessions. The
migration **never stops, restarts, or adopts it**, and makes no herdr call at all:

- Stopping it would kill agents mid-turn; adopting it would mean driving a stock herdr the GPUI app
  wasn't built for (it runs its own patched keitora-herdr) and taking over panes it didn't create.
- The GPUI real-projects run already coexists with it: its live gate keeps any worktree the
  user's Keitora server still runs out of the GPUI lanes, so no worktree gets two agents. When the
  last Tauri pane ends, that worktree becomes a normal GPUI lane.
- The migration only notes, by a passive file check (`<keitora home>/herdr/config/herdr/herdr.sock`
  exists; no connection), that a server may still be running, and logs that it was left alone. The
  probe is injected, so tests use a fake.
- Stopping an idle server later is a separate, user-initiated action (deferred).

## Permissions default

All on in the main identity, none of it the migration's job any more. The human's "all on by
default" decision landed on trunk while this was in flight (`real_projects::Build`): a plain
launch of the installed main build runs the real projects without reading `preview.json` and
grants every permission (`LiveOptIns::all()`: real projects, edit projects and settings, edit
tasks, live agents, drive agents), and Settings hides the Preview switches. So the migration
writes no `preview.json` and never carries the preview's (whose switches were off). A test pins
that the main build's opt-ins are all on with nothing stored. The preview identity is unchanged:
everything stays opt-in, and the migration never runs there.

The herdr decision still holds with the main build's new live gate (`GatePolicy::AfterCutover`):
a stock herdr that is provably down leaves a lane clear, and a running one with a pane in a
worktree still keeps that worktree out of the lanes.

## When it runs

- Compiled to a no-op unless `cfg(feature = "main-identity")`; the call site in `main` is under the
  same `cfg`. A test in the default (preview) build pins that `first_run::at_start` writes nothing.
- Only for a plain launch (no arguments: the Start-menu shortcut, the updater's relaunch) of the
  installed build (`real_projects::installed`), into the app's own data folder
  (`DataDir::Local`). A `cargo run` never migrates, nor does a throwaway `KEITORA_GPUI_DATA_DIR`
  (it would turn the real-data permissions on and rewrite real hooks).
- The proof-of-concept builds' `state.json` is copied first (`state_file::migrate_legacy`), as
  start-up would: the first run's writes would otherwise stop that copy.
- **Phase A**, before anything is chosen (so the backend opens the imported resume store):
  resume, prefs, preview carry-over, herdr note.
- **Phase B**, once the real-projects launch is chosen: the hooks, through that launch's
  `Home::hook_policy()` (the only place a `HookGrant` is minted), and only when its lanes are up
  (`first_run::hooks_due`). An empty real home (a fresh install or no worktree on disk) keeps
  them pending, and a start that fails opens the start-failure window and exits before phase B,
  so they stay pending too; the next start that opens the real projects runs them. Phase A has
  already run by then (it must precede the backend opening the resume store); it is data-only,
  absent-only and idempotent, so a failed start loses nothing.

## Failure and idempotency model

- **Marker.** `<data>/first-run.json`: format version, when, and each step's outcome; `hooks` is
  `pending` until phase B ran. With the marker present and nothing pending, the migration does
  nothing. Deleting it re-runs everything safely.
- **Re-run safe.** Every write is "absent only" (state keys, permission keys, resume rows) or the
  hook writer's own idempotent replace. Two first starts racing do the same writes.
- **Never clobbers.** See the conflict column. The registry and every `keitora.toml` are read only.
- **Never blocks.** Each step runs under `catch_unwind`; a panic or error is recorded as that step's
  failure and the others go on. Phase A as a whole is wrapped too; any failure falls back to a
  normal start. The marker is written even with failures, so a broken source never runs again on
  every start (delete the marker to retry).
- **Log.** `<data>/first-run.log`, appended, one line per step (the app logger isn't up yet in
  phase A). The summary is also logged as a `first_run_migration` lifecycle event once the logger
  starts.
- **Tauri files are never written.** Read, or copied into scratch and read there. The scratch folder
  (`<data>/first-run-scratch`) is removed afterwards. The one exception is the hook files, which the
  hook writer already owns.

## Code

- `gpui/backend-real/src/first_run/` (new, `pub mod first_run`):
  - `resume.rs`: `import_resume(source_db, herdr_home, scratch) -> Result<ResumeImport, String>`.
  - `local_storage.rs` + `leveldb.rs` + `snappy.rs` + `webkit.rs`: `read_tauri_prefs(source) ->
    Result<TauriPrefs, String>`.
  - `herdr.rs`: `StockHerdrProbe` trait, the passive socket probe, the decision.
  - `ResumeStore::import` in `sessions/resume.rs`.
- `gpui/backend-real/src/hooks.rs`: `rewrite_all(home) -> Result<HookRewrite, String>` (its policy
  from `Home::hook_policy`), looping every worktree through `fill_checked`, the check the live
  launch's `fill_for_launch` already runs (extracted so both share it), plus
  `keitora_core::hooks::fill::fill_antigravity_file` for a global file no worktree reaches.
- `gpui/backend-real/src/launch.rs`: `Launch::home(&self)`.
- `gpui/app/src/shell/first_run.rs` (new): sources (resolved from an injected environment), the
  marker, the log, the steps, the permissions and state-file mapping; `StateFile::has_key` and
  `StateFile::put_if_absent`.
- `gpui/app/src/main.rs`: the two calls under `cfg(feature = "main-identity")`.

## Tests

All on temp folders: a fake Tauri home tree (`KEITORA_HOME`) with `herdr/resume.db`,
`herdr/keymap.json` and a herdr socket file; a registry (`KEITORA_CONFIG_HOME`) with projects and
worktrees carrying Tauri-written hooks naming a gone binary; a LevelDB fixture written by the
tests' own encoder (log and table forms, Snappy and plain blocks) under a fake `LOCALAPPDATA`; a
WebKit SQLite fixture; a fake preview data folder.

- the GPUI store gets the import (resume rows, prefs, preview keys);
- the hooks are rewritten to the GPUI binary, other entries kept, the Antigravity file too;
- the permissions are on (the main build's own opt-ins, with no `preview.json` written);
- the marker makes a second run a no-op (every target byte-identical after it);
- existing GPUI data wins (rows, keys);
- a corrupt source (bad DB, bad LevelDB file, bad JSON) is skipped and logged, the rest imported;
- every Tauri file is byte-identical afterwards;
- the preview identity does nothing (default build) and the main identity runs (`--features
  main-identity` run);
- unit tests for the LevelDB/Snappy reader, the herdr decision (never stops), `ResumeStore::import`.

## Deferred / decisions for the human

- Custom key bindings don't exist in either app; nothing migrated.
- Stopping the Tauri herdr when idle is left to the user.
- The preview's own resume rows and server are not merged.
- macOS WebKit layout is read from documented formats only; a real macOS smoke is owed, as for the
  rest of the main identity.
- Failed steps are not retried automatically (delete `first-run.json` to retry).
