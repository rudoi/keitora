# 0086 / 05 — S5: Distribution (design only)

Part of `plans/0086-terminal-latency-ceiling.md`. **Implementation is out of scope until the user signs
off on real use.** Until then this is a design; every checklist below is an ordered list of future edits,
not work to start. It touches the backend, the Tauri packaging and CI. The fork it ships is specified in
[02](02-fork-stream-mode.md); the client that uses it is [03](03-stream-client.md) and
[04](04-pane-switch.md).

**Labels:** **[V]** = verified in code, with file:line (Keitora paths on ref `gpui-poc`, fork paths in
`D:/repos/keitora-herdr`, branch `keitora`); **[I]** = inference, to be confirmed when implementing.

## Requirements added at the review gate (user)

- **Stock herdr keeps running separately.** A user's own `herdr` (binary, server, sessions, sockets,
  config, `herdr update`) must keep working alongside `keitora-herdr` with no interaction: separate binary
  name (never on PATH), separate app dir and Keitora-owned home, separate sockets and pipes, the fork's
  self-update disabled, and panes inside `keitora-herdr` resolving `keitora-herdr` for hooks. A test in the
  S5 work starts both kinds of server in separate isolated homes and checks that neither sees the other.
- **Next step: S5 for the GPUI app**, after this work lands on `gpui-poc`. The GPUI app finds the bundled
  `keitora-herdr` and runs it as its own managed server in a dedicated home, so the user can test the byte
  stream the way it will ship. The user's live herdr is never touched.

## Decisions (settled)

1. **Name.** The binary and product are `keitora-herdr` (`keitora-herdr.exe` on Windows). The trademark
   note under "Licensing note" stays as general information.
2. **Discovery order.** The bundled build is checked first among the automatic steps (see D2 for how it
   sits against the two explicit overrides).
3. **Version gate.** For the bundled build an exact build-id match replaces the 0.9.5 floor.
4. **Self-update.** `herdr update` is disabled in the fork.
5. **Hooks.** The bundled directory is prepended to every pane's `PATH`, and `HERDR_BIN_PATH` points at
   the bundled binary for panes.
6. **CI.** The fork is built with a pinned Zig 0.16.0, on Windows and macOS, with caching.
7. **Signing.** Windows Authenticode is a new requirement. No step does it today.
8. **First switch.** One restart through the existing restart path.

## Facts this design rests on

- Keitora runs **its own** herdr home and server (`backend/herdr/env.rs:1-22`) and starts it itself
  (`RealHerdr::spawn_server`, `backend/herdr/real.rs:470-485`). `HerdrBackend::restart`
  (`backend/herdr/mod.rs:3197`) re-runs discovery (`self.ops.rediscover()`, `mod.rs:3220`;
  `RealHerdr::rediscover_with`, `real.rs:81-97`), resets the floor slot and does stop, start, reconcile
  and resume. Switching binaries is that path. It is not a migration [V].
- **The fork's server already sets `HERDR_BIN_PATH` for every pane.** `apply_pane_base_env`
  (`src/integration/env.rs:28-32`, called from `src/pane.rs:203`) sets it to
  `platform::launch_executable()`, which is `std::env::current_exe()` (`src/platform/mod.rs:182`; Linux
  override at `platform/linux.rs:93`). A server started from the bundled path therefore gives panes the
  bundled path with no fork change [V]. An earlier version of this doc said the server "doesn't appear to
  set" it; that was wrong. It is set after the `--env` extras (`pane.rs:196-203`), so a per-pane
  `--env HERDR_BIN_PATH=...` from Keitora would be overwritten anyway [V].
- What is still stock is the **fallback**: every integration script falls back to the bare name `herdr`
  when `HERDR_BIN_PATH` is empty (for example
  `src/integration/assets/claude/herdr-agent-state.ps1:32`, the `codex`, `antigravity_cli`, `copilot`,
  `cursor`, `devin`, `droid`, `grok`, `kimi`, `letta` siblings, and
  `src/integration/assets/hermes/__init__.py:28`). After the rename that name no longer exists [V].
- `status server --json` reports `build_info::version()` (`src/api/server.rs:563`,
  `src/cli/status.rs:95`). For a non-stable channel that is `<base>-<channel>.<build_id>`
  (`src/build_info.rs:14-20`), fed by `HERDR_BUILD_CHANNEL` and `HERDR_BUILD_ID` (`build.rs:3-5`). The
  protocol constant is `PROTOCOL_VERSION = 22` (`src/protocol/wire.rs:20`) [V].
- **A pre-release version string fails the current floor.** `parse_version` (`deps/floor.rs:47-54`)
  accepts any semver, and `0.9.5-keitora.<id>` is **below** `0.9.5` in semver precedence, so
  `judge_version` (`floor.rs:63-79`) would report `TooOld` for the fork. The exact-match gate is therefore
  not optional [V].
- Apache-2.0 §6 grants no trademark rights; the fork keeps `LICENSE` (Apache-2.0, `LICENSE` at the fork
  root) [V].
- The fork already pins Zig `0.16.0` and the Windows ConPTY packager exists:
  `.github/workflows/build-artifacts-manual.yml:72-76` and `release.yml:133-136` (both use the third-party
  action `vercel-labs/setup-zig`), `scripts/package_windows_conpty.ps1/.py`, metadata in
  `packaging/windows/conpty.json` (package `Microsoft.Windows.Console.ConPTY`, MIT, per-arch `sha256` of
  `conpty.dll` and `OpenConsole.exe`) [V].
- The fork looks for the ConPTY runtime **beside its executable**: `<exe dir>/conpty/conpty.dll` and
  `<exe dir>/conpty/x64/OpenConsole.exe` (`src/platform/windows/notifications.rs:161`;
  `scripts/package_windows_conpty.py:23, 323`) [V]. The bundle must keep that layout.

## Where discovery lives today, and for the GPUI app

- **Tauri app today.** Discovery is `discover_exe` / `discover_exe_with`
  (`src-tauri/src/backend/herdr/env.rs:474, 534`), consuming helpers that are already Tauri-free in
  `crates/keitora-tasks/src/config.rs` (`herdr_on_path`, `herdr_release_paths`, `herdr_well_known_paths`,
  `herdr_bin_candidates`, `is_executable_file`; `HERDR_EXE_NAME` at `config.rs:2579-2581`). There is **no**
  `src-tauri/src/config.rs`; an earlier version of this list pointed at it [V].
- **GPUI app on `gpui-poc`.** The workspace has `gpui/model`, `gpui/terminal`, `gpui/backend` and
  `gpui/app` (`Cargo.toml` members). `gpui/backend` is **only the seam**: the async `Backend` trait, its
  `Event` stream and a deterministic `MockBackend` (`gpui/backend/src/lib.rs`). It has no herdr discovery,
  no process spawning and no `keitora-tasks` dependency (`gpui/backend/Cargo.toml`). `gpui/app` depends on
  it plus `keitora-terminal`, and runs against the mock. Plan 0084 R2 says moving backend logic out of
  `src-tauri` is **deferred** until the real backend is wired up, and the roadmap
  (`plans/gpui-poc-roadmap.md:14`) names the Tauri-free library crate as the goal. It does not exist yet [V].
- **Where it lands.** The bundled-path resolver is the one function that must be shared, so it goes in
  `crates/keitora-tasks` (already Tauri-free, already holds the other `herdr_*` path helpers) as
  `bundled_herdr_dir(current_exe: &Path) -> Option<PathBuf>`. `discover_exe_with` moves with the rest of
  `backend/herdr` into the future backend library crate, and calls it. Until that crate exists, the Tauri
  app is the only consumer. The GPUI app gets discovery for free when it adopts the backend crate [I].
- **GPUI packaging.** None. `gpui/app/Cargo.toml` has one `[[bin]]` (`keitora-gpui`) and features
  `screenshot` and `perf`; there is no bundle config, installer, signing or updater, and `gpui/FRICTION.md`
  records that the branch is never pushed and CI does not build it. So a GPUI release is a separate piece
  of work. This design only fixes the **layout contract** it must follow: `keitora-herdr(.exe)` and
  `conpty/` sit in the same directory as the app binary, which is what `bundled_herdr_dir` resolves [V/I].

## Design: the bundled build

### D1. Layout and sidecar

> **GPUI app (#126, 2026-11-29):** S5 was applied to the GPUI app only, with D7's alternative: the
> bundled build sits in a **subfolder**, `<install>\herdr\keitora-herdr.exe` with
> `<install>\herdr\conpty\…`, and `bundled_herdr_dir` returns that folder, so only it goes on a pane's
> `PATH`. The Tauri layout below is unchanged and not implemented.

- Windows install directory (beside `keitora-app.exe`; the Tauri `mainBinaryName`,
  `src-tauri/tauri.conf.json`): `keitora-herdr.exe`, `conpty/conpty.dll`, `conpty/x64/OpenConsole.exe`,
  `conpty/arm64/OpenConsole.exe`, plus the fork's `conpty/herdr-conpty.json` marker if the packager emits
  it (`package_windows_conpty.py:23`).
- macOS: `Keitora.app/Contents/MacOS/keitora-herdr`, beside the app binary.
- It ships as a Tauri `externalBin`, like `keitora-cli`. `conpty/` is **not** covered by `externalBin`
  (one file per entry). It needs `bundle.resources` mapped so it lands next to the sidecar [I]. Tauri's
  resource placement rules (a `_up_` quirk for `../` sources) must be checked against the real NSIS output
  before relying on them.

### D2. Discovery

Order in `discover_exe_with` (`env.rs:534`), first hit wins:

1. `[pty] herdr_bin`, then `KEITORA_HERDR_BIN` (unchanged; the `named` block at `env.rs:545-548`).
2. **New: the bundled build** at `bundled_herdr_dir(current_exe)/<EXE_NAME>`, when it is an executable file.
3. `herdr` on the process `PATH`, well-known locations, standalone releases, login-shell `PATH`
   (unchanged; the stock-herdr fallbacks, now for dev setups and for the transition).

"Checked first" is read as first among the **automatic** steps. The two explicit overrides stay above it
so a dev/test pin and a user's deliberate choice still work (`ServerExe::resolve`'s `explicit` flag,
`real.rs:637`, depends on it). When an override points at a stock herdr, the stream client is unavailable
and pane display falls back to the existing attach path ([03](03-stream-client.md)). Flagged for the user
in the proposal.

A bundled hit is **not** `explicit`. `ServerExe::resolve` (`real.rs:637-657`) would then match the server
process by file stem. Today the discovered stem is `herdr`; the bundled stem is `keitora-herdr`. The cold
process scan (`real.rs:540`) therefore needs the bundled path matched as `ServerExe::Canon`, so a bundled
server is recognised by canonical path. The old stock server (stem `herdr`) is not matched by the new
scan; status and stop go through the herdr CLI, not the scan, so the first switch is unaffected [I].

### D3. Exe name

One constant, `HERDR_EXE_NAME`, becomes the single source: `keitora-herdr.exe` on Windows, `keitora-herdr`
elsewhere. It is used for **bundled** lookups only. The stock-herdr fallbacks (steps 1 and 3) keep looking
for `herdr(.exe)`, because a user-named or PATH-installed stock herdr is still a valid, if non-stream,
choice. So there are two names, `BUNDLED_EXE_NAME` and the existing stock one, not one rename [I].

### D4. Version gate (exact build id)

- The bundled build is identified by `(version string, protocol)`: version
  `<base>-keitora.<build_id>` from `status server --json`, protocol `22`.
- The expected build id is the **first 12 hex characters of the fork commit**, pinned in a new file
  `scripts/herdr-fork.json` (repo URL, full commit, Zig version and archive sha256). CI sets
  `HERDR_BUILD_CHANNEL=keitora` and `HERDR_BUILD_ID=<12 chars>` when building the fork, so the version string
  is derived, not hand-typed.
- Keitora learns the expected value at build time (a `src-tauri/build.rs` `cargo:rustc-env` read of
  `scripts/herdr-fork.json`) and exposes it as `HERDR_BUNDLED_VERSION`. `src-tauri/build.rs` exists [V].
- `judge_version` (`floor.rs:63`) gets a bundled branch: when the binary in use is the bundled one, an exact
  string match is `Ok`, a mismatch is a new `FloorState::BundledMismatch { found, want }` (not `TooOld`: there
  is nothing to upgrade by installing), and the protocol check stays first. `HERDR_FLOOR` (`floor.rs:12`)
  and `HERDR_PROTOCOL` (`floor.rs:14`) still govern every non-bundled herdr.
- A floor branch is needed in every place that compares to the floor: `deps/doctor.rs:63, 84`,
  `deps/tier1.rs:314`, `deps/tier2.rs:142`, `deps/manifest.rs:263`, and `effective_floor`
  (`deps/service.rs:303`).

### D5. Layout, upgrade and install tiers

- `classify_layout` (`deps/preflight.rs:47-65`) gets a new `InstallLayout::Bundled`, decided by
  "path equals the bundled path". It is checked **before** the managed/standalone cases.
- `upgrade_route` (`preflight.rs:182`) returns a "Keitora update" route for `Bundled`: the herdr install
  tiers (`tier1` vendor script, `tier2` direct download) are never offered, and `choose_tier`
  (`preflight.rs:143`) refuses them while the bundled build is in use. Upgrades come only from Keitora's own
  updater, which replaces the whole install, bundled build included [I].
- `deps/upgrade.rs` keeps its rule that nothing calls `shutdown()` (module doc, `upgrade.rs:1-9`). It is
  not used for bundled upgrades.
- The doctor row (`doctor.rs:60-99`) for the bundled build shows the version string and "bundled", with
  no `floor` and no Upgrade action; on `BundledMismatch` it says "reinstall Keitora".

### D6. `herdr update` is disabled in the fork

- `update::self_update` (`src/update.rs:2109`) returns an error first thing:
  `"self-update is disabled in keitora-herdr; update Keitora instead"`. The `herdr update` dispatch
  (`src/main.rs:581-600`) already prints errors that start with `self-update is disabled`.
- The background checks stay off (Keitora already writes `[update] version_check = false`,
  `manifest_check = false`, `env.rs:19-21, 995-996`). Make that the compiled default in the fork too
  (`src/config/model.rs`, `update` section near `:42`), so a bare `keitora-herdr` never phones home.
- Remove or repoint the manifest URL constants (`update.rs:25-27`) so no code path can fetch
  `herdr.dev`. The fork's `distribution/` payloads (`latest.json`, `install.ps1`, ...) are not shipped.

### D7. Hooks and panes

- **`HERDR_BIN_PATH`** needs no fork change (see Facts): the bundled server sets it to the bundled path.
  The fork still has to change the **fallback** name in the integration scripts and `hermes/__init__.py` to
  `keitora-herdr`, so a pane without the variable does not look for a missing `herdr`. That belongs in
  [02](02-fork-stream-mode.md) item 9 (rename). **Action for 02:** add the fallback rename.
- **`PATH`.** Keitora prepends the bundled directory to pane `PATH`: `pane_env_with` (`env.rs:802`) gets a
  `bundled_dir` input beside `alias`, giving `alias, bundled dir, agent exe dir, base`
  (`pane_path_with`, `env.rs:874`, which has order tests at `env.rs:1354-1375`). Same for
  `pane_shell_env` (`env.rs:826`) so a hand-started agent in a shell pane resolves it. Call sites:
  `backend/herdr/mod.rs:1019` and `backend/herdr/strict.rs:482`.
- **Windows caveat.** The bundled directory there is the whole app install directory, so prepending it also
  exposes `keitora-app.exe` and `keitora-cli.exe` to panes. `keitora-cli.exe` is already reached through the
  alias mirror (`keitora_alias_dir`, `env.rs:~850`). If exposing the app directory is unwelcome, the
  alternative is to stage `keitora-herdr.exe` and `conpty/` in a subdirectory and have `bundled_herdr_dir`
  return that. This needs a decision at implementation time [I].
- **Hook files Keitora writes** (`src-tauri/src/codex_hooks.rs`, `antigravity_hooks.rs`) own only the
  `keitora` entry and leave herdr's `herdr-agent-state` entry alone
  (`antigravity_hooks.rs:6, 94, 185`). The fork must **not** rename that key, or Keitora's merge and restore
  logic (`antigravity_hooks.rs:726-741` tests) would treat it as foreign. Neither file needs a change for
  this work; `codex_hooks.rs` does not mention a herdr binary name.
- **Shared user-level state.** `herdr integration install` writes the user's real `~/.claude` and
  `~/.codex` (`mod.rs:9470` comment), which a stock herdr on the same machine also reads. Hooks written by
  the fork call `$HERDR_BIN_PATH`, so they point at whichever server started the pane, but a pane started
  by a stock herdr would call the fork's script. Open question: confirm the install paths are shared, and
  whether the fork should write them under distinct names (`src/integration/targets.rs`) [I].

### D8. CI: building the fork

- A new job builds the fork for `x86_64-pc-windows-msvc` and `aarch64-apple-darwin` (macOS-latest). The
  Keitora release today builds an x64 Windows installer and an Apple Silicon dmg only
  (`release.yml:1-10`, installer glob at `:88`), so those two targets match.
- **Zig 0.16.0, pinned and cached.** Keitora's workflows deliberately use only `actions/*`
  (`release.yml:3`, `.github/actions/*`), but the fork's own workflows use `vercel-labs/setup-zig`. That is
  a policy conflict to resolve with the user: either allow one SHA-pinned third-party action, or (the
  default of this design) a script step that downloads the pinned Zig archive and verifies the sha256 from
  `scripts/herdr-fork.json`, then caches the extracted toolchain with `actions/cache@v6` (the pattern in
  `.github/actions/setup-rust/action.yml` and `save-rust-cache`: restore always, save from `main` only).
- Cache the Cargo `target/` (key prefix like `cargo-release`, `release.yml:72-77`) and the Zig global cache
  (`~/.cache/zig`, `%LOCALAPPDATA%\zig`) keyed on the Zig version and `vendor/libghostty-vt.vendor.json`.
  Delete `.zig-cache`, `vendor/libghostty-vt/.zig-cache` and `zig-out` before the build, as the fork's own
  workflow does (`build-artifacts-manual.yml:95-96`).
- **libghostty-vt vendor patches.** The fork vendors libghostty-vt with its own patches
  (`vendor/libghostty-vt.vendor.json`). CI must build from that vendored tree, never a fresh upstream
  libghostty; each fork rebase re-checks that the vendor manifest and patches still apply.
- The fork is checked out at the **pinned commit** from `scripts/herdr-fork.json` with a second
  `actions/checkout` (`repository:`, `ref:`, `path:`). The fork is currently never pushed, so **where it is
  hosted and who can read it is an open prerequisite**. Without a reachable repo, CI cannot build it.
- Build command (fork `Cargo.toml` at the root): `cargo build --release --locked --target <triple>` with
  `HERDR_BUILD_CHANNEL=keitora` and `HERDR_BUILD_ID=<12 chars>`, then verify the result: run
  `keitora-herdr --version` and require the version string from D4 (this is a CI step on a runner, not part
  of the design phase).
- Windows additionally runs the fork's ConPTY packager
  (`scripts/package_windows_conpty.ps1`, checksums in `packaging/windows/conpty.json`) to produce
  `conpty/`.
- `scripts/stage-sidecars.mjs` stages both: add a second `sidecars` entry that copies the fork's output to
  `src-tauri/binaries/keitora-herdr-<triple>[.exe]`, and copy `conpty/` beside it. The "herdr is the PTY
  backend and is not bundled" comment (`stage-sidecars.mjs:53`) is removed. The array is at `:54` and the
  loop at `:56-61`. The staging script **does not build the fork** (it only copies a prebuilt artifact
  that CI or a developer supplies), so everyday `tauri dev` and `cargo build` stay unaffected [I].
- `src-tauri/tauri.bundle.conf.json` (`bundle.externalBin: ["binaries/keitora-cli"]`) gets
  `"binaries/keitora-herdr"`, and a `bundle.resources` entry for `conpty/`.
- `ci.yml` (the `rust-os` matrix, `ci.yml:40-50`) does not build the fork. Only `release.yml`'s two Windows
  and two macOS jobs (`:65, :112, :188, :233`) and a `pull_request` path trigger on
  `scripts/herdr-fork.json` do. That keeps PR CI cost unchanged.

### D9. Signing

- **Windows Authenticode is new.** `release.yml` has no Windows signing: the Windows jobs sign only the
  updater artifact (`TAURI_SIGNING_PRIVATE_KEY`, `release.yml:148-152`), which is an updater signature, not
  Authenticode. An unsigned `keitora-herdr.exe` that spawns console hosts and installs hooks invites
  SmartScreen and AV trouble.
- Sign **all** executables Keitora ships: `keitora-app.exe`, `keitora-cli.exe`, `keitora-herdr.exe`, and
  the NSIS installer. `conpty.dll` and `OpenConsole.exe` come from the Microsoft package, so verify rather
  than re-sign them (`signtool verify /pa`) [I].
- Mechanism, in order: (a) choose a certificate provider (a standard code-signing certificate, an EV one,
  or a cloud signing service); (b) store the credential in the `release` environment, used only by the tag
  job `build-windows-release` (the same isolation as the updater key, `release.yml:3-10, 112-116`);
  (c) sign through Tauri's Windows signing hook (`bundle.windows.signCommand` or
  `certificateThumbprint` in an overlay produced by `scripts/bundle-overlay.ts`, which already builds the
  tag-only config). Whether Tauri signs `externalBin` sidecars with that hook must be checked; if not, sign
  the staged `src-tauri/binaries/keitora-herdr-*.exe` in `stage-sidecars.mjs` before bundling [I].
- The provider choice has a **cost** and a lead time; take it to the company finance owner (CFO/COO) before
  committing. Third-party signing actions conflict with the `actions/*`-only policy above, so a CLI-based
  provider fits better.
- **macOS.** `keitora-herdr` is a nested executable in `Contents/MacOS`. The tag job already signs the
  bundle with a pinned identity under the hardened runtime (`src-tauri/tauri.conf.json` `macOS`,
  `entitlements.plist`) and notarizes (`release.yml` step "Build, notarize and verify the signed dmg",
  `:364`). Add to that step's verification: `codesign --verify --deep --strict` must cover
  `keitora-herdr`, and its designated requirement must equal the app's. The fork does not need JIT or other
  new entitlements, but confirm with the real notarization run [I].

### D10. First switch

One restart through the existing path, no migration. Order of events when a user installs the first Keitora
that bundles the fork:

1. Keitora launches. The old `herdr` server (stock, from the previous install) may still be running on
   Keitora's isolated socket, because herdr keeps sessions alive across a Keitora restart.
2. Start-up discovery now finds the bundled binary (D2). The status loop judges the **running** server
   against the exact build id (D4) and reports `BundledMismatch`/`RestartToFinish`-style state, with a
   "restart herdr to finish switching" action. It does not auto-restart: agents would restart and resume,
   so it is the user's click, not a surprise.
3. The click calls `HerdrBackend::restart` (`mod.rs:3197`): rediscover (picks the bundled path), mark
   sessions owed, `floor.reset()`, then stop, start with the new binary, reconcile, resume. Agents resume;
   they do not continue (`resume.rs`, `ResumeDecision`).
4. After the restart the floor slot reads `Ok` for the bundled build.

Check at implementation time: `server stop` is issued by the **new** binary against the **old** server.
Both speak protocol 22 (`wire.rs:20`) and the fork's appended hello is specified to decode safely under 22
([02](02-fork-stream-mode.md) Tests), so this should work, but it is [I] until tried.

Rollback is the reverse: remove the bundled binary (or set `[pty] herdr_bin`), restart.

### D11. Upstream cadence

Rebase the fork on each herdr release (it carries the perf commits plus the stream). Split H1+H2 and H3 into
upstream PRs later. A rebase changes the commit, so it changes the build id, so it changes
`scripts/herdr-fork.json`, which is the single place Keitora's expected version comes from.

## Ordered checklists

Each list is in dependency order. Nothing here starts before sign-off.

### A. Fork side (files in `D:/repos/keitora-herdr`; the details live in [02](02-fork-stream-mode.md))

1. Rename the binary/product strings to `keitora-herdr`: `Cargo.toml` (`[package] name`, `homepage`,
   `repository`), CLI help and `status` output (`src/cli/spec.rs`, `src/cli/status.rs`), and the integration
   fallback names (`src/integration/assets/*/herdr-agent-state.ps1` and `.sh`, `hermes/__init__.py:28`).
   Keep the `herdr-agent-state` hook key. **New for 02.**
2. Disable self-update (`src/update.rs:2109`, `:25-27`; `src/config/model.rs`) per D6.
3. Keep `LICENSE`; mark modified files per [02](02-fork-stream-mode.md).
4. Make `HERDR_BUILD_CHANNEL` / `HERDR_BUILD_ID` the build-identity inputs (already honoured by
   `src/build_info.rs`, `build.rs`); no code change, but document the values CI sets.
5. Confirm the packaged ConPTY layout (`conpty/` beside the exe) is what the Keitora bundle reproduces.

### B. Keitora backend (Rust)

1. `crates/keitora-tasks/src/config.rs`: add `BUNDLED_EXE_NAME` and `bundled_herdr_dir()`; keep
   `HERDR_EXE_NAME` (`:2579-2581`) for stock lookups.
2. `src-tauri/src/backend/herdr/env.rs`: add the bundled step (D2) in `discover_exe_with` (`:534`) and its
   doc list (`:461-473`); thread it through `DiscoveryInputs` (`:446`) so tests inject it; update the
   searched-places messages (`path_candidates`, `:500`).
3. `src-tauri/src/backend/herdr/real.rs`: match a bundled server by canonical path (`ServerExe`, `:622`).
4. `src-tauri/build.rs` + `scripts/herdr-fork.json`: derive `HERDR_BUNDLED_VERSION` (D4).
5. `src-tauri/src/deps/floor.rs`: bundled exact-match branch and `FloorState::BundledMismatch`; update
   `deps/service.rs:303` (`effective_floor`) and `deps/doctor.rs:60-99`.
6. `src-tauri/src/deps/preflight.rs`: `InstallLayout::Bundled`, `classify_layout` (`:47`), `choose_tier`
   (`:143`), `upgrade_route` (`:182`); `deps/tier1.rs`, `deps/tier2.rs`, `deps/manifest.rs` need no
   behavioural change, but their `exe_name()` uses (`manifest.rs:63`, `tier1.rs:175`, `tier2.rs:163, 203`)
   stay on the stock name.
7. `env.rs`: `pane_env_with` (`:802`) and `pane_shell_env` (`:826`) take the bundled dir (D7); update the
   two call sites (`mod.rs:1019`, `strict.rs:482`) and the order tests (`env.rs:1354-1375`).
8. Tests for every new branch (AGENTS.md: new Rust logic ships with `#[cfg(test)]` coverage): discovery
   order, canonical match, exact-match gate, layout classification, pane `PATH` order.

### C. Packaging and CI

1. `scripts/herdr-fork.json`: repo, commit, Zig version, Zig archive sha256.
2. `scripts/stage-sidecars.mjs` (`:53-61`): stage the fork binary and `conpty/`.
3. `src-tauri/tauri.bundle.conf.json`: `externalBin` entry and `resources` for `conpty/`.
4. `.github/workflows/release.yml`: fork checkout, pinned Zig, caches, fork build, `--version` check, feed
   the staging step; both Windows and both macOS jobs.
5. Windows Authenticode (D9): credential in the `release` environment, `scripts/bundle-overlay.ts`
   overlay, verify with `signtool verify /pa`.
6. macOS: extend the verification step in `release.yml` (`:364`) to cover the nested binary.
7. `CONTRIBUTING.md`: how to build the fork locally and supply it to `yarn tauri:bundle`.

### D. GPUI app (later)

1. Adopt the backend library crate (when it exists) so `discover_exe_with` and `bundled_herdr_dir` are
   shared.
2. When it gets packaging, lay out `keitora-herdr(.exe)` and `conpty/` beside `keitora-gpui(.exe)`.
3. Its signing and updater are separate work, not covered here.

## Licensing note

General information, not legal advice: Apache-2.0 §6 grants no trademark rights. Renaming the binary and
product strings to `keitora-herdr` reduces confusion with the upstream mark but does not by itself settle
the question. Confirm with outside counsel before distributing. Distribution also carries Apache-2.0
conditions (keep `LICENSE` and notices, mark modified files) and MIT notices for the bundled ConPTY runtime
(`packaging/windows/licenses/`).

## Risks specific to this workstream

- **Fork burden.** A rebase per herdr release, Zig in CI, signing, and one maintainer.
- **Fork hosting.** CI needs a reachable pinned fork; today it is never pushed.
- **Policy clash.** Third-party Zig and signing actions versus the `actions/*`-only rule.
- **Signing cost and lead time.** A Windows certificate (or service) must exist before the first shipped
  build; this is a new recurring cost.
- **Pre-release version in semver.** Any code that parses the fork's version as plain semver
  mis-orders it (D4); the bundled branch must come first in every floor check.

## Out until the user signs off

Running the fork as Keitora's real herdr server, bundling and shipping, changes to the Tauri app, upstream
PRs, pushing anything.
