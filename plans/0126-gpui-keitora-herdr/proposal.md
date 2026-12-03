# #126 — The GPUI app bundles keitora-herdr and runs it as its own managed server (S5, GPUI only)

**Task:** #126 (lane C). **Branch:** `llm/<user>/keitora/0126-gpui-keitora-herdr` from `gpui-poc` `cc560b48`.
**Design source:** `plans/0086-terminal-latency-ceiling/05-distribution.md` (S5), applied to the
GPUI app only. **Blocks:** #103 (real-use sign-off), #112 (release pipeline).

## User decision (2026-11-29)

S5 is for the GPUI app only. The GPUI app bundles `keitora-herdr` and runs it as its own managed server in
a dedicated Keitora-owned home. The Tauri app keeps stock herdr, unchanged; switching it stays a cutover
decision. (Recorded in `plans/gpui-poc-completion.md`'s user decisions.)

## What exists (verified on `gpui-poc` `cc560b48`)

- **The fork** (`D:/repos/keitora-herdr`, branch `keitora`, HEAD `a77e5cb`): herdr 0.9.5 + 3 perf + 5
  stream commits; `[[bin]] name = "keitora-herdr"`; self-update already returns an error
  (`src/update.rs:2113`); app dirs are `keitora-herdr` under `XDG_CONFIG_HOME`/`XDG_STATE_HOME`
  (`src/config/io.rs:23-43`); every pane gets `HERDR_BIN_PATH` = the server's own exe
  (`src/integration/env.rs:28-32`, called from `src/pane.rs:206`); hook scripts fall back to
  `keitora-herdr` already. Its version is `0.9.5` unless built with `HERDR_BUILD_CHANNEL` +
  `HERDR_BUILD_ID` (`src/build_info.rs`, `build.rs`), so **today's fork builds can't be told from stock**.
  It keeps `LICENSE` (Apache-2.0); the ConPTY runtime's MIT license and notice are in
  `packaging/windows/licenses/`, and `packaging/windows/conpty.json` pins the NuGet package and each
  file's sha256. ConPTY is looked up at `<exe dir>/conpty/conpty.dll` and `<exe dir>/conpty/x64/OpenConsole.exe`.
- **No reproducible fork build.** `perf/herdr-patches/build.ps1` builds *patched stock* into
  `herdr-patched\herdr.exe` (Zig 0.16.0 pinned with sha256) and copies `conpty\` out of the user's stock
  install. The app's default fork binary (`%LOCALAPPDATA%\keitora-gpui-poc\herdr-build\target-stream\release`)
  is a manual build. `scripts/herdr-fork.json` doesn't exist.
- **Discovery** is in `gpui/terminal/src/herdr.rs` (`discover_exe`, :389: `KEITORA_HERDR_BIN`, `PATH`,
  newest standalone release); it never looks beside the app. `crates/keitora-core` holds only `server`
  and `recovery`. The 0.9.5 floor lives in `src-tauri/src/deps/floor.rs`; `gpui/model` has display copies
  (`FloorState`, no "wrong build" variant). #116's pluggable `HerdrGate` is design-only so far.
- **The only GPUI server path** is the perf isolation one (`gpui/terminal/src/isolated/*`): a fresh
  `%TEMP%\keitora-gpui-perf\kgp-<id>` home, a Job-bound foreground server, and guards that require and
  re-check the live server. There's no persistent home, adopt or stop.
- **Packaging:** `gpui/bundle` has a sidecar slot (`SIDECAR = "keitora-herdr"`, `external_binaries`,
  `KEITORA_GPUI_SIDECAR_DIR`), but no way to carry `conpty\` or licenses. **Updater:** `UpdateQuit` is wired
  with `NoManagedServer`; the macOS whole-bundle check already demands every executable the installed
  bundle has.

## Design

### D1. Pin and build the fork reproducibly

- **`scripts/herdr-fork.json`** (one source of truth): the fork's repo (local path today; hosting is an open
  prerequisite for #112), full commit, `build_channel = "keitora"`, `build_id` = first 12 hex of the commit,
  the resulting `version` (`0.9.5-keitora.<id>`), `protocol` (22), Zig (version, archive URL, sha256, the
  same pin as `build.ps1`), and the ConPTY package pin (copied from the fork's `conpty.json`).
- **`scripts/herdr-fork-build.ps1`**: clones the fork (`git clone --local`, never touching the fork's own
  checkout) at the pinned commit into a scratch dir (default `<repo>\target\keitora-herdr\<id>`, never a
  herdr folder of the user), fetches and verifies Zig, runs
  `cargo build --release --locked -j 4` with `HERDR_BUILD_CHANNEL`/`HERDR_BUILD_ID` set and every other
  `HERDR_*`/`KEITORA_PERF_*` stripped, stages ConPTY from the pinned NuGet package (sha256 per file from
  `conpty.json`), checks `keitora-herdr --version` prints the pinned version, and writes a **sidecar dir**:
  `keitora-herdr-<triple>.exe`, `conpty\…`, `licenses\` (fork `LICENSE`, ConPTY license + notice) and
  `build-info.json`. Running `--version` starts no server.

### D2. Identity and discovery in the Tauri-free core

New `keitora_core::herdr_bundle`:
- `BUNDLED_EXE_NAME` (`keitora-herdr(.exe)`), `bundled_herdr_dir(current_exe) -> Option<PathBuf>`: the
  exe's own dir (Windows; macOS `Contents/MacOS`), when the bundled exe is there.
- `EXPECTED: BundledBuild { version, protocol }`, baked by a `keitora-core` `build.rs` from
  `scripts/herdr-fork.json` (`cargo:rerun-if-changed`).
- `judge_bundled(found_version, found_protocol) -> BundledVerdict { Ok, ProtocolMismatch, BuildMismatch }`:
  protocol first, then an exact string match. This is the exact build-id gate; #116's `HerdrGate` gets an
  `ExactBuild` arm that calls it (coordinated with #116's lane).
- `discover(inputs)`: `KEITORA_HERDR_BIN` (explicit), then **the bundled build**, then the stock fallbacks
  (unchanged). `gpui/terminal`'s `discover_exe` delegates its order to it; a hit records whether it is
  the bundled build, since only that one is gated by `judge_bundled` (stock keeps its floor).
- `gpui/model` `FloorState` gains `BundledMismatch { found, want }` ("reinstall Keitora Preview").

### D3. The managed server (new `gpui/terminal` module `managed`)

- **Home:** `<GPUI data dir>\herdr` (`%LOCALAPPDATA%\com.keitora.gpui-preview\herdr`), with its own
  `XDG_CONFIG_HOME`/`XDG_STATE_HOME`/`HERDR_CONFIG_PATH` and `HERDR_SOCKET_PATH` under it; the server's
  config turns off version and manifest checks. Refused when the home is (or is inside) a live home
  (`.keitora`, `.herdr`, `KEITORA_HOME`), like `IsolatedTarget`. Never on `PATH`.
- **Binary:** only the bundled build (`discover` hit that is `bundled`, or an explicit test pin), gated by
  `judge_bundled` on the running server.
- **Lifecycle (`ManagedServer::ensure`)**: ask `status server --json` on the home's own socket;
  **adopt** when it reports the expected version; **replace** (stop on its own socket, then start) when
  it reports another build; **start** when nothing answers. Production starts it detached (sessions survive
  an app restart, as herdr intends); the spawn is behind a trait, so tests start it in a Job under the
  isolation guards. `stop_for_update` = `server stop` on the home's socket, then wait for the PID to exit
  (bounded); it implements the updater's `ManagedServer` seam.
- **Panes:** the server is started with the bundled dir prepended to its `PATH` (panes inherit it), and the
  fork already gives each pane `HERDR_BIN_PATH` = the bundled exe. So hooks resolve `keitora-herdr`.
- **App:** a new `--terminals managed` runs the panes on the managed server (the same stream client as
  `isolated-patched`). It is **opt-in**; the default stays the mock until #103's real-use sign-off flips
  it. While managed, `UpdateQuit` gets the managed server instead of `NoManagedServer`.

### D4. Separation test

A gated `#[ignore]` test (needs a stock herdr binary and a fork build, by env var) starts stock herdr and
keitora-herdr in **two isolated `kgp-` homes under the existing guards** (live PID + start time before and
after, Job teardown), and proves: different pipes; each one's `status` and `pane list` sees only its own
server and panes; a pane created on one is absent from the other; the fork's app dir is `keitora-herdr`
and stock's is `herdr` (no shared files); `keitora-herdr update` is refused. It runs only by hand, with
`gpui-live-snapshot.ps1` before and after.

### D5. Packaging and the updater

- The bundle tool takes the D1 sidecar dir: the exe as the external binary (lands beside
  `keitora-gpui.exe`), `conpty\` as a mapped resource at the install root (Windows), the licenses under
  `licenses\keitora-herdr\`. The summary records the sidecar's version and its Authenticode state; when
  Windows signing is configured the sidecar is signed before packaging (cargo-packager signs only the app
  and installer).
- The updater's one-unit rule holds: the NSIS installer rewrites the install dir (app, sidecar, `conpty\`),
  the managed server is stopped first (D3), and the macOS check already requires every executable.

### D6. For #112 and the human

- #112: build the fork at the pinned commit with Zig 0.16.0 and caching (cargo target + Zig cache), run the
  D1 script's checks, Authenticode the exe (verify, don't re-sign, `conpty.dll`/`OpenConsole.exe`), feed
  the sidecar dir to the bundle. The fork must be hosted somewhere CI can read.
- Owed to the human: a live smoke of `--terminals managed` after #103; checking the `keitora-herdr` naming
  with outside counsel before any public release (no legal conclusion here).

## Non-goals

The Tauri app (unchanged); the deps/doctor backend (#116 owns `HerdrGate`); making `managed` the default
(#103); CI workflows (#112); macOS build of the fork (#107).

## Risks

- The fork's ConPTY packager wants `dotnet nuget verify`; the build script verifies each file's sha256
  instead when dotnet is absent.
- A detached production server can outlive a crashed app; adopt-by-version handles the next launch.
- The managed home's server is a *second* herdr on the machine; the separation test is what proves it
  can't disturb the user's own.

## Sequence

1. Fork pin + build script; build the sidecar once (scratch).
2. `keitora-core::herdr_bundle` (identity, `bundled_herdr_dir`, `judge_bundled`, `discover`) + `build.rs`;
   `gpui/terminal` discovery uses it; `FloorState::BundledMismatch`.
3. `managed` module (home, env, ensure/adopt/replace/stop) with fakes.
4. App wiring: `--terminals managed`, `UpdateQuit` with the managed server.
5. Separation test (gated) and its run under the guards.
6. Bundle: sidecar dir, `conpty\` resource, licenses, signing, summary.
7. Docs: packaging README, completion decisions, FRICTION, #112 notes, owed list.

## Revisions from the designers (binding; these replace D1–D6 where they conflict)

From S5's author and #116's gate lane, 2026-11-29:

- **R1. Subdirectory layout (S5's author, D7's open alternative).** On Windows the bundled build lives in
  `<install>\herdr\keitora-herdr.exe` with `<install>\herdr\conpty\…`; `bundled_herdr_dir` returns that
  `herdr\` dir and **only that dir** is prepended to pane `PATH`, so `uninstall.exe` and `keitora-gpui.exe`
  never reach an agent pane. The fork resolves `conpty\` beside its own exe, so the lookup holds. The bundle
  therefore ships the sidecar as a **mapped resource** (`herdr\…`) instead of cargo-packager's
  `external_binaries` (which only lands beside the app with the triple stripped); #106's slot moves into
  the subdirectory, and 05-distribution's layout contract gets a note. macOS keeps
  `Contents/MacOS/keitora-herdr` (no `conpty`, no uninstaller; #107 confirms). A test proves the install's
  `herdr\` and the data dir's `herdr` home can never be the same path.
- **R2. Adopt only through the managed home's own socket (S5's author).** No process scan matches by file
  stem; if a scan is ever used it matches the canonical bundled path.
- **R3. A build mismatch is a launch-time restart, told to the user (S5's author).** `ensure` never replaces a
  running server silently mid-session: at launch, a running server of another build is reported
  (`BundledMismatch`) and replaced through one restart (stop, start), with a toast saying sessions restart.
  Never during a session.
- **R4. Fork changes are part of this task (S5's author).** `a77e5cb` already disables self-update and falls
  back to `keitora-herdr` in the hook scripts, but its `[update] version_check`/`manifest_check` still
  default to `true`, and herdr.dev URLs remain in `src/remote/attach.rs` (update manifests) and
  `src/detect/manifest_update.rs` (agent-detection catalog). This task makes both default `false` and
  repoints those URLs to `example.invalid` (as `src/update.rs` already does), with fork tests, on a **new
  fork branch** `keitora-s5` from `keitora` (the shared `keitora` branch and the fork's checkout are not
  touched; the branch is brought into the fork repo with a fetch from a scratch clone). The pin is that
  branch's commit.
  The URLs are **gated off, not deleted**: an empty URL makes the fetch return early, so the diff against
  upstream stays small for rebases. `D:/repos/keitora-herdr-s0` (a spike's vendor junction) is left alone.
  After #126 lands, the orchestrator fast-forwards the fork's `keitora` to `keitora-s5`, so the fork keeps
  one line.
- **R5. Separation test additions (S5's author).** Also prove: a keitora-herdr pane has `HERDR_BIN_PATH` = the
  bundled exe and resolves `keitora-herdr` first on `PATH`, a stock pane has neither; each binary given the
  other's home/socket env fails to connect instead of adopting; the fork with an empty config makes no
  herdr.dev request (asserted on the compiled defaults); never `integration install`; snapshot the mtimes of
  `%APPDATA%\keitora`, `~\.herdr`, `~\.keitora` and the live server's pane list (read-only `pane list`)
  before and after; kill only the PIDs the test launched, Job-bound.
- **R6. Gate shape (#116's lane).** `HerdrGate` will live in `keitora_core::deps::floor` with an arm
  `Bundled(BundledBuild)` that calls `keitora_core::herdr_bundle::judge_bundled(found_version, found_protocol)`
  on the raw version string (`Machine.current_raw`). `herdr_bundle` stays self-contained (no `deps`
  dependency). Whichever lands second adds the arm. `FloorState::BundledMismatch { found, want }` goes into
  `gpui/model` now; the GPUI deps card and doctor copy render it ("reinstall Keitora Preview"), and the
  card reads the floor text from the doctor row, not a constant.

## Revisions after the refine review (cycle 1; binding, they replace D1–D6 and R1–R6 where they conflict)

- **V1. Pane PATH is the fork's job (blocker).** On Windows the fork's portable-pty rebuilds each pane's
  env from the registry `Path` (`vendor/portable-pty/src/cmdbuilder.rs:138-229`), so a `PATH` set on the
  server never reaches panes. The R4 fork branch makes `apply_pane_base_env` (`src/integration/env.rs:28`)
  prepend `launch_executable()`'s directory to the pane's `PATH` (after the registry merge), with a fork
  test. Keitora sets nothing on the server's `PATH`.
- **V2. The managed home's XDG never reaches panes (blocker).** The server runs with `XDG_*` pointing into
  the managed home; panes must get the user's own. The client captures the user's original
  `XDG_CONFIG_HOME`/`XDG_STATE_HOME`/`XDG_DATA_HOME`/`XDG_CACHE_HOME` at startup (as the Tauri app's
  `OriginalXdg` does) and passes them on every pane create; an originally unset variable is passed as
  empty-and-removed the same way the Tauri app does (checked against its code when implementing). The
  managed config also sets `onboarding = false`.
- **V3. The exact ConPTY set (blocker).** On x86_64 the fork requires exactly `conpty.dll`,
  `x64/OpenConsole.exe`, `arm64/OpenConsole.exe` and the `herdr-conpty.json` marker, hash-checked, and
  panics on anything else (`vendor/portable-pty/src/win/psuedocon.rs:150-203`). The build script stages
  that full set with the marker (as `scripts/package_windows_conpty.py` does); licenses never go under
  `conpty\`; the Microsoft files are verified (`signtool verify /pa`) and **never** re-signed (their
  hashes are pinned). `IsolatedSession`'s `CONPTY_FILES` check grows to the full set.
- **V4. The installer and uninstaller stop the managed server and wipe `herdr\` (blocker).** NSIS's
  running-app check only sees `keitora-gpui.exe` (`installer.nsi:441-448`), and Windows locks a running
  `keitora-herdr.exe` and `conpty.dll`. So:
  - the app gains `keitora-gpui --stop-managed-server`: resolve the managed home, stop its server through
    its own socket (V5's checks), wait for it and its ConPTY hosts to exit, exit 0 when nothing ran;
  - the NSIS `preinstall_section` runs the *installed* app's `--stop-managed-server` (when there is one),
    then `RMDir /r "$INSTDIR\herdr"`, so no stale file ever sits in `conpty\`;
  - uninstall has no hook in cargo-packager 0.11.8, so the bundle uses a **custom `nsis.template`**: the
    pinned 0.11.8 `installer.nsi`, vendored under `gpui/packaging/nsis/`, with two marked additions (the
    stop call at the top of the uninstall section, `RMDir /r "$INSTDIR\herdr"` after the file deletes). A
    test asserts the vendored template equals the pinned upstream file plus exactly those additions, so
    a packager bump can't silently drift.
  - `stop_for_update` (updater quit) uses the same stop routine.
- **V5. Adopt and stop only our own server (should-fix).** Both builds speak protocol 22 and honour
  `HERDR_SOCKET_PATH`, so separation is the socket path alone. Before adopting or stopping, `ensure`
  confirms whatever answers the managed socket is ours: its reported PID's image path equals the
  canonical bundled exe and its version passes `judge_bundled`. A server that answers but isn't ours is
  **never stopped**; the start fails with a clear error. A stale bundled server from an old install path
  is not adopted (image path differs) and gets R3's launch-time restart.
- **V6. A managed-only command builder (should-fix).** `HerdrEnv::command`'s allowlist refuses `server` and
  `server stop` (`gpui/terminal/src/allow.rs`). The managed module has its own builder that takes only a
  `ManagedHome` (constructible only from a non-live home, `IsolatedTarget::new`'s refusals) and is never
  reachable from the live `HerdrTarget`; tested.
- **V7. Truly detached (should-fix).** Production spawns with `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
  | CREATE_BREAKAWAY_FROM_JOB` and null stdio, retrying without breakaway (the #111 prototype's finding).
  It reuses `HerdrEnv::base` (strips `HERDR_*`, `KEITORA_PERF_*`), not the perf guards.
- **V8. Socket under the fork's app dir.** The managed socket is `<home>\config\keitora-herdr\herdr.sock`
  (the fork's own app dir name), not `config\herdr\`.
- **V9. Separation test, corrected (should-fix).** Two `Guards`, each with its own `kgp-` home; the stock
  binary is a copy outside `~\.herdr` (`Guards::new` refuses binaries in live homes). Proves: different
  sockets and pipes; each server's `status` reports its own socket and version; a keitora-herdr pane's
  `HERDR_BIN_PATH` is the bundled exe and `keitora-herdr` resolves first on its `PATH`, a stock pane's
  `HERDR_BIN_PATH` is the stock exe; `judge_bundled` refuses stock's `0.9.5` (so `ensure` would never adopt
  it); a pane on one server is absent from the other; `keitora-herdr update` refused; the fork's compiled
  update checks are off. Live safety reuses `Guards::shared_state` and the live identity checks plus a
  read-only live `pane list` before/after, not whole-home mtimes (the live server writes there).
- **V10. Notices (should-fix).** The build script writes `licenses\keitora-herdr\`: the fork's `LICENSE`, its
  modification notice, a third-party list generated from the fork's `cargo metadata` (each crate's name,
  version, license expression, and its license files copied from the crate source), and the ConPTY license
  and notice. No new tool is installed for it.
- **V11. `keitora-core` stays cheap for the Tauri app.** No `build.rs`: `herdr_bundle` reads the pin with
  `include_str!` from `CARGO_MANIFEST_DIR` and parses it once. The Tauri app compiles the module but never
  calls it. (`keitora_core::deps::floor` is #116's future home, not today's.)
- **V12. Surfaces.** `deps_status` is still `not_yet` on the real backend, so a `BundledMismatch` shows as the
  terminals' failure text and a toast. When the managed server is in use, the update banner's text says
  terminals restart with the app. `Machine.current_raw` is #116's.
- **V13. Packaging per OS.** Windows: the sidecar dir as mapped resources at `$INSTDIR\herdr\…` (verified:
  `installer.nsi:480-488`). macOS: `external_binaries` (resources land in `Contents/Resources`). Pre-sign
  the sidecar exe before packaging when signing is configured (cargo-packager signs only the app,
  installer and uninstaller), and record hashes in `build-info.json` after signing.
- **V14. Wording.** `keitora-core` holds eleven modules, not two; the task text's "conpty beside the app
  binary" becomes the `herdr\` subdirectory (05-distribution note; the task gets an activity note).
- **V15. Scope order.** Fork branch first (V1, R4), then the sidecar build (V3, V10), core (V11), managed
  module (V5–V8, V2), app (`--terminals managed`, `--stop-managed-server`, V12), the separation test (V9),
  packaging (V4, V13), docs.

### Cycle 2 (feasibility of V1–V15; binding)

- **V16 (replaces V2). The user's XDG reaches every pane through the fork.** The GPUI client only creates
  panes with `workspace create --cwd` (`gpui/terminal/src/allow.rs:124`), restored panes get an empty extra
  env (`src/persist/restore.rs:572-580` in the fork), and the fork's env map can't express "unset". So the
  fork branch reads `KEITORA_PANE_XDG_CONFIG_HOME` and `KEITORA_PANE_XDG_STATE_HOME` from the **server's**
  env in `apply_pane_base_env`: present and non-empty → set that `XDG_*` on the pane; present and empty →
  remove it; absent → stock behaviour. The managed builder sets both from the user's own values at launch
  (empty when unset). `XDG_DATA_HOME`/`XDG_CACHE_HOME` are never overridden on the server, so they pass
  through. This covers client-created, restored and herdr-internal panes alike.
- **V17 (V5). The server reports its PID.** `status server --json` has no PID (`src/cli/status.rs:263-275`);
  the fork branch adds `pid` to the status response. The managed module reads that PID's full image path
  with the existing `ProcessFacts.image` (`gpui/terminal/src/isolated/win.rs:54-87`) and compares it with
  the canonical bundled exe.
- **V18 (V4). The NSIS additions sit in a vendored template, not `preinstall_section`.** The hook is
  emitted before `CheckIfAppIsRunning` (`installer.nsi:437` vs `:475`), so: install, right after the running
  check, `${If} ${FileExists} "$INSTDIR\keitora-gpui.exe"` → `nsExec::Exec` the installed app's
  `--stop-managed-server` → `RMDir /r "$INSTDIR\herdr"` (before the file copies recreate it); uninstall,
  the same stop after its running check and `RMDir /r "$INSTDIR\herdr"` before `RMDir "$INSTDIR"`.
  `nsExec` (no console flash; the app is a console exe). `--stop-managed-server` has its own time limit;
  older builds exit 2 on the unknown flag. The repo keeps a pristine copy of the pinned 0.11.8 template and
  a test that the vendored one equals it plus exactly the marked additions; the bundle step also checks the
  pristine copy against the crate source found through `cargo metadata`.
- **V19 (V3). ConPTY staging is ours.** The fork's packager names the exe `herdr.exe`, writes notices beside
  it and refuses an existing output; the build script instead stages the four entries from
  `packaging/windows/conpty.json` directly (download the pinned nupkg, check its sha256, extract each file,
  check each sha256, write the marker `{schema_version, package, version, architecture, files}` as the
  fork's packager does).
- **V20 (V10). Notices.** The fork branch adds a `NOTICE` (the README's modification line); the third-party
  list comes from `cargo metadata --filter-platform x86_64-pc-windows-msvc` (normal deps only), each crate's
  `LICENSE*`/`COPYING*`/`NOTICE*`/`UNLICENSE*` files copied, plus the vendored `libghostty-vt` and its
  statically linked parts added by hand.
- **V21. One managed app dir.** `HERDR_CONFIG_PATH` = `<home>\config\keitora-herdr\config.toml`, beside the
  socket (V8); the managed server is always the release build (its app dir is `keitora-herdr`, not the debug
  `keitora-herdr-dev`). `gpui/terminal/src/herdr.rs`'s "never `DETACHED_PROCESS`" comment is reworded: it is
  about CLI calls, not the managed server.
- **V22. The Windows resource is `herdr\keitora-herdr.exe`** (no triple); the sidecar dir the build script
  writes is already in install layout: `herdr\keitora-herdr.exe`, `herdr\conpty\…`, plus `licenses\…`
  and `build-info.json` outside `herdr\`.

## Sequence (replaces the one above)

1. Fork branch `keitora-s5`: update checks off, herdr.dev fetches gated off, pane `PATH` prefix (V1), pane
   XDG (V16), status `pid` (V17), `NOTICE` (V20); fork tests; fetched into the fork repo.
2. `scripts/herdr-fork.json` + `scripts/herdr-fork-build.ps1` (V19, V20, V22); one scratch build.
3. `keitora_core::herdr_bundle` (V11) + `gpui/terminal` discovery + `FloorState::BundledMismatch`.
4. `gpui/terminal` `managed` (V5, V6, V7, V8, V16, V17, V21, R3) with fakes; gated isolated test.
5. App: `--terminals managed`, `--stop-managed-server`, `UpdateQuit` with the managed server, banner text
   (V12).
6. Separation test (V9), run under the guards with the live snapshot.
7. Bundle: Windows resources + macOS external binary (V13), vendored NSIS template (V18), pre-signing,
   summary.
8. Docs: packaging README, completion decision, 05-distribution note, FRICTION, #112 needs, owed list.
