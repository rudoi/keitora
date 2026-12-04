# Tauri app shell: what exists (parity reference)

Read-only survey of `src-tauri/` and `src/` at `gpui-poc` (2026-11-28). Citations are file:line.

## Identity
- `productName` `Keitora`, `identifier` `com.keitora.dispatch`, binary `keitora-app`
  (`src-tauri/tauri.conf.json:3-6`); one window labelled `main`, 1100×760.
- Bundles: `dmg`, `nsis` (`currentUser`).
- App state lives under `~/.keitora/` (`crates/keitora-tasks/src/home.rs:15-28`; `KEITORA_HOME`
  overrides). The app uses no Tauri `app_data_dir`.

## Single instance — none
No `tauri-plugin-single-instance`; the builder at `host.rs:2637-2652` has no such plugin, so a
second launch is a second process. `session_toast.rs:79-87` `focus_target` (unminimize, show,
set_focus) is the closest existing "bring to front".

## Window state — none
No window-state plugin or capability; no saved geometry. The only window lifecycle hook is
`host.rs:2738-2780` (`Destroyed` → `set_window_open(false)`).

## OS notifications
- `notify_session` (`session_toast.rs:117-125`) ← `useAttention` via `src/lib/ipc.ts:607-620`.
- Windows: `tauri_winrt_notification::Toast` directly (`session_toast.rs:59-76`); the plugin is used
  elsewhere and drops click events on desktop (module header 3-9).
- Title `Keitora — {worktree}`; body = escalation body (`{driver} escalated: {reason}`, reason cut
  at 140 + `…`), else task title, else `needs attention` (`attention.ts:111-124, 314-321, 338-339`).
- Background projects: `bg_notifier.rs:286-304`, title `Keitora — {project}/{worktree}`.
- AUMID: `toast_app_id` (`session_toast.rs:95-111`): the bundle id for installed builds; dev builds
  in `target/` borrow PowerShell's AUMID because an unregistered id shows nothing.
- Click: `on_activated` → `focus_target` then `notification://activated {project, worktree}` →
  `App.tsx:1149-1172` `focusPerfSession` → `selectLane`.
- Routing (`attention.ts:322-329`): app focused **and** macOS → in-app banner
  (`AttentionBanners.tsx`, 6 s); otherwise the OS toast (Windows/Linux toast even when focused).
- Fires only on a not-needs-input → needs-input transition, unsuppressed, unacknowledged
  (`attention.ts:381-398`); `shouldSuppressNotification` (`:142-149`).

## Badge
`getCurrentWindow().setBadgeCount(n | undefined)` (`attention.ts:253-261`); count = active project's
worktrees with `needsInput` and not acknowledged; 0 → `undefined` (clears). Updated at seed, after
each transition pass, and on sessions/view/selected/focus/project changes. Background projects not
counted. Tauri's Windows badge support is limited (overlay-icon based).

## Close guard
- `host.rs:2738-2780` `CloseRequested`: updater applying → `prevent_close()`, no dialog. Else
  `should_prevent_close(quitting, live)` (`host.rs:2305-2310`, `!quitting && live > 0`) →
  `prevent_close()` + emit `app://close-requested` with `live` (= `engine.running_count()`).
- `app_quit_keep` (latch + `exit(0)`, sessions keep running) and `app_quit_stop` (latch +
  `client.shutdown()` + `exit(0)`) at `host.rs:2312-2327`.
- `src/components/QuitConfirmModal.tsx`: title `Quit Keitora?`; `The daemon is holding {1 live
  session | N live sessions}. Choose what happens when you quit.`; `Quit anyway` +
  `(sessions keep running)`; `Stop all & quit` (urgent); `Cancel`. Buttons disabled while busy.
- Tests (`host.rs`): `prevents_close_when_live_sessions_and_not_quitting` (:3492),
  `allows_close_when_no_live_sessions` (:3497), `close_guard_counts_the_engines_running_agents`
  (:3506), `allows_close_when_already_quitting` (:3530). No React test for the modal.
