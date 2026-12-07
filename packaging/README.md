# Packaging the app

There is one identity. `pwsh scripts/bundle.ps1` bundles the app (`keitora-app`) for release
on the machine it runs on, under the **Tauri Keitora's own identity**, so its installer replaces a
Tauri install in place and an installed Tauri Keitora updates itself into it. That the Tauri
updater finds and accepts these files is proved by the frozen oracle,
`tools/keitora-bundle/tests/tauri_updater.rs` (ADR 0002).

## How a release is built


| | |
|---|---|
| Product name | `Keitora` |
| Identifier / AppUserModelID | `com.keitora.dispatch` (= `shell::identity::APP_ID`) |
| Install folder (per user) | `%LOCALAPPDATA%\Keitora` |
| Uninstall key | `HKCU\…\Uninstall\Keitora` |
| Data | `%LOCALAPPDATA%\com.keitora.dispatch` |
| Log | `%LOCALAPPDATA%\com.keitora.dispatch\logs\keitora-app-live.log` |
| Version | the app crate's (`crates/keitora-app/Cargo.toml`), above the last Tauri release, 0.5.2 |
| Exe | `keitora-app.exe`, the Tauri app's own name |
| Published names | `Keitora_<v>_x64-setup.exe` with its `.sig`; on Mac, `Keitora_<v>_aarch64.dmg`, and `Keitora.app.tar.gz` with its `.sig` |

The installer stops the old `keitora-app.exe`, replaces it in place, and drops Tauri's top-level
Start-menu shortcut. Its uninstaller removes only named files and `herdr\`, and never `bin\` (the managed
CLI). User-facing text names the app "Keitora" (`keitora_surfaces::brand`).

**Taskbar pins keep working.** The new exe has the Tauri app's name and install folder, so a
pin, a Start-menu or desktop shortcut and the uninstall key made for the Tauri app all point at
it after the update.

The script runs `keitora-bundle` (crate `tools/keitora-bundle`), which uses
[cargo-packager](https://github.com/crabnebula-dev/cargo-packager) **as a library**, pinned in
`Cargo.lock` (0.11.8): there is nothing to install first. It:

1. builds `keitora-app` in release (default features; Windows release builds need `fxc.exe`, found
   through the Windows SDK or `GPUI_FXC_PATH`),
2. on Windows, refuses an exe without the app icon at resource 1 or the app's version
   information (`crates/keitora-app/build.rs`),
3. packages it: **NSIS** on Windows (per-user install, no MSI), the **app and DMG** on macOS,
4. on macOS, notarizes and staples the DMG and verifies the app (`codesign --verify --deep
   --strict`, the signer checks below, `spctl --assess`, `stapler validate`) when it was signed and
   notarized,
5. publishes the set to `target/keitora-bundle/<version>/` under the published names and, when the
   updater key is set, signs the published installer and `Keitora.app.tar.gz` there (the
   packager's own `.sig` files are dropped) and checks each signature against the app's embedded
   key (`--updater-pubkey` swaps in another, for the dry run),
6. writes `bundle-summary.json` beside them (each file's size and SHA-256, the signing steps that
   ran, the bundled keitora-herdr's version, and what's missing).

The first Windows bundle downloads NSIS 3.09 and its plugins into the user cache folder; later ones
reuse them. The DMG is made by `hdiutil` (`tools/keitora-bundle/src/dmg.rs`).

```powershell
pwsh scripts/bundle.ps1 -SidecarDir target\keitora-herdr\<build id>\sidecar   # build, package, publish
pwsh scripts/bundle.ps1 -SidecarDir <sidecar> -SkipBuild   # package the release build already there
pwsh scripts/bundle.ps1 -SidecarDir <sidecar> -Jobs 8
pwsh scripts/bundle.ps1 -NoSidecar      # development only: an installer without keitora-herdr
```

On Windows a bundle without the sidecar is refused unless `-NoSidecar` (`--no-sidecar` on
`keitora-bundle`) says so. Such an installer never stops the server or touches the installed
`herdr\`, so it can't half-delete a working install. Never publish one.

On a Mac, build the helper once, then bundle with its folder (a Mac bundle without it is refused):

```sh
python3 scripts/herdr-fork-build.py
cargo run --locked -p keitora-bundle -- --sidecar-dir target/keitora-herdr/<build id>/sidecar
```

The bundle checks that the app, its DMG and its update archive hold every part, that the programs
can run and that they target macOS 12.0. The `mac-bundle` job in
`.github/workflows/release-check.yml` shows the exact commands for an unsigned bundle with a
throwaway updater key.

## Signing

Every step is opt-in: with nothing set, the bundle is unsigned and the summary says so. The
release workflow sets them on a tag (see `CONTRIBUTING.md`). Secret values are never printed, and
never written to the summary.

| Step | Set | Notes |
|---|---|---|
| Windows Authenticode | `KEITORA_WINDOWS_CERT_THUMBPRINT` (a certificate in the user's store; its 40 hex digits, spaces and pasted marks ignored), or `KEITORA_WINDOWS_SIGN_COMMAND` | signs the exe, the installer and the uninstaller with SHA-256 and an RFC 3161 timestamp (`KEITORA_WINDOWS_TIMESTAMP_URL`, default DigiCert's). The Tauri app has no Authenticode today, so these are new. |
| macOS codesign | `APPLE_SIGNING_IDENTITY` | the identity must already be in a keychain. |
| Notarization | `APPLE_API_KEY`, `APPLE_API_ISSUER`, `APPLE_API_KEY_PATH` | the same App Store Connect key as the Tauri release; all three, or none, and only with `APPLE_SIGNING_IDENTITY` (an unsigned app can't be notarized: the bundle refuses). Other Apple variables cargo-packager would read (`APPLE_ID`, `APPLE_CERTIFICATE`, …) are cleared, so only this flow runs. |
| Signer check | `KEITORA_MAC_TEAM_ID` | needed when notarizing: the 10-character Apple Team ID (`A-Z`, `0-9`) the app must be signed by. Not `APPLE_TEAM_ID`, which the packager reads on its own and the bundle clears. |
| Updater signatures | `TAURI_SIGNING_PRIVATE_KEY` (+ `_PASSWORD`) | the Tauri channel's minisign key (ADR 0002), as its text or the path of its file: signs the published installer and `Keitora.app.tar.gz` (exactly one `.sig` beside each), with the trusted comment the updater requires (see Updates). |

`KEITORA_WINDOWS_SIGN_COMMAND` is split on single spaces, its first token run as the program, and
written into the generated installer script, so: a program path without spaces, a standalone `%1`
after it for the file, and **no secret in it** (have a wrapper script read secrets from its own
environment). The bundle refuses a command without one.

On macOS, once the app is signed, the bundle verifies three copies of it: the packaged app, the one inside the mounted DMG, and the one inside
`Keitora.app.tar.gz`. Each must pass `codesign --verify --deep --strict` and have a
designated requirement naming `com.keitora.dispatch` (macOS keys privacy grants on it), and,
when notarized, `spctl --assess` and `stapler validate`. A notarization Apple rejects fails the
bundle with Apple's log.

When notarizing, each copy also gets a signer check, on the app, its CLI
(`Contents/MacOS/keitora-cli`) and the terminal helper (`Contents/Resources/herdr/keitora-herdr`).
`codesign -dvv` must show a `Developer ID Application: … (<team>)` certificate first, then Apple's
chain (`Developer ID Certification Authority`, `Apple Root CA`), `TeamIdentifier=<team>` and the
hardened runtime (`runtime` in the flags). The designated requirement must ask for
`anchor apple generic` and `certificate leaf[subject.OU] = <team>`. A local build signed with its own
certificate and not notarized skips this check.

## No console window

On Windows a release build is a GUI-subsystem exe, so launching it opens no console. The bundle
reads the exe's PE header and refuses a console exe. Debug builds stay console exes.

The same exe still runs from a terminal. When its stdout or stderr isn't already a pipe or a
file, it attaches to the parent's console and writes there. A plain interactive run then
detaches, so closing that terminal doesn't close the app. Scripts that capture the output
(a pipe, a file, `Command::output`, NSIS's `nsExec`) get it as before. The installer's
`--stop-managed-server` runs that way, with no console. One difference: PowerShell neither
waits for a GUI exe it runs bare nor captures it with `$x = & keitora-app.exe …`. Pipe it into
a cmdlet (`& keitora-harness.exe smoke … 2>&1 | Out-String`, for the harness, which is built the
same way), or use `Start-Process -Wait` with `-RedirectStandardOutput`, and prefer the harness's
`--perf-out` for anything you parse.

## The herdr sidecar

The app ships its own terminal server, **keitora-herdr** (the fork of herdr with the byte stream),
and runs it as its managed server (`crates/keitora-live/src/server/lifecycle.rs`). The user's own herdr is never
used or touched.

- **Pinned and built by script.** `scripts/herdr-fork.json` pins the fork commit; from it come the
  build id (its first 12 hex) and the version the server reports, `0.9.5-keitora.<build id>`, which
  the app accepts by an exact match only (`keitora_core::herdr_bundle`). Its `repo` is the fork's
  clone URL, the one place the fork's location is set (empty until the fork is hosted, and then it
  must be a public repository). Build it with `python scripts/herdr-fork-build.py` (from `repo`), or
  `--fork <a checkout or URL holding the pinned commit>` (Zig 0.16.0 pinned; pass `--zig` to reuse
  one). It writes `target\keitora-herdr\<build id>\sidecar\`:
  `herdr\keitora-herdr.exe`, `herdr\conpty\{conpty.dll, x64\OpenConsole.exe, arm64\OpenConsole.exe,
  herdr-conpty.json}` (exactly that set: the fork refuses any other), `licenses\keitora-herdr\` (the
  fork's `LICENSE` and `NOTICE`, a third-party list with each crate's license files, libghostty-vt
  and the ConPTY runtime's MIT notices) and `build-info.json` (version, commit, file hashes).
- **Bundled.** `-SidecarDir <that sidecar folder>` (or `KEITORA_SIDECAR_DIR`). The bundle checks
  the folder is whole and the pinned build, then installs `herdr\` and `licenses\` into the install
  folder. Only `herdr\` goes on an agent pane's `PATH`, so the app and its uninstaller never reach
  one. macOS waits for the fork's macOS build.
- **Build fingerprint.** The bundle hashes the build's identity (its version, protocol and the
  hash of every file in `build-info.json`, taken before signing) and stages the result as
  `herdr\build-fingerprint`: the fingerprint on line 1, the version on line 2. Signing changes
  the exe's bytes but not the fingerprint, so two releases of one fork build match.
- **Installer.** cargo-packager's template plus marked blocks (`packaging/nsis/`). The bundle
  renders a copy of the template with the fingerprint and the list of `herdr\` files, and the
  installer installs `herdr\` itself (it is not one of the packager's resources). After the
  running-app check it compares the installed `herdr\build-fingerprint` with its own and checks
  every file is there. If both match it leaves the server running and `herdr\` alone. Otherwise
  it runs the installed app's `--stop-managed-server`, clears `herdr\` (so the server's locked
  files can be replaced and no stale file stays beside it) and installs the files. The
  uninstaller always stops the server and removes `herdr\`. An installer built with
  `--no-sidecar` never stops the server or touches `herdr\`. A pristine copy of the template is
  kept and checked against the packager's own on every Windows bundle.
- **Signed with the app.** cargo-packager Authenticode-signs only the app, the installer and the
  uninstaller, so the bundle packs a copy of the sidecar (in `target\keitora-bundle\bin\sidecar`;
  the build's folder stays as built) and signs its `keitora-herdr.exe` with the same settings
  first. `conpty.dll` and `OpenConsole.exe` are Microsoft's, hash-pinned and never re-signed: the
  release job only checks their signatures hold.

## Using your real projects

A run of the app is on a home or on the demo data, and the Run settings it resolves once at start
decide which (`keitora_core::run`). There are no sign-offs and no switches in Settings.

- **The installed app uses your home.** A release build with its bundled keitora-herdr opens your
  own Keitora home: your registry, your projects and their task databases.
- **Any other build is given its home.** A development or harness build never defaults to your
  home. Give it one with `--home <dir>` or the other Run-settings flags (`--keitora-home`,
  `--config-home`, `--data-dir`, `--herdr-home`, `--herdr-bin`, `--agents`, `--pane-env`; the
  app's `--help` lists them), or start it on a throwaway Test home with
  `pwsh scripts/test-home.ps1 -Reset -Launch app`. Given no home, it shows the demo data.
- **One terminal server per home.** A lane's shell runs on the home's own keitora-herdr server
  (`<data folder>\live-herdr`), never on your own herdr. The server outlives the app, so lanes
  keep running across a restart, and the next start adopts it only once it passes every
  ownership check. `keitora-app --stop-managed-server` stops it; the installer runs that only when the bundled build changed.
- **What the app does on a home.** Everything the app offers works the same on any home: agents
  launch on lanes, projects, worktrees and settings can be edited, tasks change, and dispatch and
  drive requests are served. Requests are served only while no other Keitora app holds the home's
  `status.db`; while one does, they stay pending for it.
- **If it can't start** (a data folder that overlaps a project, no worktree on disk), the app opens
  on the demo data instead, so Settings stays reachable. A terminal server that can't start shows
  its error in the terminal area.

## Updates

The installed app updates itself the way the Tauri Keitora did, from the same channel: crate
`crates/keitora-updater`, wired in `crates/keitora-app/src/updates.rs`.

- **Where it looks.** GitHub's latest release,
  `https://api.github.com/repos/rudoi/keitora/releases/latest`: a `v<version>` tag newer than the
  running app offers this platform's file (`Keitora_<v>_x64-setup.exe`, or `Keitora.app.tar.gz`)
  and its `.sig`, both assets of that release. Files are fetched over https from `github.com`,
  `api.github.com` and the release-download hosts only, following at most 5 redirects, each one
  checked.
- **What must be signed, and how.** The `.sig` is the minisign signature made with the release
  key (the public key is embedded). Its **trusted comment must name the published file and the
  version**: `timestamp:<unix>\tfile:Keitora_0.6.0_x64-setup.exe\tversion:0.6.0` (tab-separated;
  macOS: `file:Keitora.app.tar.gz`). The updater refuses any other file or version.
  cargo-packager's own `.sig` names the file it built and no version, so the bundle signs
  **after** renaming each file to its published name.
- **One unit.** An update replaces everything shipped together: the NSIS installer rewrites the
  whole install folder (the app, the bundled `keitora-herdr` and its `conpty/` files), and the
  macOS update swaps the whole `.app` (which must hold the app and every executable the installed
  bundle has). One version names the whole unit. The terminal server is kept when it can be: on
  macOS the app stops its managed server before swapping the bundle unless the new bundle carries
  the same keitora-herdr build; on Windows the installer stops it only when the build changed.
  The new app adopts a kept server on its first start. A build with no fingerprint (an older
  release) counts as changed, so the first update onto a release that carries one restarts the
  terminals once. The update banner therefore says installing "may" restart them.
- **How it installs.** Applying only stages the verified installer; the app quits (its windows
  close through their close path) and starts it once its loop has ended:
  `Keitora_<v>_x64-setup.exe /P /R /NS` (passive, relaunch, shortcuts left as they are),
  detached. On macOS the bundle is swapped in place and reopened with `open -n`. A development
  build never installs, and on Windows the running exe must sit in the app's install folder
  (next to its `uninstall.exe`).
- **When.** 30 s after launch, then every 6 h, unless `"updates.auto_check": false` is in the
  app's `state.json`; the banner's Install does the rest. Downloads land in
  `<data folder>\updates`, emptied at every start.
- **Trying it in development.** `keitora-app --updater release --update-dry-run --update-url
  http://127.0.0.1:<port>/releases/latest` runs the whole flow against a local server (loopback
  is reachable only through `--update-url` or `KEITORA_UPDATE_URL`) without the install
  guards, and prints the install command instead of running it. Run it on a Test home
  (`--home`), or point `KEITORA_DATA_DIR` at a throwaway folder. The signatures must still verify against the embedded key; the updater's
  own tests use throwaway keys over an in-process mock release server instead.

## Releasing

One workflow, `.github/workflows/release.yml`, publishes. `yarn release` bumps, commits, tags
`v<version>` and pushes; the tag push builds keitora-herdr from the pin, bundles and signs the
Windows installer and the Mac DMG and update archive (the Mac ones signed and notarized), checks
each `.sig` against the committed updater key, checks all five files together, and creates the
GitHub release. It publishes only when both platforms built. The tag must name the app crate's
version. A pull request touching the release's files, a manual run or the weekly schedule builds
both platforms unsigned, as artifacts, and publishes nothing. A manual run with `signed-trial`
ticked signs and notarizes the Mac app without publishing. The workflow's header comment has the
details. While the fork isn't hosted, the unsigned Windows build passes `-NoSidecar`; a
signed release always carries the sidecar.

**Dry run** (Windows): `pwsh scripts/release-dry-run.ps1 -Fork <keitora-herdr checkout>` (or
`-NoSidecar`) runs the same steps locally (sidecar, bundle, then `keitora-bundle check-release`,
which verifies the installer and its signature as the updater would, then the publish job's
checks) with a throwaway minisign key made in a temp folder and deleted afterwards. Authenticode
is skipped and nothing is installed or published.

**Dry run** (Mac): the `macos-build` job's steps in `release.yml`, run by hand.

`keitora-bundle` also has `keygen --out <dir>` (a throwaway key pair, password `dry-run`) and
`check-release <dir> <version> [--platform windows|macos|all] [--updater-pubkey <key or file>]`.
The Mac check also unpacks `Keitora.app.tar.gz` the way an update does and needs the whole app,
with the terminal helper, able to run.

## What isn't automated here

- The release itself (`yarn release`), installing, and the hands-on checklist: a person does
  those.
- Linux packages.
