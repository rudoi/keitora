# The Tauri release and signing flow (parity reference)

Read-only survey at `gpui-poc` (2026-11-29). No secret values; names only.

- `release.yml`: tag `v*` → `build-windows-release` / `build-macos-release` (environment `release`)
  → `publish` uploads `Keitora_*_x64-setup.exe` + `.sig`, `Keitora_*_aarch64.dmg`,
  `Keitora.app.tar.gz` + `.sig`. Non-tag runs build unsigned without secrets.
- **Windows Authenticode: none.** No certificate, signtool or timestamp step; `CONTRIBUTING.md`
  says installers are unsigned (SmartScreen warns). `tauri.conf.json` has no
  `certificateThumbprint`/`signCommand`.
- **macOS:** "Require the signing configuration" needs secrets `MACOS_CERTIFICATE_P12`,
  `MACOS_CERTIFICATE_PASSWORD`, `APPLE_API_KEY_P8`, `APPLE_API_KEY`, `APPLE_API_ISSUER` and the
  variable `MACOS_SIGNING_SHA1` (identity name `vars.MACOS_SIGNING_IDENTITY`). A temporary keychain
  is built and trusted; the build step sets `APPLE_SIGNING_IDENTITY` from the SHA-1, writes the p8
  to a private temp dir and exports `APPLE_API_KEY_PATH`. `scripts/build-dmg.sh`: Tauri signs and
  notarizes the `.app`; the script notarizes the DMG (`xcrun notarytool submit --wait`), staples
  it, verifies `codesign --verify --deep --strict`, the designated requirement's identifier,
  `spctl --assess` and `stapler validate`.
- **Updater key:** `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`; a bundle
  overlay turns on `createUpdaterArtifacts`; `scripts/check-updater-sig.ts` checks the `.sig` key id
  against the committed public key.
- **No `latest.json`.** `src-tauri/src/updater/`: the GitHub "latest release" API; `installer_name`
  is `Keitora_{v}_x64-setup.exe` (Windows x64) or `Keitora.app.tar.gz` (macOS arm64), each needing
  `<name>.sig`; a synthetic manifest feeds tauri-plugin-updater, which downloads and verifies.
- `tauri.conf.json`: product `Keitora`, identifier `com.keitora.dispatch`, NSIS
  `installMode currentUser`, macOS `hardenedRuntime`, `minimumSystemVersion 10.15`, entitlements
  (`com.apple.security.cs.allow-jit` only). Icons in `src-tauri/icons` (`icon.ico`, `icon.icns`,
  PNGs). The CLI sidecar is staged only for release bundles; herdr is not bundled.
