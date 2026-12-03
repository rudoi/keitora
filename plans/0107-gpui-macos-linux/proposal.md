# 0107: GPUI on macOS and Linux

Row #107 (P10): a macOS build with Metal and a Linux smoke test. Every Windows-only path gets a
working `cfg`-gated equivalent or a documented `not_yet`. No Mac is at hand: the work lands with
cross-target `cargo check`/clippy from this machine, per-OS headless tests that CI runs once the
branch is pushed, and written smoke steps (`smoke.md`) for the human's macOS run at the end of the
loop. Windows behaviour stays byte-identical: every change is either new code under
`cfg(not(windows))`/`cfg(target_os = …)` or a shared refactor covered by the existing Windows tests.

## What the first look found (facts, checked on this machine)

1. **The GPUI app has never compiled for macOS.** `gpui-pre-macos 0.3.14` calls
   `Option::map_or_default` (3 sites in `src/window.rs`), which is still unstable on the pinned
   toolchain (1.96.1, rust#138099): `error[E0658]`. Nothing caught it because the macOS CI leg has
   never run on a tree with `gpui/` in it. A vendored patch set is needed (ADR-0003, as for
   `gpui-pre` and `gpui-pre-windows`).
2. **Off Windows, `-D warnings` fails on dead code the Windows-only callers leave behind:**
   `keitora-tasks/src/live_guard.rs` (`forbid`), `gpui/app/src/focus/managed.rs` (5 unused
   imports), `focus/isolated.rs` (`json`), `focus/pane.rs` (`shown_cursor`),
   `shell/instance.rs` (`Activate`, `ACTIVATE`, `parse_request`, `Secondary`),
   `gpui/terminal/src/isolated/session.rs` (3 unused imports). Linux type-checks completely
   otherwise; macOS does too once item 1 is patched (see the cross check, below).
3. **Cross-target checking works from Windows** with no SDK and no system install, given three
   check-only shims: a stand-in C compiler for `cc`-built C deps (`ring`, `libsqlite3-sys`) that
   reports itself as clang and writes empty objects (never linked: `cargo check` doesn't link);
   `RUST_FONTCONFIG_DLOPEN=on` for Linux's fontconfig probe; and, for macOS, an empty
   `shaders.metallib` in `gpui-pre-apple`'s build output, whose build script is gated on the
   *host* OS and so writes nothing on Windows (on a Mac it compiles the shaders at build time; V3). The Tauri
   app (`keitora`) is excluded from the Linux check (WebKitGTK's `glib-sys` needs pkg-config) and
   is not this task's.
4. **WSL (Ubuntu 22.04) has cargo but no C compiler or pkg-config**, so a native Linux GPUI build
   there needs system packages (`build-essential`, `libxkbcommon-dev`, …), which this lane may
   not install. The Linux smoke is owed (written steps), and CI's `ubuntu-latest` leg builds and
   tests natively.
5. **Already portable** (inventory): notifications, the close path (macOS release-quit exists),
   the updater's `.app` swap (`renamex_np`), the bundle tool's app + DMG + notarize/staple/verify
   (#106), the stream's Unix-socket transport, keitora-core's process/shell helpers.

## Decisions

- **D1 Cross check, scripted.** `scripts/cross-check.ps1 -Target macos|linux [-Clippy]` runs
  `cargo check` (or clippy with `-D warnings`) for `aarch64-apple-darwin` /
  `x86_64-unknown-linux-gnu` over the workspace minus the Tauri app, with the three shims
  (stand-in compiler in `scripts/cross-check/`, the Metal stub written after the build script's
  first run, the fontconfig switch). It links nothing and installs nothing (`rustup target add`
  only). Used by this task's validation and by future lanes; CI checks natively instead.
- **D2 Vendor `gpui-pre-macos` with a stable-toolchain patch.** `gpui/vendor/gpui-pre-macos/`
  with `perf/gpui-patches/gpui-pre-macos/0001-stable-toolchain.patch` (`x.map_or_default(f)` →
  `x.map(f).unwrap_or_default()`, behaviour identical), `PATCHED.md`, `LICENSE-APACHE`,
  `[patch.crates-io]` + `exclude`, and `apply.ps1` learns the crate. The Windows build doesn't
  compile this crate at all (macOS-only target dep).
- **D3 cfg hygiene.** Each item in finding 2 is gated to the platform that uses it, or made used.
  No behaviour change anywhere; the Windows build compiles the same items.
- **D4 Managed keitora-herdr on Unix.** `RealOps` gets a Unix implementation behind the same
  `ManagedOps` trait (the decision logic in `ensure`/`stop_for_update` is shared and already
  tested with fakes):
  - spawn detached in its own session (`setsid` via `pre_exec`), stdio to null, so sessions
    outlive the app (as `DETACHED_PROCESS` on Windows);
  - the socket's server PID from the peer credentials of a connection to it
    (`LOCAL_PEERPID` on macOS, `SO_PEERCRED` on Linux);
  - a PID's image from `proc_pidpath` (macOS) or `/proc/<pid>/exe` (Linux);
  - `alive` = `kill(pid, 0)`; `kill` = `SIGKILL` after re-checking the image (a reused PID is
    never ended, as on Windows); `runs_from` = any process whose image is the bundled exe (no
    console hosts off Windows);
  - **socket path length:** Unix sockets cap paths at 104 bytes (macOS) / 108 (Linux); the
    home's `config/keitora-herdr/herdr.sock` under `~/Library/Application Support/<id>/herdr`
    can pass that. When it would, the socket goes to a short per-user folder (decided at refine).
  The pure parts (path choice, `/proc` parsing, image comparison) get unit tests; the syscalls are
  compile-checked here and exercised by CI and the macOS smoke.
- **D5 Bundled build layout off Windows.** `herdr_bundle` gains the macOS layout: the build sits
  in its own folder inside the `.app` (not `Contents/MacOS`, which holds the app itself and must
  never be on a pane's `PATH`), exact location decided at refine against what cargo-packager can
  place and what codesign accepts; no ConPTY set off Windows. Linux: the same rule relative to
  the executable (`<exe dir>/herdr/keitora-herdr`), used by development runs; Linux packaging is
  `not_yet`. The bundle tool accepts a macOS sidecar (no ConPTY, exe without `.exe`), maps it into
  the `.app`, and codesigns it with the app's identity before the app is signed.
  `scripts/herdr-fork-build.py` learns a macOS host (no ConPTY staging, the Zig build for the
  host); its pin gets the macOS Zig archive and hash.
- **D6 App shell.** Single instance on Unix: an advisory lock (`flock`) on a file in the data
  folder plus a Unix socket for the existing activate request (`parse_request`, `ACTIVATE` become
  shared); macOS additionally gets LaunchServices' own single instance for Finder launches.
  macOS dock badge (`NSApp.dockTile.badgeLabel`) and reduced motion
  (`NSWorkspace.accessibilityDisplayShouldReduceMotion`) through `objc2-app-kit` (already in the
  graph via GPUI). Window-state work-area offset: `not_yet` (GPUI restores frames itself on macOS).
  Linux badge: `not_yet`.
- **D7 Present.** Eager present stays Windows-only: GPUI's macOS platform presents on demand
  through `CVDisplayLink`/`CAMetalLayer` already (FRICTION: "macOS and Linux are untouched"), so
  `EagerPresent::for_window` returning `None` is the right equivalent, documented in
  `present.rs`. The core glyph-animation patch is renderer-agnostic; on macOS moving glyphs are
  grayscale (no subpixel path), noted for the smoke.
- **D8 Updater.** macOS: the `.app` swap exists; the "installed" check must recognise an app in
  `/Applications` (or wherever its bundle sits) rather than NSIS's `uninstall.exe`. Linux: the
  updater reports "not supported on this platform" instead of choosing the NSIS installer.
- **D9 CI.** `ci.yml`'s 3-OS matrix already runs workspace clippy and tests; the vendored macOS
  crate is excluded like the others. The new Unix tests are `cfg(unix)`/`cfg(target_os)` gated
  so each OS runs its own. No new workflow.

## Not in scope (`not_yet`, documented in `gpui/FRICTION.md`)

Linux packaging and updates; the isolated perf harness and live perf counters off Windows; the
Windows work-area offset; Linux badge; Intel macOS (`darwin-x86_64`) updater channel.

## Owed to the human

The macOS hands-on run (`smoke.md`): build, launch, Metal present, typing latency, managed server,
DMG, updater swap. A Linux smoke (native build on a machine with the -dev packages). The first CI
run of the macOS and Linux legs.

## Binding revisions (refine cycle 1: adversarial fact-check)

One read-only review against the code, the cargo-packager and GPUI sources and the fork. Every
finding was real; these override the decisions above where they differ.

- **V1 Socket path (was "decided at refine").** The fork binds `<stem>-client.sock` beside
  `HERDR_SOCKET_PATH` (7 bytes longer) and has no fallback for a long path. The app's data folder
  on macOS is `$XDG_STATE_HOME` or `~/.local/state/com.keitora.gpui-preview` (`identity.rs`;
  kept, now written down in FRICTION), so the client socket is 90 + username bytes: past the
  103-byte limit for usernames over 13 characters. Rule (Unix only): when the client socket
  under the home would exceed 103 bytes, both sockets go to a short per-user folder, Linux
  `$XDG_RUNTIME_DIR/keitora-gpui/`, else `/tmp/keitora-gpui-<uid>/` (created 0700; refused if a
  symlink or owned by someone else), named `<12 hex of sha256(home)>.sock` so homes never
  collide. Windows keeps its pipe names, unchanged. The "everything under the home" invariant
  becomes "under the home, or the home's own short socket".
- **V2 Reaping.** A spawned server is our child: dropping the `Child` leaves a zombie that
  `kill(pid, 0)` reports alive, so stops would time out and block updates. The Unix spawn keeps
  the `Child` in a reaper thread that records its exit; `alive` consults that record for our
  children and `kill(pid, 0)` for adopted servers. SIGCHLD is never ignored.
- **V3 Metal.** Nothing enables `runtime_shaders`: the shaders are compiled by `xcrun metal` at
  build time. Kept that way (no startup shader compile). The cross check stubs an empty
  `shaders.metallib`. The macOS CI legs (`ci.yml`, `gpui-release.yml`) make sure Xcode's Metal
  toolchain is present (`xcrun -f metal`, else `xcodebuild -downloadComponent MetalToolchain`).
- **V4 Bundled build in the `.app`: `Contents/Resources/herdr/keitora-herdr`.** cargo-packager
  has no `files` map; `resources` land under `Contents/Resources` (the existing
  `herdr -> herdr` mapping), `external_binaries` only flat in `Contents/MacOS` (ruled out: the
  app would be on a pane's `PATH`). The packager signs every Mach-O in the bundle deepest first
  with the hardened runtime, so no separate sidecar signing on macOS (that step stays
  Windows-only). `herdr_bundle` finds it at `<Contents>/Resources/herdr` from
  `Contents/MacOS/<exe>`, Linux at `<exe dir>/herdr`. The updater's `check_whole` requires the
  herdr executable too when the bundle ships one.
- **V5 Spawn.** The fork runs `server` in the foreground; its own daemon spawn does `setsid`,
  null stdio and, on macOS, `HERDR_MACOS_SERVER_CONTEXT=user` (moves to the per-user Mach
  bootstrap so the server outlives a logout-scoped context). The app's Unix spawn does the same.
- **V6 Server PID.** `status` carries no PID: peer credentials of a connection to the API socket
  (`LOCAL_PEERPID` on macOS, `SO_PEERCRED` on Linux, which reports the listener; the managed path
  never hands off a live server). `gpui/terminal` takes a Unix-only `libc` dependency.
- **V7 Updater: nothing to build.** macOS already has `BundleInstaller` with its installed and
  location checks; Linux is already `Unsupported` (no manifest platform). What's owed is the stop
  before the swap: `stop_installed` is a stub off Windows today (V8).
- **V8 The app's managed wiring.** `focus/managed.rs`'s `bring_up`, `boot`, `watch_exit` and
  `stop` are ungated for Unix: `watch_exit` uses the reaper's record for a server we started and
  polls `alive` for one we adopted. `normalize_path`/`same_path` become OS-aware (Unix paths are
  case-sensitive and keep `/`), Windows output unchanged.
- **V9 Shell.** macOS: an `on_reopen` handler (a Dock click with no window open reopens one; the
  app has none today). Unix single instance: `flock` on a file in the data folder plus the
  activation socket under the V1 short-path rule, carrying the existing activate request.
  Dock badge and reduced motion through a macOS-only `objc2-app-kit` dependency with the
  `NSDockTile`, `NSAccessibility` and `NSWorkspace` features (0.3.2 is already in the lock).
- **V10 Minimum macOS 12.0.** The metallib targets 12.0; the bundle's `minimum_system_version`
  moves from 10.15 to 12.0, and the fork's macOS build targets the same.
- **V11 CI.** The Linux leg stays `continue-on-error` (P10: Linux gets a smoke, not parity); said
  so in FRICTION. The macOS leg is required and is what proves this task once pushed.
- **V12 D2 confirmed.** The three `map_or_default` sites are the only stable-toolchain blockers
  in the macOS/Linux GPUI crates.
- **V13 Translocation.** A quarantined app run from Downloads gets a new random path per launch,
  so the managed server would look like "another program" after a relaunch: managed mode is
  refused under AppTranslocation (or a `/Volumes/` mount) with the same message the updater
  gives.
- **V14 Pin per host.** `scripts/herdr-fork.json`'s `zig` entry becomes per-host
  (`windows-x86_64`, `macos-aarch64`), with the macOS archive's sha256 computed from the
  download.

### Sequence

1. Cross check script + cfg hygiene (clean `-D warnings` clippy for both targets).
2. Vendored `gpui-pre-macos` stable patch.
3. Bundled layout off Windows (`herdr_bundle`, bundle-tool sidecar on macOS, minimum 12.0,
   updater `check_whole`).
4. Unix managed server: short socket rule, spawn + reaper, peer PID, images, OS-aware paths.
5. App wiring: `focus/managed.rs` on Unix, translocation refusal.
6. Shell: single instance on Unix, `on_reopen`, dock badge, reduced motion.
7. Fork build on a macOS host (pin per host).
8. CI Metal toolchain step, FRICTION, `smoke.md`.

### Decisions taken while implementing

- **Path comparison stays as it is (V8's `normalize_path` part dropped).** It folds case and
  separators on every OS and is used in about 60 places, many tested with Windows-shaped paths
  on every OS. Making it OS-aware would churn those for little: macOS's default file system is
  case-insensitive, and the comparisons it guards are between the app's own paths.
- **macOS quits with its window instead of an `on_reopen` handler (V9).** The app has one
  window; rebuilding it on a Dock reopen would duplicate the launch path. Quitting with the last
  window (deferred behind an update's own close-then-swap) means a Dock click always launches it.
- **The short socket name hashes with FNV-1a, not SHA-256.** No new dependency; collisions
  between one user's homes are not a concern for 64 bits.
- **The Linux managed server is `not_yet`.** The Unix ops cover it, but no Linux fork build is
  pinned (the pin's Zig hosts are Windows x64 and Apple silicon macOS).

### Quality pass (code review, high)

Nine findings, all real; the fixes override V1 and V6/V9 where they differ:

- **The Unix home was refused.** `IsolatedTarget` (which `ManagedHome::new` runs) knew only
  Windows absolute paths and `USERPROFILE`'s live homes: on Unix the managed server could never
  start. It now takes Unix absolute paths and refuses `$HOME/.keitora` and `$HOME/.herdr`.
- **Sockets stay in the home (V1 revised).** A per-user `/tmp` folder is emptied by macOS's daily
  cleanup, and `$XDG_RUNTIME_DIR` differs between launches (desktop vs ssh), which would let two
  launches start two servers on one home. A long home gets `<home>/s.sock`; a home too long even
  for that is refused. The single-instance lock and socket live in the data folder.
- **An update's reopen isn't turned away.** The quitting copy gives up its single-instance lock
  just before the macOS update reopens the app.
- **Exact Unix image comparison, a reaper that never orphans a server, an exit watch that checks
  the PID still runs the bundled build, and Unix twins of the Windows-shaped managed tests.**
- **Owed, not done:** a macOS keitora-herdr in the release (the release builds the fork on
  Windows only); other Windows-shaped tests elsewhere in the workspace may surface on the first
  macOS and Linux CI runs.

### Rebase onto the real terminals and settings drawer

- **V3 reverted: the Metal shaders compile at runtime.** gpui-kit's `gpui_platform` dependency
  turns on `runtime_shaders`; the refine review's "nothing enables it" was wrong, and the first
  cross-check passed only on a hand-made stub. The CI Metal toolchain step is dropped (it would
  only slow Xcode 26 runners), the cross check stubs `stitched_shaders.metal`, and the macOS
  12.0 minimum stays (the version GPUI's shaders target).
- **The trunk's `local_time.rs` FILETIME helpers are Windows-only** and failed `-D warnings` on
  macOS and Linux: gated to Windows and tests.
