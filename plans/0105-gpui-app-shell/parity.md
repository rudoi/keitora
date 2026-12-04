# App shell parity (Tauri/React → GPUI)

Reference: `plans/0105-gpui-app-shell/research/tauri-shell.md`. ✅ parity · ➕ new in GPUI · ⚠️ departure
(deliberate) · ⏳ owed elsewhere.

| Row | Tauri/React | GPUI | |
|---|---|---|---|
| Identity | `com.keitora.dispatch`, "Keitora" | `com.keitora.gpui-preview`, "Keitora Preview" (`shell/identity.rs`); AUMID set at startup | ✅ ADR 0002 |
| Data folder | `~/.keitora` (`KEITORA_HOME`) | `%LOCALAPPDATA%\com.keitora.gpui-preview` or `KEITORA_GPUI_DATA_DIR` (sandbox); a folder inside the live home is refused | ➕ |
| Old state file | — | `%LOCALAPPDATA%\keitora-gpui-poc\state.json` copied once | ➕ |
| Single instance | none (second process) | mutex + pipe per (data folder, exe); second launch activates the first and exits; acknowledged hand-off | ➕ |
| Single instance, macOS/Linux | — | always primary; macOS relies on LaunchServices | ⏳ #107 |
| Window state | none (1100×760 default) | position, size, maximised (incl. minimised-from-maximised), monitor; saved on accepted close; off-screen recentred; `--width/--height` override | ➕ |
| OS notification text | `Keitora — {wt}` / escalation, task title, `needs attention` | same (`notification_title`, the store's body) | ✅ |
| Routing | macOS + focused → in-app; else OS | same (`attention::route`) | ✅ |
| Suppression | `shouldSuppressNotification` | same, before routing | ✅ |
| Repeat for a worktree | a new toast each time | replaces the worktree's toast (same tag) | ⚠️ kinder, matches in-app key de-dup |
| Click | unminimise/show/focus + `selectLane` (any project) | `activate_window` + rail `jump_to` → `select_lane` for any known project (switches; the active project still loading parks the lane with no second switch); an unknown key only activates | ✅ (#124) |
| Background projects | `bg_notifier.rs`: a latch per resolved name, rising edge, silent seed, stale rows skipped; `Keitora — {project}/{wt}`; no suppression | the store steps a latch per resolved name from the overview (`derive_background`), same rules via `AttentionLatch`; `background_notification_title`, toast key `attention-{key}/{wt}`; no suppression; only where OS notifications are on (off in mock and root-rail runs) | ✅ (#124) |
| Background, switching away | a background pass re-fires everything still needing input | the project takes a copy of its active latch (as of its last look at its own sessions), so nothing already told or seen fires again; a turn ending in the switch still does | ⚠️ kinder (#124) |
| Background, becoming active | React seeds silently once ready | same: the background latch is dropped in the switch batch; a turn finishing during a cold switch isn't news | ✅ same gap as React |
| Background on the real backend | live rows from the engine | overview rows are stale until #102 confirms sessions, and stale rows never step a latch, so nothing fires yet; #102 must give the overview live rows too | ⏳ #102 |
| AUMID for dev builds | borrows PowerShell's | GPUI registers the preview id under HKCU on first toast | ⚠️ no borrowed id |
| Permission | `requestPermission` once | none on Windows; macOS through GPUI | ⏳ macOS run owed |
| Badge count | active project's `needsInput` and unacknowledged | active project's attention map, counted only from a fresh, ready read; 0 across a switch | ⏳ acknowledgement → #100 |
| Badge on Windows | Tauri `setBadgeCount` (limited) | overlay icon: red disc, `1`–`9`, `9+`, DPI-sized; retried until the taskbar button exists | ✅/➕ |
| Badge on macOS | dock badge | none (no GPUI API) | ⏳ #107 |
| Close guard decision | `!quitting && live > 0` (`engine.running_count`) | same rule on the daemon's session count from the store | ⚠️ agents vs sessions → #102 |
| Quit prompt text | `Quit Keitora?` / `The daemon is holding …` / `Quit anyway` + `(sessions keep running)` / `Stop all & quit` / `Cancel` | same strings, native TaskDialog; first button one line; dialog caption is GPUI's fixed "Warning" | ⚠️ until #92's QuitConfirm |
| Stop all | `client.shutdown()`, error ignored, exit | `Backend::stop_all_sessions`, error logged, quit | ✅ |
| Busy | buttons disabled while busy | a busy latch ignores further closes until answered | ✅ |
| Updater applying | prevent close, no dialog | — (seam in `shell/close.rs`) | ⏳ #111 |
| Quit shortcut/menu | none | none; any later one must go through the guard | ✅ |
