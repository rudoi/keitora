# Research: the seam a plain-Rust self-updater plugs into (GPUI app)

Read-only survey of `gpui/` (app, backend, backend-real, model, bundle) and of the
Tauri updater it ports. Paths are repo-relative; `file:line` is at the time of writing.

## TL;DR

- **The UI side is done.** The banner, the one `UpdatesStore`, the reducer, the copy and
  the install flow (download, then apply, then quit-for-update) are ported and tested
  against the mock. The updater implements the four `Backend` update methods plus two
  events, and replaces the quit-for-update stub with a real exit and relaunch.
- **The real backend answers `Unavailable`** for all four methods (`not_yet("the app updater")`),
  and a test pins that. **The app runs on the mock backend by default** (`--backend real`
  is opt-in), so an updater that lives only inside `RealBackend` never runs in a default
  launch. Decide where the updater lives (see "Open decisions").
- **There is no HTTP client in the GPUI app's dependency tree.** `gpui-pre-http-client` is
  only a trait plus fakes, and its reqwest copy is wasm-only. `reqwest 0.13` comes from the
  Tauri app, and `ureq 2` comes from `cargo-packager` in the bundle crate.
- **The release-side naming exists:** `KeitoraPreview_<v>_x64-setup.exe` and
  `KeitoraPreview.app.tar.gz`, each with a `.sig` from the Tauri channel's minisign key.
  The discovery and verification logic to port is in `src-tauri/src/updater/`.
- **There is no settings page yet** (the settings drawer task). `UpdatesStore::check` and
  `state()` are waiting for it. The auto-check toggle is in the live `keitora.toml`
  `[updates] auto_check`, which the preview must not write.

---

## 1. The update banner and its seam

### Model: `gpui/model/src/updates.rs` (pure, ports `src/lib/updates.ts`)

| Item | Line | Notes |
|---|---|---|
| `UpdateStatus` | 15 | `Unchecked \| UpToDate \| Available{version, notes, release_url, published_at} \| Failed{message} \| Unsupported`; serde `tag = "type"`, snake_case (the Tauri wire shape) |
| `UpdatePhase` | 33 | `Idle \| Downloading \| Ready \| Applying` |
| `UpdateProgress` | 42 | `{downloaded, total: Option<u64>}` |
| `UpdateSnapshot` | 49 | the `update_status` seed: status, phase, progress, `current_version` |
| `UpdateStatusEvent` | 58 | `updater://status`: flattened status + `manual` |
| `UpdateProgressEvent` | 66 | `updater://progress`: phase, downloaded, total |
| `UpdatesState` | 74 | status, phase, progress, `checking`, `installing`, `error`, `dismissed_version`, `current_version` |
| `UpdatesAction` / `reduce` | 106 / 118 | Seed, Status, Progress, Check{Start,End}, Install{Start,End}, Dismiss; a late seed never overwrites fresher event state |
| `is_busy` | 199 | `installing` or phase Downloading/Applying. `Ready` alone is **not** busy: it is where a failed apply parks for a retry |
| `UpdateBanner` / `banner_of` | 216 / 227 | shown only for `Available` and not dismissed. Text: "Keitora {v} is available. Your sessions keep running." or "Update failed: {e}" |
| `install_label` | 260 | "Restarting…" (Applying, or Ready while installing), "Downloading {pct}%…", "Retry", "Install & restart" |
| `format_progress` | 280 | percent when the total is known and non-zero, else bytes |
| `toast_for` | 291 | only `manual` checks toast (up to date / failed / unsupported) |
| `install_update` | 305 | download, then apply; a failed download skips the apply |
| tests | 376–804 | reducer, banner, labels, toasts, install ordering; **wire round-trip tests at 757–804** pin the JSON to the Tauri updater's shape. Keep it, since the cutover wants Tauri compatibility |

### App store: `gpui/app/src/updates.rs`

- `init` / `store` (34 / 41): one global `UpdatesStore`, created in `main.rs:390`
  (`updates::init(app_backend, cx)`) with **the same `Arc<dyn Backend>` the rail uses**.
- `new` (46–84): subscribes **before** reading the `update_status()` seed, reduces
  `Event::UpdateStatus` (with a toast) and `Event::UpdateProgress`.
- `install` (107–136): `InstallStart` → `backend.update_download()` → `backend.update_apply()`
  → `InstallEnd`, then on success **`crate::shell::close::quit_for_update(&*s.backend, cx)`**
  (131). This is the hand-off point for the relaunch.
- `state()` (95) and `check()` (145) are `#[cfg_attr(not(test), allow(dead_code))]`, with
  comments saying "the settings section and close guard read it" and "the settings
  section is its first caller". These are the hooks left for the settings task.
- The module doc (1–3) names "the settings section, the close guard and the
  self-updater" as future readers.

### Banner view: `gpui/app/src/banners.rs`

- Banner strip 540–562: "Release notes" → `open_notes(&release_url)` (192, through
  `PaneLinkOpener`, then `cx.open_url`). Install → `UpdatesStore::install`. Dismiss →
  `UpdatesStore::dismiss`. The agent rows hide while the app banner shows (doc at 14).

### Backend trait: `gpui/backend/src/backend.rs`

- Events 113–116: `Event::UpdateStatus(UpdateStatusEvent)`, `Event::UpdateProgress(UpdateProgressEvent)`.
- Methods 362–373:
  - `update_status() -> UpdateSnapshot` (the seed)
  - `update_check() -> UpdateStatus`: a manual check. It **also emits** `UpdateStatus` with
    `manual: true`. "The settings section's seam: the banner never calls it."
  - `update_download() -> ()`: progress arrives as events, and the call resolves once the
    phase is `Ready`. It is a **no-op in `Ready`** (a retry after a failed apply).
  - `update_apply() -> ()`: stage the update. `Ok` means ready to relaunch, and the call
    **never exits the process** ("the app quits through its quit-for-update seam"). A
    failure leaves the phase `Ready`.
- `UiStub` 173–181: `QuitForUpdate` is "A staged update asked the app to quit so it can
  install". `OpenSettings(SettingsSection{General, Health})` (164) is the settings stub.
  `ui_stub` has a default no-op (351).

### Mock simulation: `gpui/backend/src/mock.rs`

- Constants 93–100: `MOCK_CURRENT_VERSION = "0.1.0"`, `DOWNLOAD_TOTAL = 40_000_000`,
  `DOWNLOAD_STEP = 250ms`, `DOWNLOAD_STEPS = 4`.
- State 412–414: `update_status`, `update_phase`, `update_progress`; the seed at 563–565.
- Simulation 1811–1899: `update_snapshot`, `emit_status`, `emit_progress`, `set_download`,
  `download_start` (Idle→Downloading; Downloading/Applying is refused; Ready is a no-op),
  `download_step`, `download_done` (→Ready), `apply_update` (Ready→Applying; other phases
  refused with user-facing messages).
- Test hooks 2576–2601: `set_update_available(version, url)`, `set_update_status(status, manual)`,
  `set_update_phase(phase, progress)`.
- Trait impl 3258–3290: download steps advance on the mock's timer while someone awaits.
  Actions `UpdateCheck/UpdateDownload/UpdateApply` (156–158, 284–286) can be failed or
  delayed (`fail_next`, `delay`).
- **These error strings and the state machine are the behavioral spec** the real updater
  should match (for example "The update is already downloading.", "No update has been downloaded.").

### Real backend: `gpui/backend-real/src/real.rs`

- `const UPDATER: &str = "the app updater"` (231). `not_yet` (236) returns
  `BackendError::Unavailable("… is not on the real backend yet")`.
- `update_status`, `update_check`, `update_download` and `update_apply` all return
  `not_yet(UPDATER)` (691–705).
- Event fan-out: `State::send(Event)` (122–125) over `subscribers` (86). `subscribe` is at 798.
  A real updater can emit through `send`.
- Pinned by `real_tests.rs:116–124`
  (`banner_and_overlay_surfaces_are_unavailable`). That test changes when the updater lands.

### Tests that pin the seam

- `gpui/app/src/banners_tests.rs`: `no_banner_by_default` (196),
  `install_downloads_then_applies_then_asks_to_quit` (206; action log
  `[UpdateDownload, UpdateApply, Stub(QuitForUpdate)]` at 232–234, the failed download and
  failed apply paths to about 275), `dismiss_hides_only_that_version` (283),
  `updates_store_is_the_one_owner` (316), `check_asks_the_backend_and_toasts_a_failure` (403),
  `strips_stack_recovery_then_update_then_agent` (528).
- `gpui/backend/src/mock_tests.rs` "Updater" block (1395–1560):
  `update_download_steps_progress_then_parks_ready` (1400), `a_download_in_ready_is_a_no_op`
  (1442), `apply_moves_to_applying` (1452), `a_failed_download_stays_idle` (1471),
  `a_failed_apply_stays_ready` (1482), `apply_before_download_is_refused` (1493),
  `update_status_seeds_the_current_state` (1526), `update_check_emits_a_manual_status` (1552).
  If the updater's state machine is extracted as pure logic, these are the cases to mirror.
- `gpui/app/src/focus/tests/shell.rs:507–525`
  `a_quit_for_an_update_records_it_and_closes_nothing`. **It changes** when quit-for-update
  really closes.
- Demos `banner:update`, `banner:update-busy` and `banner:update-error` (`demo.rs:30–90`,
  `focus/tests/demos.rs:76–100`) are screenshots driven through the mock hooks.

### Settings stubs the updater needs

- There is no settings page. `UiStub::OpenSettings` is the only entry point, and it is
  recorded only. `UpdatesStore::check()` (manual "Check for updates") has no caller.
- **Auto-check:** the Tauri app reads `[updates] auto_check` from the user registry
  `keitora.toml` (`crates/keitora-tasks/src/config.rs:400–416`, `auto_check()` at 461:
  unset means on). It re-reads it before every scheduled check
  (`src-tauri/src/updater/mod.rs:457`). The real backend already loads `UserConfig` from
  the registry (`real.rs:75, 93`), **read-only**. Do not add writes: the live-registry
  clobbers (the sandbox and live-config incidents) mean the preview must never save
  `keitora.toml`.
- **Channel:** nothing exists. The Tauri updater is stable-only, using `/releases/latest`
  with no prerelease handling (`plans/0071-auto-updater/proposal.md:53`).

## 2. Close guard, `QuitLatch` and "install and relaunch"

`gpui/app/src/shell/close.rs`:

- `QuitLatch(Rc<Cell<bool>>)` (24–44) is an app global (`QuitLatch::of`). Once set, every
  window's close goes through without asking (`request`, 95–98).
- The module doc (7–8): "the updater adds its 'applying an update' hold before `request`'s
  decision". The hold is not implemented. `request` checks
  `should_prevent_close(false, live)` (110; `model/src/quit.rs:6`, first argument
  `quitting`). The Tauri equivalent is `Updater::is_applying` (`src-tauri/src/updater/mod.rs:307`).
  Use the `UpdatesStore` state (`is_busy` / `phase == Applying`) to hold or refuse a user
  close while an apply runs.
- `quit_for_update` (46–58): sets the latch, records `UiStub::QuitForUpdate` and **quits
  nothing**. Doc: "Until the self-updater closes the windows, it sets the latch …; never
  `cx.quit()` directly." The updater replaces the body. Keep the latch set first, then
  close each window **through its close request** so `on_close` runs (window placement
  save) and `shell.shutdown` closes the panes and the Scratch panes. On Windows, use
  `post_close` (`WM_CLOSE`, 156–162) and not `remove_window` from inside a callback (see the
  crash note at 152–155).
- Sessions: a normal quit leaves daemon sessions running. The banner promises "Your
  sessions keep running", so an update quit must not call `stop_all_sessions`.
- Scratch panes' private keitora-herdr server runs in a Job torn down on exit
  (`main.rs:14`), so it should not hold files in the install folder after the app exits.

## 3. Identity, instance lock, installer naming and version

- `gpui/app/src/shell/brand.rs:7–14`: `APP_ID = "com.keitora.gpui-preview"`,
  `APP_NAME = "Keitora Preview"`, `PUBLISHER = "Keitora"`. The app, `build.rs` and the
  bundle tool all include this file (`bundle/src/plan.rs:15–17`), so they can't drift.
- `gpui/app/src/shell/identity.rs`: data dir = `KEITORA_GPUI_DATA_DIR` (20) or
  `%LOCALAPPDATA%\com.keitora.gpui-preview` (`DATA_DIR_NAME = APP_ID`, 22) / XDG state;
  `data_dir()` (49). This is a good home for a download staging folder (for example
  `<data>/updates/`). The NSIS uninstaller lists `$LOCALAPPDATA\$IDENTIFIER` as an app-data
  path (`bundle/src/plan.rs:326–327`).
- **Instance lock:** `identity::instance_name(state, exe)` (162–168) hashes the state file
  plus the exe path into `keitora-gpui-preview-<fnv>`. `shell/instance.rs`: a Windows named
  mutex `Local\<name>` plus a pipe (doc 1–12, `acquire` 60, `hand_off` 75,
  `HAND_OFF_TIMEOUT` 5s at 37). In `shell/mod.rs:157–171`, a **Secondary launch hands off
  `activate` and `exit(0)`s**. A relaunch that starts while the old process still holds
  the mutex will activate the dying instance and exit, so the relaunch is lost. The relaunch
  must start only **after the old process has exited** (the mutex is released at exit). The
  NSIS `/R` path does this naturally (see below), as does a helper that waits on the old
  PID. The same exe path after the install gives the same lock name. On macOS every launch
  is primary (`instance.rs:11–12`).
- **Version source:** `gpui/app/Cargo.toml:3` `version = "0.1.0"`. It is used only by
  `build.rs:31` (`CARGO_PKG_VERSION` → exe version resource) and by the bundle
  (`cargo metadata`, `plan.rs:374–395`). **There is no runtime constant yet**: the real
  updater's `current_version` should be `env!("CARGO_PKG_VERSION")` of the app crate.
  The preview version scheme versus Tauri 0.5.x is unresolved (`plans/0106-gpui-packaging.md:210–214`, V7).
- **Installer naming** (`gpui/bundle/src/plan.rs`): `ARTIFACT_PREFIX = "KeitoraPreview"` (22).
  `publish_name` (351–366) gives `KeitoraPreview_{v}_{arch}-setup.exe`,
  `KeitoraPreview_{v}_{arch}.dmg` and `KeitoraPreview.app.tar.gz` (no version, like the Tauri
  `Keitora.app.tar.gz`). With the updater key (`UpdaterKey`, 126–131; "the Tauri channel's
  minisign key, ADR 0002") the installer and the `.app.tar.gz` get `.sig`s
  (`bundle/src/run.rs:153–210`). The verify step checks the app inside the updater archive
  (`run.rs:234–254`, `mac.rs:120`). The public key is committed at
  `src-tauri/tauri.conf.json:50` (`plugins.updater.pubkey`), and
  `scripts/check-updater-sig.ts` checks a `.sig`'s key id against it.
- **NSIS installer behavior** (cargo-packager 0.11.8 template, `install_mode` left at its
  default `CurrentUser` → `$LOCALAPPDATA\Keitora Preview`, no admin):
  - `/P` passive and `/S` silent; `/R` relaunches `$INSTDIR\keitora-gpui.exe` after a
    passive or silent install (`.onInstSuccess`); `/NS` means no shortcuts.
  - `CheckIfAppIsRunning` runs `FindProcess` / **`KillProcess "keitora-gpui.exe"` by image
    name**, and kills without asking when silent or passive. That would also kill dev builds
    and other worktrees' `keitora-gpui.exe`. The updater should exit the app first (and the
    installer should find nothing running) rather than rely on the kill.
  - The Tauri flow hands the verified installer to tauri-plugin-updater, which runs it and
    exits (`src-tauri/src/updater/install.rs:96` `apply`). I did not check the plugin's
    exact NSIS arguments; confirm them in the plugin source before copying them.

## 4. HTTP, download and verification capabilities

From `Cargo.lock` and the `gpui/*/Cargo.toml` files (no cargo run):

| Crate | Pulled in by | Usable by the GPUI app? |
|---|---|---|
| `gpui-pre-http-client 0.3.14` | gpui-pre, gpui-fast | Trait (`HttpClient`) plus `BlockedHttpClient` / fakes only. **No native implementation** in the tree |
| `gpui-pre-reqwest 0.12.15` | `gpui-kit-assets`, **wasm only** (`[target.'cfg(target_family = "wasm")']`) | No |
| `reqwest 0.13.4` | `keitora` (src-tauri), `tauri`, `tauri-plugin-updater` | Not in the gpui crates' graph today; already in the lock |
| `ureq 2.12.1` | `cargo-packager` (gpui/bundle, `rustls-tls`) | Not in the app's graph; already in the lock |
| `minisign-verify 0.3.0` | `tauri-plugin-updater` | Small, pure Rust, already in the lock: the natural verifier |
| `minisign 0.7.9` | `cargo-packager` (signing) | Bundle-side |
| `semver 1.0.28`, `flate2`, `tar 0.4.46`, `zip` | various | Already in the lock (semver for version compare; tar/flate2 for the macOS `.app.tar.gz`) |

The gpui crates' own deps today: app has `futures`, `async-channel`, `serde_json`, `dunce`,
`windows-sys 0.61` (Threading, Pipes, …) and `windows 0.62` (Shell). backend has
`futures`, `serde`. backend-real has `dirs`, `keitora-core`, `keitora-tasks`. Adding
`ureq` (blocking, run on a worker thread like the real backend's) or `reqwest` with
`blocking` + rustls adds nothing new to the lock.

### Existing GitHub-release discovery (the code to port)

`src-tauri/src/updater/` (2046 lines):
- `source.rs`: `GithubSource` (99) → `https://api.github.com/repos/{owner}/{repo}/releases/latest`
  (109); defaults `rudoi/keitora` (9–10); override `KEITORA_UPDATE_REPO` (13, `parse_repo`
  68); `classify` (58) for 404 and rate limits; 30s timeout (14); `ReleaseSource` trait (43)
  as the test seam; `http_client()` (80) is a blocking reqwest client.
- `release.rs`: `Platform` (13), `tag_version` (76), `installer_name` (83:
  `Keitora_{v}_x64-setup.exe` / `Keitora.app.tar.gz`, which for the preview becomes the
  `KeitoraPreview` prefix), `assess` (93: version compare first, then the installer asset and
  its `.sig`), `truncate_notes` (122, 4000 chars), and `manifest` (131), a synthetic Tauri
  manifest. **No `latest.json`** is published today (`plans/0106-gpui-packaging/research/tauri-release.md:22`).
- `mod.rs`: `STATUS_EVENT` / `PROGRESS_EVENT` (27–28), the first check 30s after launch
  then every 6h (30–31), progress throttle 250ms (32), the `Updater` state machine (203+:
  `check`, `begin_download`, `record_progress`, `finish_download`, `fail_download`,
  `begin_apply`, `fail_apply`, `is_applying`), `schedule_enabled` (451: no checks in debug
  builds or on unsupported platforms → `Unsupported`), `auto_check_enabled` (457),
  `is_plugin_leftover` (463: temp-dir cleanup), `is_unsafe_mac_location` (469).
- `install.rs`: `DEV_BUILD_ERROR` and `MAC_LOCATION_ERROR` copy (23–24); a 30-minute download
  timeout (21).
- **Channel hazard** (`plans/0106-gpui-packaging.md:210–214`, V7): a preview published as a
  normal release in the same repo becomes "latest" for installed Tauri Keitora. Publish
  previews as prereleases (which `/releases/latest` skips, so the preview needs a different
  discovery method: `/releases` list, a tag prefix, or a `latest.json` asset), and port the
  `.sig` key-id check. The task row (`plans/gpui-poc-completion.md:110`) asks for a
  `latest.json` manifest, minisign verification with the embedded key, NSIS silent install
  plus relaunch, a macOS bundle swap, and e2e tests **against a local mock release server only**.
- The other `latest.json` code in the repo is herdr's dependency manifest
  (`src-tauri/src/deps/manifest.rs:15`, host allow-list `check_url`), which is useful as a
  pattern for URL/host validation.

## 5. Where a settings seam can live until the settings page exists

- `gpui/app/src/state_file.rs`: one `state.json` (`FILE_NAME`, 22; `state-live.json` for a
  live-home real run, 24) in the data dir. Each key has a const plus `load_*`/`save_*`, and
  `save_key` (166) rewrites only its own key. The module doc (1–10) says "Nothing else goes
  here" and lists the keys. `terminal.snapshot_history_rows` is the precedent for a **read-only,
  hand-set key with no settings UI** (doc line 8; `load_snapshot_history_rows`, 104). A hand-set
  `"updates.autoCheck"` (bool, default on) and, if wanted, `"updates.channel"` could follow that
  pattern, read at startup and before each scheduled check. Update the module doc's key list.
- Alternative: read `[updates] auto_check` from the user registry through the real backend's
  existing read-only `UserConfig` load. This matches Tauri, but it is only reachable on
  `--backend real`, and the preview must never write `keitora.toml`.
- The settings task's entry points already exist: `UpdatesStore::check()` (manual check),
  `UpdatesStore::state()` / `install_label()` (the settings section's install button), and
  `UiStub::OpenSettings(SettingsSection::General)`.

## Open decisions surfaced

1. **Where the updater lives.** It could be inside `RealBackend` (only active with
   `--backend real`; the default launch is the mock, `cli.rs:391`), or be an app-level
   component that serves the four update methods whatever the backend is (for example a
   `Backend` wrapper delegating update calls, or `UpdatesStore` taking a separate `Updater` trait).
   The mock's update simulation stays the test double either way.
2. **Discovery:** reuse `/releases/latest` (unsafe while preview and Tauri share a repo),
   or publish a signed `latest.json` asset or prerelease and look it up some other way.
3. **Relaunch:** NSIS `/P /R` (or `/S /R`) after the app exits. Avoid the image-name kill,
   and make the new process start after the mutex is gone. On macOS, swap the `.app` and
   `open` it after exit.
4. **The close hold** while applying, and replacing the
   `a_quit_for_an_update_records_it_and_closes_nothing` test.
