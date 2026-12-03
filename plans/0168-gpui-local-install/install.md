# Keitora Preview: local install

The GPUI app installs as **Keitora Preview**, beside your Tauri Keitora. They have separate
folders, a separate Start menu entry, and separate data. Neither one sees the other's files.

## Where the installer is

```
target\gpui-bundle\<version>\KeitoraPreview_<version>_x64-setup.exe
```

`bundle-summary.json` sits next to it and records the version, the herdr sidecar build
(`0.9.5-keitora.<build id>`), and the fact that the build is unsigned.

## Install

1. Quit nothing. The installer leaves your Tauri Keitora and its herdr alone.
2. Run `KeitoraPreview_<version>_x64-setup.exe`.
3. **SmartScreen:** the build is unsigned, so Windows shows "Windows protected your PC".
   Click **More info**, then **Run anyway**. You only see this once for each new installer.
4. The install is per user and needs no admin prompt. It goes to
   `%LOCALAPPDATA%\Keitora Preview` and adds a **Keitora Preview** Start menu entry.

What lands in the install folder:

| Path | What |
|---|---|
| `keitora-gpui.exe` | the app |
| `herdr\keitora-herdr.exe` | its own herdr server, the Keitora fork, used only by this app |
| `herdr\conpty\` | Microsoft's ConPTY runtime (`conpty.dll`, `OpenConsole.exe`), unmodified |
| `licenses\` | notices for herdr and its dependencies |
| `uninstall.exe` | the uninstaller |

App data (window state, logs, downloaded updates) goes in `%LOCALAPPDATA%\com.keitora.gpui-preview`.

## Use your real projects

The preview opens on demo data. Real-projects mode is opt-in:

1. Open **Settings → Preview** and turn on **Use my real projects**.
2. Confirm, then restart the preview.

To turn it off, turn the switch off and restart. The setting is saved as `preview.json` in the
preview's data folder. It counts as your sign-off, and only a normal start of the installed
preview reads it (the Start menu shortcut, or the relaunch after an update).

What you get:
- **Rail:** your registered projects. Picking one is the preview's own choice, so your Tauri
  Keitora's active project doesn't change. Reorder, remove and the diff base are read-only.
- **Board:** your tasks, read-only for now.
- **Launching a worktree** opens a plain `cmd.exe` shell in it, on the preview's own terminal
  server. It has your `PATH` and profile, so `claude`, `codex` and `keitora` work as in any
  terminal and report to Keitora as usual. The preview starts no agent itself, and Restart and
  Fresh are refused on these shells.
- **One app per worktree.** A worktree where your Tauri Keitora has a session won't open in the
  preview. Your Keitora must be running so the preview can check. Likewise, don't start a
  Keitora session in a worktree the preview has a shell open in.
- **Session hooks.** The preview keeps the hooks agents report through in place in every
  worktree of the project it shows, filling only what is missing beside your Tauri Keitora's own:
  `.claude/settings.local.json`, plus `.codex/hooks.json` for Codex worktrees, plus the
  Antigravity hook and trust. A new worktree gets them within about 30 seconds.
- **Codex typed by hand reports only once trusted.** A `codex` you start in one of these shells
  runs the project's `.codex/hooks.json` only after you trust it (Codex asks). Until then its
  session shows no state.
- **Notifications** for these sessions still come from your Tauri Keitora.
- **Shells close with the preview:** quitting it, applying an update or restarting its terminal
  server closes them. A worktree added while it runs needs a restart before it can open.
- **If it can't start** (for example, a worktree is missing on disk), it opens on the demo data,
  so Settings is still reachable.

### Adding projects and worktrees

Add project, the worktree picker and New worktree are refused on your real projects until you
allow them with a second switch:

1. With **Use my real projects** on, open **Settings → Preview** and turn on **Let the preview add
   projects and worktrees**. It is available only while real projects are on.
2. It asks first and lists the known gaps. Confirm, then restart the preview.

The known gaps:
- The two apps don't lock the registry. A change saved at the very moment your Tauri Keitora saves
  can be lost; make it again.
- Your Tauri Keitora shows a worktree added here when it next loads the project.

Turning **Use my real projects** off takes this permission back too.

From a terminal, `keitora-gpui --live` does the same for one run, but only with
`KEITORA_GPUI_LIVE_HOME=signed-off` set in that shell. Don't set that for your whole account:
every agent pane would inherit it.

## What it never touches

- **Your installed Keitora.** It has a different install folder, data folder, Start menu
  entry and uninstall entry, so installing, upgrading or uninstalling the preview leaves it as it is.
- **Your live herdr.** The preview runs its own bundled `keitora-herdr` server with its own
  socket. It never starts, stops or attaches to the herdr your Tauri Keitora and agents use,
  and `herdr\` is never put on your system `PATH`. In real-projects mode it only reads that
  herdr's `status` and `pane list`, to keep out of worktrees it is using.
- **Your Keitora registry** (`%APPDATA%\keitora\keitora.toml`) and task databases. The
  preview reads them in real-projects mode and never writes them.

The only Windows registry entries it adds are its own: the per-user uninstall entry
(`HKCU\…\Uninstall\Keitora Preview`) and the Start menu shortcut's app ID.

## Upgrade

- **From the app:** it checks for updates 30 s after launch and every 6 h after that. Click
  **Install** on the banner. The app quits, stops its own herdr server, runs the new installer
  silently and relaunches.
- **By hand:** quit Keitora Preview and run the newer `KeitoraPreview_<version>_x64-setup.exe`.
  The installer stops the preview's own herdr server and replaces the whole install folder,
  including `herdr\`.

## Uninstall

Go to **Settings → Apps → Installed apps → Keitora Preview → Uninstall**, or run
`%LOCALAPPDATA%\Keitora Preview\uninstall.exe`.

The uninstaller stops the preview's herdr server and removes the install folder. To remove the
app data too, tick **Delete the application data** on its first page. Your Tauri Keitora, its
herdr, and `keitora.toml` are untouched either way.
