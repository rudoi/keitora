# 0111 — GPUI self-updater

Branch `llm/andrew/keitora/0111-gpui-updater` off `gpui-poc` (`6a3a01bd`). Row #111 in
`plans/gpui-poc-completion.md`; ADR 0002 (preview identity and update channel). Depends on #96
(the update banner and its seam) and #106 (packaging: the preview installer, `.app.tar.gz` and
`.sig` assets). #112 (release pipeline) publishes what this reads.
Research: `plans/0111-gpui-updater/research/{tauri-updater,gpui-update-seam}.md`.

## Goal

The GPUI preview updates itself the way the Tauri app does, in plain Rust: discover a newer
release on its own channel, download it with progress, verify its minisign signature against
the embedded public key, then install and relaunch (the NSIS installer silently on Windows, a
bundle swap on macOS). The existing update banner drives it. Tested end to end only against a
local mock release server, with a throwaway key, and never by installing anything here.

## What exists

- **Tauri** (`tauri-updater.md`): discovery is the app's own GitHub code (`releases/latest`,
  assets matched by exact name); `tauri-plugin-updater` downloads, verifies (minisign,
  prehashed `ED`, trusted comment must carry `version:<v>`) and installs (`/P /UPDATE /R /ARGS`
  then exit; macOS swaps the `.app` and relaunches with `open -n`). Settings: `[updates]
  auto_check` in `keitora.toml`. There is no `latest.json`.
- **GPUI** (`gpui-update-seam.md`): the update banner and `UpdatesStore` (check, download with
  progress, apply, then `QuitForUpdate`) are built and tested on the mock through four `Backend`
  methods (`update_status/check/download/apply`) and two events. The real backend answers
  `not_yet`. `quit_for_update` sets the `QuitLatch` but closes nothing. The app runs the mock
  backend by default. The bundle names `KeitoraPreview_<v>_x64-setup.exe` and
  `KeitoraPreview.app.tar.gz` (+ `.sig`, cargo-packager's, without `version:`). No HTTP client
  in the app's tree; `ureq 2`, `minisign-verify`, `minisign`, `semver`, `tar`, `flate2` are
  already locked.

## Scope

**In:** an updater crate (discovery, manifest, version compare, download with progress,
verification, install planning); the Windows installer runner and the macOS bundle swap behind
injectable seams; wiring into the app (independent of the data backend); `quit_for_update`
closing the windows; the auto-check setting seam; a local mock release server for end-to-end
tests; a dry-run mode; docs and the human's install/upgrade smoke steps; the ADR 0002 note on
how a cutover actually works.

**Out:** publishing (`latest.json` on the channel, signing with `version:`) — #112; a settings
page — #95 (a read-only seam here); Linux packaging — #107; the cutover itself (the human's).

## Design

### D1. Where the updater lives: its own seam, not the data backend

The update flow isn't project data, and the app defaults to the mock backend, so an updater
inside `RealBackend` would never run in a normal launch. The four update methods and two events
move from `Backend` to a new `Updates` trait in `keitora-ui-backend` (same shape, same events on
its own receiver). `MockBackend` implements it (its existing simulation, unchanged, for
scenarios, screenshots and the banner tests); a new `ReleaseUpdater` (crate
`gpui/updater`, `keitora-gpui-updater`) implements it for real. `UpdatesStore` takes an
`Arc<dyn Updates>`. The app chooses with `--updater mock|release|off`: interactive runs default
to `release` on the preview channel; scenario, screenshot, perf and test runs default to `mock`.
`RealBackend`'s four `not_yet` stubs go.

### D2. Discovery: a Tauri-format `latest.json` on the preview channel

GitHub's "latest release" is the main channel's and skips prereleases; a preview published as
a normal release would hijack installed Tauri Keitora's updates. So the preview reads a static
manifest in Tauri's `latest.json` format:

```json
{ "version": "0.2.0", "notes": "…", "pub_date": "2026-12-01T10:00:00Z",
  "platforms": { "windows-x86_64": { "url": "…/KeitoraPreview_0.2.0_x64-setup.exe",
                                     "signature": "<base64 of the .sig>" },
                 "darwin-aarch64": { "url": "…/KeitoraPreview.app.tar.gz", "signature": "…" } } }
```

at `https://github.com/rudoi/keitora/releases/download/gpui-preview/latest.json` (a rolling
prerelease tag `gpui-preview`, maintained by #112). The URL is a constant with an override
(`KEITORA_GPUI_UPDATE_URL`, and `--update-url` for dev/tests) — the mock release server is
reached only through the override. Platform keys follow Tauri (`windows-x86_64`,
`darwin-aarch64`, `darwin-x86_64`, accepting the `-nsis`/`-app` suffixed forms). Version
compare: semver, `v` prefix allowed, strictly newer than `CARGO_PKG_VERSION` of the app.

### D3. Verification: minisign, Tauri-compatible

`minisign-verify` against the embedded public key — the committed Tauri key
(`tauri.conf.json` `plugins.updater.pubkey`, key id `771718CAFE805A4B`; ADR 0002: key custody
unchanged). The `signature` field (base64 of the whole `.sig` text) is decoded and verified over
the downloaded bytes; the trusted comment must carry `version:<v>` equal to the manifest version
(Tauri's `require_signed_version`, so a re-served old build can't pass as new). Tests use a
throwaway key pair generated in a temp dir with `minisign`; the key is injected, never
committed. The cargo-packager `.sig` lacks `version:` — signing with it is #112's job (noted).

### D4. Download

`ureq` on a background thread, streamed to `<data dir>/updates/<file>.part`, renamed when
complete; progress as (downloaded, total) through the existing `UpdateProgress` events at a
bounded rate; a size cap and a timeout; a failed or cancelled download leaves no installer
behind. Verification runs on the finished file before it is ever executable.

### D5. Install: injectable runners; never installs during development

- **Windows:** `update_apply` starts a waiter that runs the installer **after this process has
  exited** (so the installer's kill-by-name of `keitora-gpui.exe` finds nothing of ours, and the
  relaunch never races the single-instance hand-off), with `/P /R /NS` (cargo-packager's NSIS:
  passive, relaunch, keep the user's shortcuts as they are), then returns; the app then quits
  through `quit_for_update`. The command is built by a pure function and run by an
  `InstallerRunner` trait: the real one spawns it detached; tests record it; `--update-dry-run`
  prints it and runs nothing.
- **macOS:** extract `KeitoraPreview.app.tar.gz` next to the installed bundle (same volume),
  swap with renames (old → `.old`, new → in place, then remove `.old`), relaunch with `open -n`
  after exit. The swap is plain file operations behind a `BundleSwap` with an injected
  relaunch, tested on temp dirs on every OS; the real relaunch is macOS-only.
- **Preview identity (ADR 0002):** the installer and bundle names are the preview's; the
  updater refuses an asset URL whose file name isn't the preview's
  (`KeitoraPreview_…_x64-setup.exe` / `KeitoraPreview.app.tar.gz`), so it can never run the
  Tauri Keitora installer or replace its bundle.

### D6. Quitting for the update

`quit_for_update` closes every window through its normal close request (the posted `WM_CLOSE`
path the close guard already uses), with the latch set so the guard lets it through without the
quit dialog. While a download or apply is in flight the guard holds a close (the "applying an
update" hold): closing then cancels the download, or, during apply, waits for it.

### D7. Settings seam

Auto-check on launch: a read-only `updates.autoCheck` key in the GPUI app's own `state.json`
(default on), following the existing read-only `terminal.snapshot_history_rows` precedent,
until #95 builds the page. Never reads or writes the Tauri app's `keitora.toml`. The channel is
fixed (`gpui-preview`).

### D8. Tests

- Unit: manifest parsing (formats, platform keys, missing platform), version compare,
  verification (good, wrong key, tampered bytes, missing or wrong `version:`), install command,
  asset-name guard, bundle swap on temp dirs (and rollback when a step fails).
- End to end: a local mock release server (a small `std::net` HTTP server in the tests)
  serving a manifest, an "installer" blob and its signature made with a throwaway key; check →
  download with progress → verify → apply with a recording runner; failures (404, bad
  signature, truncated download, no newer version).
- App: the banner flow on the `ReleaseUpdater` against the mock server; `quit_for_update`
  closing windows; the close hold.

### D9. Docs

`gpui/packaging/README.md` (how updates work, the channel, the dry run), the human's
install-and-upgrade smoke (`plans/0111-gpui-updater/smoke.md`), an ADR 0002 note on how a
cutover actually works (the main channel is GitHub's latest release with `Keitora_*` asset
names, signed with `version:`), FRICTION notes.

## Risks

- The installer still kills any `keitora-gpui.exe` by image name (dev builds of other worktrees
  on the human's machine). Waiting for our own exit avoids killing ours; the rest is recorded
  for the human and #112 (installer template).
- macOS code is compiled and partly tested on Windows only; the real swap is owed to the human.
- A schema change to the manifest on #112's side would break discovery: the format is pinned by
  tests on both sides.

## Sequence

1. Updater crate core: manifest, version, verification (+ throwaway-key test helpers).
2. Download with progress against the mock release server.
3. Install planning: Windows command + runner seam + dry run; macOS bundle swap.
4. The `Updates` seam: move the methods off `Backend`; mock and `ReleaseUpdater` implement it.
5. App wiring: `--updater`, `--update-url`, `--update-dry-run`; auto-check seam; quit for update
   and the close hold.
6. Docs, smoke steps, ADR note, FRICTION.

## Revisions after the refine pass (binding; these replace D1–D9 where they conflict)

Cycle 1: an adversarial read-only review against the source and the pinned crate sources
(3 blockers, 9 should-fix, 10 nits). Facts confirmed: the NSIS template's `/P /R /NS` and its
kill-by-name, the `.sig` format without `version:`, the `minisign-verify` API, `ureq` with
rustls, the run modes and the default mock backend.

- **V1. No waiter: start the installer after `run` returns (blocker 1).** `update_apply` only
  records a pending install (the verified file and its arguments) and the app quits for the
  update; `main` spawns the installer after `run` returns, just before the process exits (Tauri's
  order: start the installer, then exit). The installer's own running-app check then finds our
  process gone, and `/R` relaunches from its success handler, after our instance lock is
  released. Spawned detached (breakaway from a job when allowed). A `/prototype` with a dummy
  "installer" (a small test program that records its arguments and waits for the parent PID)
  confirms the order, the detach and that nothing of ours is left running (P12).
- **V2. Dev builds never install (blocker 2).** The default updater is `release` only in release
  builds (`!cfg!(debug_assertions)`); debug builds default to `off`, which reports
  `Unsupported`. Applying is refused in a debug build with the Tauri dev-build error text, and
  refused when the running exe isn't the installed one (its folder isn't the preview's
  registered install location). `--updater release` plus `--update-dry-run` still exercises the
  whole path in development, executing nothing.
- **V3. The signed file name binds the asset (blocker 3).** The trusted comment must carry
  `file:<published name>` equal to the expected preview name (`KeitoraPreview_<v>_x64-setup.exe` /
  `KeitoraPreview.app.tar.gz`) **and** `version:<v>` equal to the manifest version. A Tauri
  installer (same key, ADR 0002) carries a `Keitora_…` file name and is refused. Hand-off to
  #112: sign after the publish rename, writing `file:<published>\tversion:<v>`; today's bundle
  output therefore verifies nowhere yet (stated in `smoke.md`).
- **V4. Two handles in the store.** `UpdatesStore` keeps `Arc<dyn Backend>` for
  `quit_for_update`'s record and takes `Arc<dyn Updates>` for the flow; in a mock run both are
  the same `MockBackend`, so the banner test's single action log holds.
- **V5. Events.** The update events leave `Event` for a new `UpdateEvent` on the `Updates`
  trait's own `subscribe`; subscribe before the seeding read, as now.
- **V6. Slice 4 stands alone.** It adds `UpdatesOff` (`Unsupported`), moves the mock's methods
  onto `Updates`, and changes `real_tests`, the mock updater tests, the demos and the banner
  tests together. An `Updates` contract suite (P5: one seam, two adapters) runs against the mock
  and `ReleaseUpdater` (on the mock release server).
- **V7. Parity table:** adopt the Tauri updater's behaviour and strings where the mock differs:
  the check errors (offline, `HTTP {code}`, unreadable response), "The update hasn't been
  downloaded yet.", the macOS location error and the dev-build error; `available` sticky after a
  failed check; the candidate frozen while not Idle; overlapping checks serialized; background
  checks emit only on change; notes truncated at 4000 characters; progress throttled to 250 ms;
  a 30-minute download timeout; the first background check 30 s after launch then every 6 h,
  re-reading the setting each time; `Unsupported` off Windows x64 and macOS arm64. The mock's own
  strings change to match.
- **V8. `release_url`** is the channel's tag page (`…/releases/tag/gpui-preview`).
- **V9. Close and cancel (D6 replaced).** While Downloading a close proceeds: a cancel token
  stops the download thread and deletes the `.part`. While Applying a close is refused (after the
  latch check, so the update's own quit passes).
- **V10. macOS.** Swap with `renamex_np(RENAME_SWAP)`, falling back to renames with restore on
  failure; `PermissionDenied` in `/Applications` and runs from `/Volumes` or an
  AppTranslocation path are refused with the location error. Extraction strips the archive's
  root component with our own `..`/absolute-path guard, keeps modes and symlinks, then touches the
  bundle. The quit order is: windows close (placement saved), `open -n` the new bundle, then
  `cx.quit()` (GPUI's macOS `run` never returns). `ureq` sets no quarantine attribute, so no
  Gatekeeper prompt (recorded).
- **V11. Transport.** https only, with a host allowlist (`github.com`,
  `objects.githubusercontent.com`, `release-assets.githubusercontent.com`); plain http only for a
  loopback host, and only through the override. The manifest is capped at 1 MiB; the installer by
  Content-Length when given and by counting as it arrives; the local file is named from the parsed
  version and platform, never the URL. The signature is checked with `verify_stream` while
  streaming, before the rename.
- **V12. Settings seam.** `updates.auto_check` (the `terminal.snapshot_history_rows`
  precedent), read from the run's own state file, default on; the module doc's "Nothing else"
  sentence is updated. No data folder → updater off.
- **V13. Cleanup.** Leftover installers in `<data>/updates/` are removed at startup.
- **V14. Row deviations recorded** in the completion table: discovery is a static manifest on
  the preview channel (the main channel's GitHub-latest code can't serve a preview), and the
  settings UI is deferred to #95 behind V12.
- **V15. Platforms.** Only `windows-x86_64` and `darwin-aarch64` (Tauri's set; the macOS archive
  has no arch in its name); anything else reports `Unsupported`. `pub_date`, when present, must
  be RFC 3339 or the manifest is rejected (Tauri parity).
- **V16. Current version** is passed in from the app crate (`env!("CARGO_PKG_VERSION")` there).
- **V17. `/NS`.** The prototype checks what the template's Start-menu write does under `/NS`; `/R`
  relaunches without arguments (recorded).
- **V18. Test keys** in memory: `minisign`'s `KeyPair::generate_unencrypted_keypair()` and
  `sign(.., Some("timestamp:…\tfile:…\tversion:…"))`, a dev-dependency only.
- **V19. Risks** add: the installer's kill-by-name also ends a second preview instance (another
  state file or a sandbox run).
- **V20.** "Compiled on Windows" holds only for the platform-neutral parts; the
  `cfg(target_os = "macos")` code is CI's (P10).
- **V21. #112 hand-off** also: upload `latest.json` last; the rolling tag is a published
  prerelease (not a draft).
- **V22. Plan IDs** stay out of the new crate's code and comments.

### Cycle 2 (feasibility of V1–V22; binding)

- **V23 (V1).** The pending install is an `Arc<Mutex<Option<PendingInstall>>>` made in `main`
  with the `ReleaseUpdater` and cloned into `run`'s closure (no global). `update_apply` stores
  it uncommitted; `quit_for_update` marks it committed; after `run` returns `main` spawns only a
  committed install, then calls `process::exit` at once (the instance lock is a mutex handle
  released by the exit, not by a drop we can't order). Flags
  `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`, retried without
  breakaway when the job refuses it. A session-end exit never installs (recorded). The NSIS
  install mode stays per-user (no elevation); error 740 from the spawn means that changed.
- **V24 (V2).** The `release` default needs all of: a release build, run mode Interactive, a
  persisting plain run and a real data folder (`DataDir::dir()`); it holds whichever data backend
  runs (the preview ships on the mock backend by default, and still updates). A
  `Features::updater` flag carries the decision. The rail-only view has no banner and no
  updater. Installed-exe test: `current_exe()` is `keitora-gpui.exe` in a folder that holds the
  installer's `uninstall.exe` (no registry read), compared with `dunce`.
- **V25 (V3, V18).** Tauri's `.sig` and public key are each base64 of minisign's text; decode,
  then `Signature::decode` / `PublicKey::decode`. `file:` and `version:` are compared only after
  verification finalizes (the trusted comment is authenticated only then); any check before is
  an early reject. Test helper: `minisign::sign(Some(&pk), &sk, reader, Some(trusted),
  None)`, wrapped the same way (`base64` dev-dependency).
- **V26 (V6).** Slice 4 touches 13 files (the backend trait and mock, the real backend and its
  test, the store, the rail store's event match, the demos, the banner tests, `main` and two
  test rigs); the mock's `set_update_status`/`set_update_phase` stay inherent test knobs. The
  `Updates` contract suite is new.
- **V27 (V11).** `ureq` with redirects off (`redirects(0)`); the updater follows `Location`
  itself (≤ 5 hops, relative URLs resolved with `url`), checking https and the host allowlist on
  each hop; `timeout_connect` 10 s, a short overall timeout for the manifest, 30 minutes for the
  download; bodies read through `take(cap + 1)` with a byte count. Direct dependencies:
  `ureq` (tls only) and `url`.
- **V28 (V12).** `updates.auto_check` is a flat key read with `load_bool(.., true)`; the
  updates folder is `DataDir::dir()/updates`, never the state file's folder.

### Update after the plan: the app and its bundled server update as one unit (binding)

The GPUI app is to bundle `keitora-herdr` (and its `conpty/` files) and run it as its own
managed server (#126; the Tauri app is unchanged). An update must replace the app, the server
and those files together.

- **V29. One unit.** The installer (Windows) and the `.app` bundle (macOS) already carry
  everything shipped together, so the install step replaces them as one: the NSIS installer
  rewrites the whole install folder, and the macOS swap replaces the whole bundle. Rules:
  - **The managed server is stopped before the install.** On Windows a running
    `keitora-herdr.exe` is locked and the installer (whose kill-by-name targets only
    `keitora-gpui.exe`) would fail to replace it. Quitting for the update stops the app's managed
    server and waits for it to exit before the pending install is committed; if it doesn't stop,
    the apply fails with an error and nothing installs. The stop goes through a small seam
    (`ManagedServer::stop_for_update`), a no-op until #126 provides the server; its test uses a
    fake. The banner's install action says that running agent sessions will be interrupted when
    the app's own server is managed (wording settled with #126).
  - **macOS checks the bundle is whole** before the swap: the extracted bundle must contain the
    app binary and, once #126 ships it, the server and its resources (a list the bundle crate
    owns, so the two can't drift); otherwise the swap is refused.
  - **Versions move together.** The manifest names one version for the whole unit; the server's
    own version is whatever the installer carries (no separate server update).
  - Hand-off: #126 owns starting and stopping the managed server; #112 packs it into the
    installer and archive and signs the whole unit.

## Sequence (replaces the one above)

0. `/prototype` (after the quiet window): spawn-after-exit with a dummy installer (V1, V17).
1. Updater crate core: manifest (V15), version (V16), verification with `file:`/`version:`
   (V3), test keys (V18).
2. Download: transport rules, caps, streaming verification, cancel (V9, V11), against the mock
   release server.
3. Install planning: the Windows pending install + command + dry run (V1, V2); the macOS swap
   (V10); cleanup (V13).
4. The `Updates` seam (V4–V6) with `UpdatesOff`, the mock moved, the contract suite.
5. `ReleaseUpdater` + app wiring: run-mode defaults (V2), `--updater`, `--update-url`,
   `--update-dry-run`; parity behaviours (V7, V8); the settings seam (V12); quit for update and
   the close hold (V9); `main` spawning the pending install (V1); the managed-server stop
   seam and the macOS whole-bundle check (V29).
6. Docs, `smoke.md`, the ADR 0002 note, the completion-table note (V14), FRICTION.
