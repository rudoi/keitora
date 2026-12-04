# Install, upgrade and uninstall smoke (owed to the human)

Nothing here was run by the agent: it only built and inspected the installer. Run on a Windows
machine where losing the preview's data doesn't matter. The installed Keitora (Tauri) may be
installed and running throughout: step 6 checks it is untouched.

## Windows

0. Build: `pwsh scripts/gpui-bundle.ps1` → `target\gpui-bundle\<v>\KeitoraPreview_<v>_x64-setup.exe`.
   Note the installed Keitora's state first:
   `Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Keitora | Select DisplayName, DisplayVersion, InstallLocation`.
1. **Install.** Run the installer (unsigned: SmartScreen warns; "More info" → "Run anyway").
   Expect: no admin prompt; the default folder `%LOCALAPPDATA%\Keitora Preview`; a Start-menu entry
   "Keitora Preview"; finishing launches nothing unless "Run" is ticked.
2. **Check the install.**
   - `Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Keitora Preview"`
     → DisplayName `Keitora Preview`, DisplayVersion `<v>`, Publisher `Keitora`, InstallLocation
     `…\Keitora Preview`.
   - Settings → Apps lists both "Keitora" and "Keitora Preview".
   - The Start-menu shortcut's AppUserModelID:
     `(New-Object -ComObject Shell.Application).Namespace("$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Keitora Preview").ParseName("Keitora Preview.lnk").ExtendedProperty("System.AppUserModel.ID")`
     → `com.keitora.gpui-preview`.
3. **Run it** from the Start menu. Expect: the Keitora icon on the window and the taskbar; one
   taskbar button grouped under "Keitora Preview" (not with Keitora's); launching it again from the
   Start menu brings the first window forward instead of opening a second.
   Pin it to the taskbar, close it, start it from the pin: still one group.
4. **Notifications and badge** (needs a worktree that needs input, e.g. on the real backend's
   sandbox): a toast titled `Keitora — <worktree>` attributed to "Keitora Preview" with the icon;
   a click focuses the window; the taskbar overlay shows the count.
5. **Upgrade.** Bump `gpui/app/Cargo.toml`'s version (locally, not committed), bundle again, run the
   new installer over the running app: it asks to close the app (or closes it), installs into the
   same folder, and Settings → Apps shows the new version once. The window's saved placement
   (`%LOCALAPPDATA%\com.keitora.gpui-preview\state.json`) survives.
6. **Coexistence.** The installed Keitora still starts, its uninstall entry is unchanged
   (compare with step 0), and `%LOCALAPPDATA%\Keitora` and `%USERPROFILE%\.keitora` were not touched.
7. **Uninstall** from Settings → Apps → "Keitora Preview":
   - leave "Delete the application data" unticked: `%LOCALAPPDATA%\Keitora Preview` and the
     shortcuts go; `%LOCALAPPDATA%\com.keitora.gpui-preview` stays;
   - reinstall, then uninstall with it ticked: the data folder goes too.
   Keitora is still installed and runs. `HKCU\Software\Classes\AppUserModelId\com.keitora.gpui-preview`
   (written by the app on its first toast) is left behind: a known leftover (no uninstaller hook
   for it yet).

## macOS (P10)

0. `pwsh scripts/gpui-bundle.ps1` on a Mac (unsigned unless `APPLE_SIGNING_IDENTITY` is set) →
   `KeitoraPreview_<v>_aarch64.dmg`.
1. Open the DMG; drag "Keitora Preview" to Applications. Unsigned: right-click → Open the first
   time.
2. It runs beside "Keitora" (both in Applications); the Dock shows "Keitora Preview"; a second
   launch activates the first (LaunchServices).
3. Signed + notarized run (with the release job's secrets): `spctl --assess --type execute -vv
   "/Applications/Keitora Preview.app"` → accepted, Notarized Developer ID.
