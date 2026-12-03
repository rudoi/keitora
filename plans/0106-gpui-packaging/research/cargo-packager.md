# cargo-packager 0.11.8 (read in the crate source)

- **Config:** `[package.metadata.packager]`, auto-discovered `**/packager.{toml,json}`, or
  `--config <file|json>`. Defaults: name/product-name = package name, version = package version.
- **NSIS** (`src/package/nsis/installer.nsi`): `UNINSTKEY` =
  `Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCTNAME}`; install dir
  `$LOCALAPPDATA\${PRODUCTNAME}` (currentUser) or `$PROGRAMFILES64\${PRODUCTNAME}`; shortcuts
  `$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk` and `$DESKTOP\${PRODUCTNAME}.lnk`, each with
  `ApplicationID::Set … "${IDENTIFIER}"`. `install-mode`, `installer-icon`, `languages`,
  `appdata-paths` (opt-in delete on uninstall), `template`, `preinstall-section`. Output
  `<main-binary>_<version>_<arch>-setup.exe`. makensis 3.09 + plugins are downloaded once into the
  user cache dir (`dirs::cache_dir()`), from GitHub.
- **Windows signing:** `windows.certificate-thumbprint` | `windows.sign-command` (`%1` = file),
  `digest-algorithm`, `timestamp-url`, `tsp`; with neither, `try_sign` is a no-op. Signs the exe,
  the installer and the uninstaller. signtool found through the Windows Kits registry key.
- **macOS:** signs only with `macos.signing-identity`; `APPLE_CERTIFICATE(_PASSWORD)` imports a temp
  keychain, else the existing keychain; notarization from `APPLE_KEYCHAIN_PROFILE`, or
  `APPLE_ID`+`APPLE_PASSWORD`+`APPLE_TEAM_ID`, or `APPLE_API_KEY`+`APPLE_API_ISSUER`+
  `APPLE_API_KEY_PATH`; skipped with a log line when absent. The `.app` only.
- **Updater signing** (`src/sign.rs`): `CARGO_PACKAGER_SIGN_PRIVATE_KEY(_PASSWORD)`; minisign box,
  base64-encoded; directories are archived to `.tar.gz` first; trusted comment
  `timestamp:<secs>\tfile:<name>` (no version).
- **tauri-plugin-updater 2.14.1** (`verify_signature`): base64-decodes key and signature, minisign
  `verify`, then reads `version:` from the trusted comment; a missing one passes unless
  `require_signed_version` is on.
- **Resources/sidecars:** `resources` land next to the exe (NSIS) or in `Contents/Resources`;
  `external-binaries` = `path/name` with a `-<target-triple>[.exe]` file, copied as `name`.
