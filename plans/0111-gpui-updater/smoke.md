# #111 self-updater: smoke steps owed to the human

Nothing here was run by the agent: it never installs anything, never reads the signing secrets,
and never reaches the real GitHub releases. Everything below runs on your machine, against a
local server, with the real updater key. Allow about 30 minutes for Windows.

What the automated tests already cover (no human needed): manifest parsing, version order,
minisign verification with `file:`/`version:` binding (throwaway keys), the transport rules
(https, hosts, redirects, caps), download + verify + cancel against an in-process mock release
server, the staged/committed install and its runner (recorded, never run), the macOS archive
guards and bundle swap on temp folders, and an app-level test from the banner's Install to the
committed installer command.

## Windows: a real upgrade, 0.x.0 → 0.x.1

You need: the updater key (`TAURI_SIGNING_PRIVATE_KEY` and its password), `minisign` 0.10 or
later (`winget install jedisct1.minisign`), Python (for a static server), and an existing
install of the Tauri Keitora to check it is left alone.

1. **Build and install the old version.** On a clean branch:
   `pwsh scripts/gpui-bundle.ps1`, then run
   `target\gpui-bundle\<v>\KeitoraPreview_<v>_x64-setup.exe` and finish the install. Start
   Keitora Preview from the Start menu once and close it.
2. **Build the new version.** Bump `version` in `gpui/app/Cargo.toml` by one patch (don't
   commit), then `pwsh scripts/gpui-bundle.ps1` again. Copy
   `target\gpui-bundle\<new>\KeitoraPreview_<new>_x64-setup.exe` into a fresh folder, say
   `D:\scratch\release`.
3. **Sign it the way the release must** (the published name and the version in the trusted
   comment, tab-separated):

   ```powershell
   cd D:\scratch\release
   $key = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($env:TAURI_SIGNING_PRIVATE_KEY))
   Set-Content -NoNewline key.txt $key        # delete it at step 9
   $f = "KeitoraPreview_<new>_x64-setup.exe"
   $t = "timestamp:$([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())`tfile:$f`tversion:<new>"
   minisign -S -s key.txt -m $f -t $t         # asks for the key's password
   $sig = [Convert]::ToBase64String([IO.File]::ReadAllBytes("$f.minisig"))
   ```

4. **Write the manifest** `latest.json` in the same folder:

   ```powershell
   @{ version = "<new>"; notes = "Smoke test."; pub_date = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ");
      platforms = @{ "windows-x86_64" = @{ url = "http://127.0.0.1:8765/$f"; signature = $sig } } } |
     ConvertTo-Json -Depth 4 | Set-Content latest.json
   python -m http.server 8765 --bind 127.0.0.1
   ```

5. **Start the installed old version against it** (in a second terminal):

   ```powershell
   $env:KEITORA_GPUI_UPDATE_URL = "http://127.0.0.1:8765/latest.json"
   & "$env:LOCALAPPDATA\Keitora Preview\keitora-gpui.exe"
   ```

   Within about 30 s the banner reads **"Keitora <new> is available. Your sessions keep
   running."** (Release notes opens the `gpui-preview` tag page; that page may not exist yet.)
6. **Install.** Click **Install & restart**. Expect: "Downloading N%…", then "Restarting…"; the
   window closes; the NSIS installer shows its progress only (passive); Keitora Preview starts
   again by itself. Check the new version in the exe's Properties → Details.
7. **Check what must not change:**
   - the Start-menu shortcut is still there and still named Keitora Preview (`/NS`);
   - the Tauri Keitora still starts and is its old version; nothing under `%LOCALAPPDATA%\Keitora`
     or `%USERPROFILE%\.keitora` changed;
   - `%LOCALAPPDATA%\com.keitora.gpui-preview\updates` is empty after the relaunch;
   - no stray `keitora-gpui.exe` or installer process remains (Task Manager).
8. **Negative checks** (restart the old version for each; reinstall it first if step 6 upgraded):
   - Replace the installer in `D:\scratch\release` with any other file of the same name: the
     banner reads "Update failed: The update's signature is invalid: …" and nothing installs.
   - Sign with `file:Keitora_<new>_x64-setup.exe` in the trusted comment instead: refused the
     same way ("it signs …, not …").
   - Stop the Python server, then Install: "Update failed: offline".
   - Close the window during "Downloading…": it closes (the download is cancelled, nothing is
     left in `updates`). Closing during "Restarting…" does nothing until the app quits itself.
   - Put `"updates.auto_check": false` in
     `%LOCALAPPDATA%\com.keitora.gpui-preview\state.json` and restart: no banner appears by
     itself.
9. **Clean up:** delete `D:\scratch\release` (including `key.txt`), revert the version bump,
   and unset `KEITORA_GPUI_UPDATE_URL`.

Report back: the version before and after, whether the relaunch happened, the Start-menu
shortcut's state, and any banner text that differed from the above.

## A development dry run (no install, no key)

With a debug build and a throwaway data folder, the flow up to the install command can be seen
without installing anything. Because the embedded key verifies the signature, this needs a
manifest signed as in Windows steps 3 and 4:

```powershell
$env:KEITORA_GPUI_DATA_DIR = "D:\scratch\gpui-data"
cargo run -p keitora-gpui -- --updater release --update-dry-run --update-url http://127.0.0.1:8765/latest.json
```

Install & restart closes the window and prints
`update dry run: would start "…\updates\KeitoraPreview_<new>_x64-setup.exe" "/P" "/R" "/NS"`.

## macOS (Apple silicon), once a macOS build exists

The same as Windows with `KeitoraPreview.app.tar.gz` and `darwin-aarch64`, with
`file:KeitoraPreview.app.tar.gz` in the trusted comment and the archive from the bundle's
output. Install from the DMG into `/Applications` first. Expect: the window closes, a new
instance opens at once from the swapped bundle (`open -n`), with no Gatekeeper prompt. Also
check that a copy run from the mounted DMG (`/Volumes/…`) refuses with "Move Keitora Preview to
your Applications folder, then try again." The macOS-only code (the atomic swap and the reopen)
is first compiled by CI's macOS job.

## Hand-offs

- **Release job (#112):** sign each file after renaming it to its published name, with
  `file:<published name>\tversion:<v>` in the trusted comment; publish `gpui-preview` as a
  published prerelease (not a draft); upload `latest.json` last.
- **Managed server (#126):** implement `updates::ManagedServer::stop_for_update` (stop the
  app's own server and wait for it to exit); settle the banner wording that running sessions
  will be interrupted.
- **Settings (#95):** a toggle over `updates.auto_check` and a "Check now" button calling
  `UpdatesStore::check`.
