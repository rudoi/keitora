# #126: owed to the human, and what #112 needs

## Owed to the human

- **A live smoke of `--terminals managed`**, after #103's real-use sign-off: an installed Keitora
  Preview with the sidecar starts its managed server in `%LOCALAPPDATA%\com.keitora.gpui-preview\herdr`,
  panes open on it, an agent's hooks find `keitora-herdr`, quitting leaves the server running, the next
  launch adopts it, and the user's own herdr is untouched (`scripts/gpui-live-snapshot.ps1` before and
  after). Nothing here ran a managed server outside an isolated home.
- **A real install and upgrade with the sidecar** (the #111 smoke, plus): the installer stops a
  running managed server and replaces `herdr\`; uninstall stops it and removes `herdr\`; no
  `keitora-herdr.exe` or `OpenConsole.exe` is left running from the install folder.
- **Naming.** Before any public release under a herdr-derived name (`keitora-herdr`), check the name
  with outside counsel. (General information only: Apache-2.0 grants no trademark rights. Not legal
  advice.)
- **The fork's line.** After #126 lands, fast-forward the fork's `keitora` branch to `keitora-s5`
  (`068a218`), so the next fork change doesn't fork the pin.
- **Hosting the fork.** It is not pushed anywhere; CI can't build it until it is (#112's
  prerequisite).

## What #112 needs

- Check out the fork at the pinned commit (`scripts/herdr-fork.json`) on the Windows release job,
  with Zig 0.16.0 pinned by sha256 (the pin's `zig` block) and cached (the Zig global cache, keyed on the
  Zig version and the fork's `vendor/libghostty-vt.vendor.json`) beside the Cargo target cache.
- Run `python scripts/herdr-fork-build.py --fork <checkout>`: it builds with the pinned build channel
  and id, checks the version, stages the exact ConPTY set from the pinned NuGet package and writes the
  licenses and `build-info.json`.
- Authenticode-sign `sidecar\herdr\keitora-herdr.exe` before bundling (cargo-packager doesn't); verify
  `conpty.dll` and `OpenConsole.exe` with `signtool verify /pa`, never re-sign them; refresh
  `build-info.json`'s hash after signing.
- Bundle with `-SidecarDir <sidecar>`; the installer then carries the server as part of the one unit
  #111's updater replaces.
- macOS: the fork's macOS build and its place in the `.app` are #107's.
