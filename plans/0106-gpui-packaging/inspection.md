# Local bundle and inspection (2026-11-29, Windows 11, x64)

Nothing was installed or run: the installer was built and read.

1. `cargo run -p keitora-gpui-bundle -- --jobs 4` (unsigned): release build, the exe's resource
   check passed ("the exe carries the icon and the preview's version"), NSIS packaged it,
   `target/gpui-bundle/0.1.0/KeitoraPreview_0.1.0_x64-setup.exe` (10,996,639 bytes) + summary.
   A second run with `--skip-build` gave a byte-identical installer (same SHA-256).
2. **The installer's metadata** (`Get-Item … VersionInfo`): ProductName `Keitora Preview`,
   FileDescription "Keitora's native app, preview channel", Product/FileVersion `0.1.0`;
   `Get-AuthenticodeSignature` → `NotSigned` (expected, no secrets).
3. **The generated installer script** (`out/.cargo-packager/nsis/x64/installer.nsi`, UTF-16):
   `MANUFACTURER "Keitora"`, `PRODUCTNAME "Keitora Preview"`, `VERSION "0.1.0"`,
   `INSTALLMODE "currentUser"`, `MAINBINARYNAME "keitora-gpui"`,
   `IDENTIFIER "com.keitora.gpui-preview"`, `UNINSTKEY …\Uninstall\${PRODUCTNAME}`,
   `MANUPRODUCTKEY Software\${MANUFACTURER}\${PRODUCTNAME}`; both shortcuts get
   `ApplicationID::Set … "${IDENTIFIER}"`; the only `File` is the main binary (plus the
   uninstaller); app data (`$LOCALAPPDATA\com.keitora.gpui-preview`, `$LOCALAPPDATA\keitora-gpui-poc`)
   is removed only under `$DeleteAppDataCheckboxState == 1`. Nothing names `Keitora` alone or
   `com.keitora.dispatch`.
4. **The app exe** (`target/release/keitora-gpui.exe`): ProductName/FileDescription
   `Keitora Preview`, CompanyName `Keitora`, versions `0.1.0`, OriginalFilename `keitora-gpui.exe`;
   its associated icon extracts (32×32).
5. **Updater signature** (a throwaway key in `TAURI_SIGNING_PRIVATE_KEY`): the bundle published
   `KeitoraPreview_0.1.0_x64-setup.exe.sig` (436 bytes); verified the way tauri-plugin-updater
   2.14.1 does → `verify: ok`, a tampered installer rejected, no signed version (see
   `research/updater-signature-check.md`).
6. **Authenticode wiring** (`KEITORA_WINDOWS_SIGN_COMMAND` = a fake signer that logs its
   argument): it was called for `target\gpui-bundle\bin\keitora-gpui.exe` (the copy; the build's
   own exe is untouched), the uninstaller (a temp file during `makensis`), and
   `out\keitora-gpui_0.1.0_x64-setup.exe`. As documented, the command text lands in the
   generated script's `UNINSTALLERSIGNCOMMAND`.
7. **macOS:** the DMG/app paths compile on Windows (they are runtime-selected by host); a real
   macOS bundle and its notarization are owed (P10).
