# Mac hands-on checklist

A person fills this in on a real Mac, from a real release build. Nothing here has been run yet, and
no item has passed. Under each item, write **pass** or **fail**, and a note when it isn't obvious.

| | |
|---|---|
| Run by | |
| Date | |
| Mac (model, chip) | |
| macOS version | |
| Build (tag, or trial run link) | |
| Old app version used for the update tests | |

## 0. Before you start

- [ ] **Do not tag a release until the Mac release work is merged to `main`.** A tag runs the
      workflow file that is on that tag.
      Result:
- [ ] The signed trial passed: Actions, **Release**, **Run workflow** with `signed-trial` ticked.
      Its `keitora-macos-trial` artifact holds the DMG, `Keitora.app.tar.gz` and its `.sig`.
      Result:
- [ ] Every run below uses a throwaway Keitora home (`scripts/test-home.sh`, or the app's
      `--home <dir>`), never your real one. The one exception is the update tests in section 4
      and 5, which run on a separate Mac user account made for this.
      Result:
- [ ] For the install test, use a Mac without developer tools: a second user account that has
      never installed Xcode's tools, or a clean machine.
      Result:

## 1. Install

- [ ] Download the DMG from the release (or the trial artifact) in a browser. Open it, drag
      Keitora to Applications.
      Result:
- [ ] First open from Applications shows only the normal "downloaded from the internet" prompt.
      No "can't be checked for malicious software" warning, no **Open Anyway** step.
      Result:
- [ ] Opened straight from the mounted DMG (not Applications): the app says to move it to
      Applications before it starts terminals.
      Result:
- [ ] The copy in Applications starts its terminals normally.
      Result:

## 2. The app on a Mac

- [ ] The first window draws quickly (note any delay before the first frame).
      Result:
- [ ] Dark and light: switch System Settings, Appearance. The app follows each time.
      Result:
- [ ] Reduce motion on (Accessibility, Display), then relaunch: nothing scrolls or animates.
      Result:
- [ ] Typing feels immediate in a shell and in `vim`. No stalls.
      Result:
- [ ] A worktree that needs input shows its count on the Dock icon. Past nine it shows the real
      number (10, 11, …), not "9+".
      Result:
- [ ] The menu bar has the app menu (About Keitora, Check for Updates…, Services, Hide, Hide
      Others, Quit), File, Edit, View and Window, and each item does what it says.
      Result:
- [ ] Cmd-Q with sessions running asks first.
      Result:
- [ ] Cmd-W closes the window; clicking the Dock icon opens it again.
      Result:
- [ ] Opening a second copy brings the first one to the front instead.
      Result:
- [ ] Opened from the Dock (not from a terminal), a shell has your login `PATH`: `echo $PATH`
      shows `/opt/homebrew/bin` (or `/usr/local/bin`), and `which claude` finds it.
      Result:

## 3. Terminals and agents

- [ ] A shell opens in every worktree, with your own login shell and `PATH`.
      Result:
- [ ] Claude, Codex and Antigravity each launch, show their status and resume.
      Result:
- [ ] Quit and reopen: the same panes come back on the same server.
      Result:
- [ ] Kill the terminal server (`kill <its PID>`): the app recovers and resumes the sessions.
      Result:
- [ ] Another herdr server on this Mac (started by hand on its own socket) is never stopped,
      adopted or changed.
      Result:
- [ ] Cmd+C copies selected text and never sends an interrupt; with nothing selected, Ctrl+C
      still interrupts.
      Result:
- [ ] Cmd+V pastes text.
      Result:
- [ ] Cmd+V pastes an image (copy a screenshot, paste into an agent's prompt).
      Result:
- [ ] Dropping a file whose name has `$` and a space in it gives the right path in the shell.
      Result:

## 4. Update from the old app (v0.5.2)

Use a copy of real data on a throwaway home or user account. You supply the copy. Scrub names
before pasting any output here.

- [ ] Install v0.5.2 from its release page and open it. Start a shell, a Claude, a Codex, and
      end one session.
      Result:
- [ ] Let it find the new release (or point it at a test server) and install the update.
      Result:
- [ ] The new app opens by itself after the update.
      Result:
- [ ] Settings carried over.
      Result:
- [ ] Each old session came back on the new server as the same kind. The ended one stayed ended.
      Conversations are the same ones.
      Result:
- [ ] No process from the old app or its old server is left (`ps -ax | grep -i herdr`).
      Result:
- [ ] The helper is inside the new app and runs:
      `/Applications/Keitora.app/Contents/Resources/herdr/keitora-herdr --version`.
      Result:
- [ ] The release notes on the release page say what the update ends (an agent's turn still
      running, a command still running in a plain shell) and warn about going back to the old app.
      Result:

## 5. Update from this version to a later one

- [ ] Install this version, then update it to a later release (or a test build signed the same
      way). The app swaps itself and reopens; the reopened copy isn't turned away by the closing
      one.
      Result:
- [ ] The helper is still in the updated app and runs.
      Result:
- [ ] Screen Recording permission given before the update still works after it.
      Result:

## 6. Signing facts

Run these on the installed app and the downloaded DMG. Paste scrubbed output below. If the
`codesign -dvv` text differs from the samples in `tools/keitora-bundle/src/mac.rs`, fix the
samples and the parser together.

```sh
APP=/Applications/Keitora.app
for f in "$APP" "$APP/Contents/MacOS/keitora-cli" "$APP/Contents/Resources/herdr/keitora-herdr"; do
  codesign -dvv "$f"
  codesign -dr - "$f"
done
spctl --assess --type execute --verbose "$APP"
xcrun stapler validate "$APP"
xcrun stapler validate ~/Downloads/Keitora_<version>_aarch64.dmg
spctl --assess --type open --context context:primary-signature -v ~/Downloads/Keitora_<version>_aarch64.dmg
```

- [ ] The app, the CLI and the helper each show `Authority=Developer ID Application: … (<Team
      ID>)` first, then `Developer ID Certification Authority` and `Apple Root CA`, the right
      `TeamIdentifier`, and `runtime` in the flags.
      Result:
- [ ] Each designated requirement has `anchor apple generic` and
      `certificate leaf[subject.OU] = <Team ID>`.
      Result:
- [ ] `spctl` accepts the app (`source=Notarized Developer ID`) and the DMG.
      Result:
- [ ] `stapler validate` passes on the app and on the DMG.
      Result:

## 7. By hand

- [ ] Menus and keyboard shortcuts.
      Result:
- [ ] Copy and paste between Keitora and other apps.
      Result:
- [ ] Typing in other languages (an input method, such as Japanese or Chinese).
      Result:
- [ ] Option-key characters (Option+e then e gives é; Option+3 on a UK layout gives #).
      Result:
- [ ] Notifications.
      Result:
- [ ] Full screen (Ctrl-Cmd-F).
      Result:
- [ ] Several displays: move the window between them, different scaling.
      Result:
- [ ] Screen capture permission asked once, and remembered.
      Result:
- [ ] Sleep and wake: sessions are still there and still respond.
      Result:
- [ ] VoiceOver reads the sidebar and the main view.
      Result:

## Results

| Section | Items | Pass | Fail | Notes |
|---|---|---|---|---|
| 0. Before you start | 4 | | | |
| 1. Install | 4 | | | |
| 2. The app on a Mac | 10 | | | |
| 3. Terminals and agents | 9 | | | |
| 4. Update from v0.5.2 | 8 | | | |
| 5. Update to a later version | 3 | | | |
| 6. Signing facts | 4 | | | |
| 7. By hand | 10 | | | |
| **Total** | **52** | | | |

Build this was run on:
