# 0106 — GPUI packaging and signing

Branch `llm/andrew/keitora/0106-gpui-packaging` off `gpui-poc`. Lane C. Row #106 in
`plans/gpui-poc-completion.md`; R3 (cargo-packager), the user decision "no MSI", ADR 0002 (preview
identity), P10 (macOS run owed to the human). Next in the lane: #111 updater, #112 release, #107
macOS/Linux — their needs are under **Hand-offs**.

## Goal

A local, repeatable bundle of the GPUI app under its preview identity: an NSIS `.exe` installer on
Windows and a `.app` + DMG on macOS, signed when (and only when) signing secrets are present, with
updater-ready artifacts named for the preview channel and a documented slot for the herdr sidecar.

## What exists (research: `plans/0106-gpui-packaging/research/`)

- **Tauri today** (`tauri-release.md`): NSIS (`currentUser`) + DMG; identifier `com.keitora.dispatch`,
  product `Keitora`. **No Windows Authenticode** (installers ship unsigned; `CONTRIBUTING.md`).
  macOS: a CI-imported keychain identity (`MACOS_CERTIFICATE_P12`, `MACOS_CERTIFICATE_PASSWORD`,
  `vars.MACOS_SIGNING_SHA1` → `APPLE_SIGNING_IDENTITY`), notarization with an App Store Connect
  API key (`APPLE_API_KEY_P8` → `APPLE_API_KEY_PATH`, `APPLE_API_KEY`, `APPLE_API_ISSUER`), then
  `build-dmg.sh` notarizes and staples the DMG and verifies it. Updater artifacts are signed with
  `TAURI_SIGNING_PRIVATE_KEY(_PASSWORD)` (minisign). There is **no `latest.json`**: the updater
  finds the GitHub release's assets by exact name — `Keitora_{v}_x64-setup.exe` + `.sig`,
  `Keitora.app.tar.gz` + `.sig` (`src-tauri/src/updater/release.rs`).
- **cargo-packager 0.11.8** (`cargo-packager.md`, read in the crate source):
  - NSIS: install folder, uninstall key (`HKCU\…\Uninstall\${PRODUCTNAME}`), `Software\${MANUFACTURER}\${PRODUCTNAME}`
    and the Start-menu/desktop shortcuts all derive from **product-name**; shortcuts get
    `ApplicationID::Set … ${IDENTIFIER}` (the AUMID = the config's identifier). makensis and its
    plugins are downloaded once into the user cache dir.
  - Windows signing only when `windows.certificate-thumbprint` or `windows.sign-command` is set
    (signs the app exe, the installer and the uninstaller); otherwise unsigned, silently.
  - macOS: signs only with `macos.signing-identity`; reads `APPLE_CERTIFICATE(_PASSWORD)` and the
    notarization env (`APPLE_API_KEY`, `APPLE_API_ISSUER`, `APPLE_API_KEY_PATH`, or Apple ID
    variants) — the same names Tauri's flow uses; notarizes the `.app`, skips when absent.
  - Updater signing: `CARGO_PACKAGER_SIGN_PRIVATE_KEY(_PASSWORD)`, minisign with the same
    base64-of-box format as Tauri; `.app` is archived to `.app.tar.gz` and signed. Its trusted
    comment is `timestamp:…\tfile:…` — **no `version:`**. tauri-plugin-updater 2.14.1 accepts that
    unless the app opts into `require_signed_version`.
- **GPUI**: GPUI's Windows window loads its icon from the exe's resource **ID 1**; `gpui/app` has no
  `build.rs`, so the exe has no icon or version resource today. Fonts and glyphs are embedded, so
  the bundle needs no runtime resources. Release builds need `fxc.exe` (found via the SDK or
  `GPUI_FXC_PATH`).

## Scope

**In:** cargo-packager config for `keitora-gpui`; the Windows exe's icon + version resource; a
bundle tool + `scripts/gpui-bundle.ps1`; opt-in signing (Authenticode, macOS codesign +
notarization incl. the DMG, updater minisign); preview-channel artifact names and a bundle
summary; the sidecar seam; docs (`gpui/packaging/README.md`); local NSIS build + inspection;
human smoke steps.

**Out:** running or installing anything (owed to the human); CI wiring (#112); the updater's
download/install and its manifest decisions (#111); Linux packages (#107); bundling herdr (#86 S5);
a separate preview icon (brand decision).

## Technical design

### D1. Tool: cargo-packager, pinned

`cargo-packager` 0.11.8 (R3). The tool checks `cargo packager --version` and refuses another
version with the install line (`cargo install cargo-packager --version 0.11.8 --locked`), since the
NSIS template and signing behaviour are version-specific.

### D2. Config: a base file + overlays

- The base config is `gpui/packaging/packager.base.json` (not `packager.json`, which cargo-packager
  would auto-discover): `name`/`product-name` "Keitora Preview", `identifier`
  `com.keitora.gpui-preview` (= `shell::identity::APP_ID`), `version` from `gpui/app`'s Cargo
  version (filled in by the tool), `publisher` "Keitora", `binaries` `[keitora-gpui, main]`,
  `formats` per platform (`nsis`; `app`, `dmg`), icons from `src-tauri/icons` (shared brand),
  `out-dir`/`binaries-dir` `target/release`.
- NSIS: `install-mode currentUser` (Tauri parity), `installer-icon` the app icon, `languages`
  `[English]`, `appdata-paths` `["$LOCALAPPDATA/$IDENTIFIER"]` (the app's data folder; deleted only
  when the user ticks the uninstaller's box).
- macOS: `minimum-system-version` `10.15` (Tauri parity), `entitlements` none (GPUI needs no JIT;
  Tauri's single `allow-jit` is for the webview).
- The tool reads the base, applies the environment's overlays (D4) and the version, writes
  `target/gpui-bundle/packager.json`, and runs `cargo packager --config <it> --release`.

### D3. The exe's icon and version (Windows)

`gpui/app/build.rs` (Windows targets only) compiles a resource script with `embed-resource` (already
in the lockfile): `1 ICON` from `src-tauri/icons/icon.ico` (GPUI loads ID 1) and a `VERSIONINFO`
(ProductName "Keitora Preview", FileDescription, CompanyName, versions from `CARGO_PKG_VERSION`).
The `rerun-if-changed` covers the icon. Non-Windows builds skip it.

### D4. Signing (opt-in, never required)

| What | Present when | Effect |
|---|---|---|
| Authenticode | `KEITORA_WINDOWS_CERT_THUMBPRINT` (cert in the user store) or `KEITORA_WINDOWS_SIGN_COMMAND` | overlay `windows.certificate-thumbprint` / `sign-command`, `digest-algorithm sha256`, `timestamp-url` (`KEITORA_WINDOWS_TIMESTAMP_URL`, default `http://timestamp.digicert.com`), `tsp true` |
| macOS codesign | `APPLE_SIGNING_IDENTITY` (Tauri's name; CI sets it from `MACOS_SIGNING_SHA1`) | overlay `macos.signing-identity`; the keychain import stays CI's job, as today |
| Notarization | `APPLE_API_KEY` + `APPLE_API_ISSUER` + `APPLE_API_KEY_PATH` (Tauri's names) | cargo-packager notarizes the `.app`; the tool then notarizes + staples the DMG (`xcrun notarytool submit --wait`, `stapler staple`), as `build-dmg.sh` does |
| Updater signatures | `TAURI_SIGNING_PRIVATE_KEY` (+ `_PASSWORD`) | passed to cargo-packager as `CARGO_PACKAGER_SIGN_PRIVATE_KEY(_PASSWORD)`; same key as the Tauri channel (ADR 0002) |

Absent → an unsigned bundle and one summary line per skipped step. Secret values are never logged.

### D5. Artifacts and names

cargo-packager writes `keitora-gpui_{v}_x64-setup.exe` (Windows) and `Keitora Preview.app` +
`keitora-gpui_{v}_aarch64.dmg` (macOS). The tool copies the publishable set into
`target/gpui-bundle/{v}/` under preview-channel names that follow the Tauri updater's pattern with a
`KeitoraPreview` prefix, so they can never be mistaken for (or replace) Keitora's assets:

| Platform | Installer | Updater payload |
|---|---|---|
| Windows x64 | `KeitoraPreview_{v}_x64-setup.exe` | the same file + `.sig` |
| macOS arm64 | `KeitoraPreview_{v}_aarch64.dmg` | `KeitoraPreview.app.tar.gz` + `.sig` |

plus `bundle-summary.json` (version, platform, file names, sizes, SHA-256, which signing steps ran).
The naming function is pure and tested.

### D6. The herdr sidecar seam

Not bundled (#86 S5 is parked). The seam: `KEITORA_GPUI_SIDECAR_DIR` (or `-SidecarDir`) pointing at
a folder with `keitora-herdr-{target-triple}[.exe]` adds it as a cargo-packager `external-binaries`
entry, which lands next to the exe (NSIS) or in `Contents/MacOS` (app). Without it nothing changes,
and the app keeps using the in-app dependency setup. Documented for S5's discovery code.

### D7. The tool and the script

`gpui/bundle` (crate `keitora-gpui-bundle`, a bin + lib, Tauri-free, no GPUI): `plan` (pure: env →
overlays, sidecar, names), `run` (build `keitora-gpui --release -j N`, write the config, run
cargo-packager, notarize the DMG, rename, hash, write the summary). `scripts/gpui-bundle.ps1` is a
thin wrapper (`-Jobs`, `-SidecarDir`, `-SkipBuild`), like `gpui-sandbox.ps1`. It runs on macOS
under `pwsh` too.

## Tests

- Unit (`gpui/bundle`): overlays for each signing combination (none, thumbprint, command, both →
  command wins; macOS identity; notarization needs all three), the TAURI→packager key mapping, the
  sidecar entry from a folder (triple suffix, missing file refused), artifact names per platform,
  the version read from `gpui/app/Cargo.toml`, base config validity (parses, identifier equals the
  app's `APP_ID`, product name ≠ "Keitora", formats exclude `wix`/`msi`), and that no secret value
  reaches the summary or the log lines.
- Windows build check: the built exe has icon resource 1 and the version strings (read back with
  the Win32 resource API in a test over the built binary, skipped when absent).
- Local NSIS build (validation): build the installer; inspect it without running: file metadata,
  `7z l` listing (if available) or `makensis`'s own log, the generated `.nsi` (product name,
  identifier, uninstall key, install dir, shortcut AUMID), and the exe's resources.
- Updater signature compatibility: sign a throwaway file with a throwaway key through
  cargo-packager and verify it the way tauri-plugin-updater does (`minisign-verify`, base64
  decode) — a prototype with the verdict recorded.

## Risks

- **Network on first bundle:** cargo-packager downloads NSIS + plugins once (GitHub). Recorded for
  #112's cache.
- **fxc** for the release build (existing prerequisite).
- **Version binding:** cargo-packager's signatures carry no signed version; fine for Tauri's updater
  without `require_signed_version`, weaker than Tauri's newest CLI signatures. #111 decides
  (enable the check with Tauri-CLI signing, or accept).

## Hand-offs

- **#112:** secrets/vars: new `WINDOWS_CERTIFICATE_PFX` + `WINDOWS_CERTIFICATE_PASSWORD` (import to
  the user store, export `KEITORA_WINDOWS_CERT_THUMBPRINT`); macOS reuses `MACOS_CERTIFICATE_P12`,
  `MACOS_CERTIFICATE_PASSWORD`, `MACOS_SIGNING_SHA1`, `APPLE_API_KEY_P8`, `APPLE_API_KEY`,
  `APPLE_API_ISSUER`; updater reuses `TAURI_SIGNING_PRIVATE_KEY(_PASSWORD)`. Cache the
  cargo-packager tools dir. Upload the `target/gpui-bundle/{v}/` set.
- **#111:** asset names (D5); `.sig` format; the missing signed version.
- **#107:** macOS run, Linux formats.

## Revisions after the refine pass (binding; these replace D1–D7 where they conflict)

Cycle 1: an adversarial read-only review against cargo-packager 0.11.8's source (2 blockers, 7
should-fix, 4 nits). Verified as correct: the NSIS name `<main-binary>_<v>_<arch>-setup.exe`, the
uninstall key, the install folder, the shortcut AUMID (`ApplicationID::Set … ${IDENTIFIER}`), the
updater signature format, and GPUI loading its icon from resource 1. No collision with installed
Keitora: Tauri's NSIS uses publisher `keitora`, `Software\keitora\Keitora`, uninstall key `Keitora`
and `$LOCALAPPDATA\Keitora`, and removes its parent key only when empty.

- **V0. cargo-packager as a library, not the CLI (replaces D1, D2's JSON file).** The bundle tool
  depends on `cargo-packager = { version = "=0.11.8", default-features = false, features =
  ["rustls-tls"] }` and builds the typed `cargo_packager::Config` in code, then calls `package` and
  `sign_outputs`. This removes both blockers at the root: no JSON keys to misspell (the review found
  `install-mode` doesn't parse; the field is `installMode`), and no `--config` path resolution
  (relative paths resolve against the config file's folder, and `--release` is ignored with
  `--config`). `Cargo.lock` pins the version, so there's no `cargo install` prerequisite and no
  version check. The base settings live in a tested `base_config(...)` function; nothing is
  auto-discovered.
- **V1. Absolute paths, explicit version.** `out_dir` = `<target>/gpui-bundle/out`, not
  `target/release`, so installers and cargo-packager's work files stay apart from the build.
  cargo-packager Authenticode-signs the binary in `binaries_dir` in place, so the tool copies
  `keitora-gpui[.exe]` to `<target>/gpui-bundle/bin/` first and points `binaries_dir` there. `<target>` comes from `cargo metadata`'s `target_directory`. Icons,
  the installer icon and sidecars are absolute. `version` is always set from `gpui/app`'s Cargo.toml.
  The release build uses default features only (no `perf`/`screenshot`).
- **V2. Formats per host.** `formats` = `[Nsis]` on Windows, `[App, Dmg]` on macOS (a pure,
  tested function; Nsis isn't OS-gated in cargo-packager). Anything else refuses (Linux is #107).
- **V3. Output names.** NSIS: `keitora-gpui_<v>_x64-setup.exe`. DMG: `Keitora Preview_<v>_aarch64.dmg`
  (product name, with a space). The tool takes the paths from `package`'s returned
  `PackageOutput`s, never by guessing names, and handles spaces.
- **V4. Updater payloads.** cargo-packager makes the `.app.tar.gz` only when a signing key is set,
  and signs every output (including the `.dmg`). The summary marks the macOS payload "absent (no
  key)" when unsigned. The tool signs the `.app.tar.gz` and the installer only: it calls
  `sign_outputs` itself on the outputs it publishes, after the DMG is stapled, so no stale `.dmg.sig`
  exists. The archive's root folder is `Keitora Preview.app` (recorded for #111).
- **V5. Notarization is decided by the tool.** cargo-packager reads `APPLE_CERTIFICATE(_PASSWORD)`,
  `APPLE_KEYCHAIN_PROFILE`, `APPLE_ID/APPLE_PASSWORD/APPLE_TEAM_ID` and `APPLE_API_KEY/ISSUER(/PATH)`
  from the process environment. The tool decides (`plan`): notarize only with `APPLE_API_KEY` +
  `APPLE_API_ISSUER` + `APPLE_API_KEY_PATH` (Tauri's CI flow), and removes every other one of those
  variables from its own environment before calling the library, so the decision and the behaviour
  can't diverge. The DMG step runs `xcrun notarytool submit … --wait --timeout 30m`, `stapler
  staple`, then `build-dmg.sh`'s checks: `codesign --verify --deep --strict`, `spctl --assess`,
  `stapler validate`.
- **V6. `sign-command` rules.** cargo-packager splits it on single spaces and writes it into the
  generated `.nsi`. `KEITORA_WINDOWS_SIGN_COMMAND` must hold a standalone `%1` and no secret (a
  wrapper script reads secrets from its own environment); the tool refuses a value without a
  standalone `%1`, and the docs say so.
- **V7. Release-channel hazards (hand-offs).** Tauri's updater reads `/releases/latest`
  (`source.rs`): a preview release published as a normal release in the same repo would become
  "latest" for installed Keitora (and, at 0.1.0, read as up to date, hiding real releases). #112:
  publish previews as prereleases (or keep them apart) and port the `.sig` key-id check. #111/#112:
  the preview's version scheme is undecided (GPUI 0.1.0 vs Tauri 0.5.2); ADR 0002's cutover needs the
  GPUI version to be newer.
- **V8. A real resource check.** No test over a possibly stale `target/release` exe. The tool's run
  step checks the exe it just built: icon group 1 present and the `VERSIONINFO` product name and
  version, via the Win32 resource API, failing the bundle otherwise. `build.rs`'s `.rc` text comes
  from a pure function with a unit test.
- **V9. build.rs details.** Gate on `CARGO_CFG_TARGET_OS == "windows"`; generate the `.rc` into
  `OUT_DIR` with numeric `FILEVERSION`/`PRODUCTVERSION`; `embed-resource` 3.0.9 (already built for
  gpui-pre's manifest, `RT_MANIFEST` 1, so ICON 1 doesn't collide); `compile` links into bins only,
  so test builds are unaffected.
- **V10. Facts.** Tauri's `entitlements.plist` is effectively empty for us (no JIT needed by GPUI);
  no entitlements. cargo-packager always signs native code with `--options runtime --timestamp`.
  `appdata_paths`: `$LOCALAPPDATA\$IDENTIFIER` (and the old `$LOCALAPPDATA\keitora-gpui-poc`), only on
  the user's opt-in.
- **V11. Network.** First bundle downloads NSIS 3.09 + plugins (Windows) or `create-dmg` (macOS)
  into the user cache dir; #112 caches it.
- **V12. Crate placement.** `gpui/bundle` stays its own crate so the app never depends on
  cargo-packager; its macOS paths compile on Windows (cfg by host only where a tool can't exist).

### Decisions taken at refine

| Question | Decision | Basis |
|---|---|---|
| CLI or library | the library, pinned in `Cargo.lock` | R3 (cargo-packager); review blockers 1–2 |
| Authenticode secrets | new, opt-in (`WINDOWS_CERTIFICATE_PFX`/`_PASSWORD` → thumbprint) | no Tauri precedent; brief: unsigned local builds |
| Updater key | the Tauri key (`TAURI_SIGNING_PRIVATE_KEY`) | ADR 0002 (compatible key); signature check passed |
| Version binding | not added here; recorded for #111 | scope (#111 owns the updater) |
| Preview icon | the shared Keitora icon | brand decision out of scope |

### Cycle 2 (feasibility of V0; binding)

- **V13.** The library compiles without `cli`; `Config` derives `Default` with public fields, while
  `NsisConfig`, `WindowsConfig`, `MacOsConfig`, `DmgConfig`, `Binary` and `PackageOutput` are
  `#[non_exhaustive]`: build them with `new()` and assign fields. `package()` does no minisign
  signing (Authenticode runs inside the NSIS step from the config); `sign_outputs` makes the
  `.app.tar.gz` from a directory it is given and signs only what it is given, so V4 holds as "the
  tool calls `sign_outputs` on the outputs it publishes". `SigningConfig.password` is always set
  (`""` when the key has none) so nothing prompts on stdin. The library logs through `tracing`
  without a subscriber; the tool installs a plain `tracing-subscriber` for cargo-packager's info
  lines. Binaries are named without `.exe`. New crates in the lock (zip 0.6, ureq 2, minisign 0.7,
  handlebars 6, …) only add build time, and only to the bundle tool.

### After the quality pass

- **V14. One source for the identity's names.** `gpui/app/src/shell/brand.rs` (std only) holds
  `APP_ID`, `APP_NAME` and `PUBLISHER`; the app (`shell::identity`), its `build.rs` (the exe's
  version resource) and the bundle tool (`#[path]`) all include it, so the exe, the installer and
  the running app can't drift. The exe name comes from `CARGO_PKG_NAME`.
- **Recorded for #110/#112:** `gpui/bundle` is a workspace member, so every `--workspace` build
  (CI on three OSes) compiles cargo-packager and its dependencies. Kept so its tests run in
  `cargo test --workspace`; if CI time matters, exclude it from the general jobs and test it in the
  release job (`-p keitora-gpui-bundle`).
