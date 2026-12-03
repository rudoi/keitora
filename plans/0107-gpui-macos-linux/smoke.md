# macOS and Linux smoke

For the human's hands-on run once the branch is pushed. Nothing here was run on a Mac or a Linux
desktop: this branch was type-checked and linted for both from Windows (`scripts/cross-check.ps1`),
and its per-OS tests run in CI. Record each step's result (pass / fail + notes) under it.

## macOS (Apple silicon, macOS 12 or later)

### 0. Prerequisites

- Xcode's command-line tools (the build needs no Metal compiler: GPUI compiles its shaders when
  the app starts).
- rustup (the pinned toolchain installs itself from `rust-toolchain.toml`), Python 3, and `pwsh`
  only for the bundle step (or run the bundle binary directly, as below).
- A throwaway data folder for every run: `export KEITORA_GPUI_DATA_DIR=$(mktemp -d)`.

### 1. Build and the headless tests

```sh
cargo build -p keitora-gpui
cargo test --workspace -j 4
```

- [ ] Builds (the vendored `gpui-pre-macos` is used), and the first window draws (the Metal
      shaders compile at startup; note any delay before the first frame).
- [ ] Tests pass, including the Unix-only ones: `managed::unix` (private socket folder, process
      images, reaping, peer PID), `shell::instance` (Unix single instance), the updater's
      `bundle` swap (`renamex_np`).

### 2. Launch and Metal present (mock terminals)

```sh
cargo run -p keitora-gpui
```

- [ ] The window opens with the rail and the focus view; resizing is smooth, nothing tears or
      flickers, text is crisp on a Retina display.
- [ ] Switch macOS appearance (System Settings > Appearance) dark and light: the app follows.
- [ ] A long rail title scrolls (marquee). Moving glyphs are grayscale on macOS (no subpixel
      text): note whether that is visible.
- [ ] Turn on System Settings > Accessibility > Display > Reduce motion, relaunch: the marquee
      and animations stay still.

### 3. Typing latency

- [ ] With the managed server (step 4), type quickly into a pane (a shell, then an editor like
      `vim`): echo feels immediate, no stalls. Note the feel against the Windows build. (The perf
      harness is Windows-only; this is a by-hand check.)

### 4. Managed keitora-herdr

Build the fork for this Mac and put it where a development run finds it (`<exe dir>/herdr`):

```sh
python3 scripts/herdr-fork-build.py --fork <a keitora-herdr checkout or URL>
mkdir -p target/debug/herdr
cp target/keitora-herdr/*/sidecar/herdr/keitora-herdr target/debug/herdr/
cargo run -p keitora-gpui -- --terminals managed
```

- [ ] The build script downloads the pinned macOS Zig (hash checked), builds, and prints the
      pinned version.
- [ ] Panes open on the managed server; `ps -o pid,pgid,sess,command -p <pid>` shows the server
      in a session of its own (not the app's).
- [ ] Quit the app, relaunch: the panes come back on the same server (adopted, not restarted).
- [ ] `cargo run -p keitora-gpui -- --stop-managed-server` stops it and exits 0.
- [ ] With a long `KEITORA_GPUI_DATA_DIR` (over about 55 characters), the server's socket is
      `<data dir>/herdr/s.sock` (`ls <data dir>/herdr`), and the app still finds the server.

### 5. Single instance and windows

- [ ] Launch a second copy from a terminal: it exits and the first window comes to the front
      (the lock and `i-<hash>.sock` are in the data folder).
- [ ] Close the window (Cmd-W): the app quits; clicking its Dock icon launches it again.
- [ ] A worktree that needs input shows its count as the Dock badge; it clears when answered.
- [ ] Past nine, the Dock badge shows the full count (10, 11, …), not "9+".
- [ ] The menu bar has the app menu (Check for Updates…, Services, Hide, Hide Others, Quit),
      File (Close Window), Edit, View (Enter Full Screen) and Window (Minimize, Zoom, Close
      Window). Cmd-Q with a session running asks to stop sessions first; Check for Updates…
      shows the check's result; Cmd-H, Cmd-M and Ctrl-Cmd-F work; Edit's items work in a text
      field.
- [ ] Launched from the Dock (not a terminal), a shell in a managed pane has the login shell's
      `PATH`: `echo $PATH` lists `/opt/homebrew/bin` (or `/usr/local/bin`) and `~/.local/bin`, and
      `which claude` finds it. (Quit the managed server first if one is still running from an
      earlier build: it keeps the `PATH` it started with.)

### 6. Bundle and DMG

```sh
cargo run -q -p keitora-gpui-bundle -- --jobs 4 --sidecar-dir target/keitora-herdr/<build id>/sidecar
```

- [ ] An unsigned `KeitoraPreview_<v>_aarch64.dmg` lands in `target/gpui-bundle/<v>/`.
- [ ] Mount it: `Keitora Preview.app/Contents/Resources/herdr/keitora-herdr` is there, and
      nothing but the app is in `Contents/MacOS`.
- [ ] Opened from the mounted DMG (or from Downloads before moving it): the app runs, and asking
      for managed terminals says to move it to Applications.
- [ ] Dragged to Applications and opened (right-click > Open, unsigned): managed terminals work
      from the installed copy.
- [ ] With a Developer ID identity and notary key in the environment (see
      `gpui/packaging/README.md`), the bundle signs, notarizes, staples and passes its own
      `codesign --verify --deep --strict` and `spctl --assess` checks, including the nested
      `keitora-herdr`.

### 7. Updater swap

- [ ] Step 1's tests cover the swap itself (`renamex_np`, rename fallback, required files,
      including `Contents/Resources/herdr/keitora-herdr`).
- [ ] After the first real `gpui-v` release is promoted: an installed older preview in
      Applications offers the update, stops its managed server, swaps the bundle and reopens
      (the reopened copy runs; it isn't turned away by the quitting one's single-instance lock).
      A release bundles no macOS keitora-herdr yet (the fork is built on Windows only there).

## Linux (informational; P10: a smoke, not parity)

Needs the -dev packages CI installs: `libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev
libfontconfig-dev` (and `build-essential pkg-config`).

```sh
export KEITORA_GPUI_DATA_DIR=$(mktemp -d)
cargo test --workspace --exclude keitora -j 4
cargo run -p keitora-gpui
```

- [ ] Tests pass.
- [ ] The window opens under X11 and under Wayland; mock terminals type and render.
- [ ] Single instance: a second launch hands off and exits.
- `not_yet` on Linux: the managed server (no Linux fork build is pinned), packaging, updates,
  the badge and the reduced-motion setting.
