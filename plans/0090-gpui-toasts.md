# 0090 — GPUI port: toasts and notices

## Goal

Give the GPUI app (`gpui/app`) a toast system at parity with the React app's two Radix toast
providers, and route every surface that React toasts through it. Today the GPUI app reports these
moments on stderr (the rail), on an inline notice line (the board) or on a banner strip over the
terminal (the pane), because it had no toast system.

## What React does (the parity target)

React has **two** toast providers, both Radix Toast, both mounted once in `App.tsx`:

| | `Toast.tsx` (`useToast().showToast`) | `AttentionBanners.tsx` (`showAttention`) |
|---|---|---|
| Use | every failure and confirmation in the app (~55 call sites) | a non-focused worktree needs input |
| Placement | bottom-right, 16 px in, 320 px wide (`max-w-[90vw]`) | top-right, 16 px in, 320 px wide |
| Look | `bg-2`, card radius, `border-urgent/30`, 12 px `text-urgent` for **every** message (success lines too), shadow | `bg-2`, `border-accent/40`, semibold `tx-1` title over `tx-2` body, both truncated |
| Content | one message; optionally **one** action button (`pane-btn-secondary`) | title `Keitora — {worktree}` + body |
| Close | × button (`aria-label="Dismiss"`), swipe right | × button, swipe right; a click on the body runs `onClick` (jump to the worktree) and closes |
| Auto-hide | 5 s; **15 s** when it has an action | 6 s |
| Pausing | Radix pauses the timer while the pointer is over the viewport or focus is inside it, and while the window is blurred; it resumes with the time left | same |
| Stacking | **one visible at a time**: a new call replaces the current toast and restarts its timer (re-mount by key) | same |
| Motion | `animate-none` on open and close: no motion at all | same |
| Layer | `--z-toast: 2500`, above dialogs and menus | same |

There is no warning kind and no de-duplication beyond "the newest replaces the current one".

Where the relevant surfaces toast in React:
- **Rail** (`Rail.tsx`, `rail/RailProjects.tsx`, `App.tsx` lane actions): a failed lane action,
  reveal, open, project removal (`String(e)`), "Removed {key} from the registry.", a failed
  reorder, "Could not restart daemon: {e}". Rail-driven project switches are `silent` (no
  "Switched to" line), but a failed switch still toasts.
- **Board** (`useDispatchActions.ts`): a queued dispatch toasts `classifyDispatch`'s line
  ("Queued #id — @wt busy"); a failed dispatch or release toasts **and** sets the inline error.
  Other board actions (`act`) only set the inline error.
- **Terminal pane** (`TerminalPane.tsx`): a size-refused paste (`pasteRefusedMessage`), the
  fallback writer's refusal, a failed link open (`Could not open link: …`), and "Could not
  terminate {name}: {e}". A paste that fails for another reason is dropped silently, and a failed
  clipboard-image save falls back to a text paste. The pane has **no** paste banner; its inline
  surfaces are the status overlays, the reattached pill and the live pill (and the DriveBanner,
  which belongs to the pane-overlays task).
- **Attention** (`attention.ts` → `showInAppBanner`): fires on a worktree's transition into
  "needs input" (`!before && now`), never for a worktree first seen after the seed, never on a
  project switch's reseed, suppressed for the worktree the user is looking at
  (`shouldSuppressNotification`). The body is `escalationBody`, else the active task's title, else
  "needs attention". In-app only when the app is focused **on macOS**; elsewhere it posts an OS
  notification.

## Scope

**In:**
- A toast model (pure, in `keitora-ui-model`) and a toast layer (GPUI, in `gpui/app`).
- Kinds `info`, `success`, `error`, and `attention`; title and body; one action button; dismiss.
- Routing: rail failures and confirmations, the board's queued line and its dispatch/release
  failures, the pane's paste refusals, paste and image failures and link failures, and attention
  toasts that jump to the worktree.
- A `MockBackend::set_attention` hook so tests and demos can move a worktree's attention.
- Headless GPUI tests, screenshots (dark and light), a parity file, and a perf check.

**Out:**
- OS notifications, click-to-focus from the OS, the taskbar badge and the macOS-only in-app
  routing rule (the app shell task). Until then the GPUI app shows attention in-app on every
  platform.
- The attention latch and acknowledgement rules (`latchIdleFromTurn`, `needsInput`,
  `nextAcknowledged`): the rail-parity task ports them. Here, attention values come from the mock.
- Toast call sites on surfaces that are not ported yet (settings, deps, updates, recovery,
  transfer, diagnostics): each arrives with its surface, through this API.
- F8 to focus the viewport, Escape to dismiss and swipe to dismiss (keymap and accessibility tasks).

## Decisions

| # | Decision |
|---|---|
| D1 | **Our own component, not gpui-component's `Notification`.** `Notification` + `Root` (0.11.0) was checked against the parity table and misses most rows: every autohiding item gets a fixed 5 s (`ToastOptions { timeout: autohide.then_some(5s) }`), and an action turns autohide **off** (React keeps 15 s); it always plays a 400 ms enter / 200 ms exit slide with no reduced-motion hook (React: none); while anything is shown it advances on a **50 ms timer** (idle CPU budget P8); `max_items` is global, not one per placement; it is 382 px wide with a title-bar margin; it needs the window's root wrapped in `Root`, which changes every surface's view tree; and gpui-component owns the app-global system-notification response handler once `Notification` is used, which the app-shell task will want. A small own layer is ~300 lines and matches React row for row. `Root` stays available for the dialogs task; the toast layer can sit under it unchanged. |
| D2 | **Model** (`keitora_ui_model::toast`, no GPUI): `ToastKind { Info, Success, Error, Attention }`, `Toast { kind, key: Option<String>, title: Option<String>, body, action: Option<label> }`, and `ToastStack`, a pure state machine on a millisecond clock: `push(toast, now) -> ToastId`, `dismiss(id)`, `pause(now)` / `resume(now)`, `deadline()` and `expire(now)`. **Regions:** `Attention` shows top-right, every other kind bottom-right; each region shows **one** toast. **Replacement:** a push replaces the region's toast and restarts its timer (React). **De-duplication:** a push whose `key` matches the shown toast's keeps its id (the element is updated in place rather than replaced) and restarts the timer; without a key, every push is a new toast. **Durations:** 5 s, 15 s with an action, 6 s for attention. **Pause:** a region pauses while hovered; both pause while the window is inactive; resume keeps the time left. |
| D3 | **Kinds.** React draws every dispatcher toast urgent-red, including "Removed … from the registry". The plan asks for info, success and error, so the GPUI port classifies each call site: failures are `Error` (React's exact look: `urgent` text, `urgent` 30 % border), confirmations `Success` (`idle` green), neutral notes `Info` (`accent_text`, accent border, the board notice line's colour). Recorded in parity as a deliberate departure. No warning kind: React has none. |
| D4 | **Layer.** A `ToastCenter` GPUI global holds one `Entity<ToastLayer>`, created on first use. Anything with `&mut App` calls `toast::show(cx, Toast)` (plus `on_action` / `on_click` callbacks, which take `&mut Window, &mut App`). The window's root view (`FocusShell`, or the rail when it is the root) adds the layer as its last child, `.cached()`, inside `deferred(...).with_priority(…)` so it paints above popup menus (React's toast layer is above dialogs and menus). The layer re-renders only when a toast changes: one GPUI timer task per region, armed for the deadline, no polling; with no toast it renders an empty, zero-size element. The layer `occlude`s only its cards, so clicks elsewhere go through. |
| D5 | **Card.** 320 px wide (capped at 90 % of the window), 16 px from the corner, `bg2`, 8 px radius, 1 px border by kind, a soft shadow, 12 px text, 14 px/12 px padding, `gap 12`; title semibold `tx1` and body `tx2` truncated for attention; a `pane-btn-secondary`-styled action button; a 13 px × close icon (`tx3`, `tx1` on hover). Attention's body area is one click target that runs the jump and closes. No motion in any mode (React's `animate-none`), so reduced motion is respected trivially. Every element gets a stable id (`ids::TOAST_*`) and `test_text`. |
| D6 | **Rail routing.** `RailView::call`'s failures become `Error` toasts with the backend's message; `Terminate` says "Could not terminate {wt}: {e}" (`TerminalPane.tsx`), the daemon restart "Could not restart daemon: {e}", restart-to-finish "Could not restart herdr: {e}" (`DepsSection.tsx`); a failed reorder and a failed switch toast the error; a removal toasts "Removed {key} from the registry." (`Success`) or its error. Rail switches stay silent on success, as React's rail switches are. Snapshot read failures (`load_all`) and state-file saves stay on stderr: React logs them to the console, not a toast. |
| D7 | **Board routing.** The notice line goes: a queued dispatch toasts its line as `Info` (key `board-queued`). A failed dispatch or release toasts `Error` **and** keeps the inline error; claim and the other `act` paths keep only the inline error (React). `BoardStore::notice`, `set_notice`, `NOTICE_TIME`, `notice_task` and `ids::BOARD_NOTICE` are removed. |
| D8 | **Pane routing.** The pane's banner strip goes (React has none): a size-refused paste, a failed paste write ("Paste failed: {e}"), a failed image save and a failed link open become `Error` toasts (key `pane-{lane}`). `write_error` stays recorded. Keeping the failed-write toast is a small departure (React drops it silently); recorded in parity. The status overlays and both pills stay inline, as in React. |
| D9 | **Attention.** A pure `AttentionWatch` (in the model) follows the rail store's attention map: it seeds silently on the first ready read and on every project change, records a worktree first seen after the seed as a baseline, and reports a worktree whose attention goes from none to some (`!before && now`). The shell drops the worktree the user is looking at (`should_suppress_notification(window_active, view, selected, wt)`, ported with `isWorktreeFocused` and their TS tests) and shows an `Attention` toast: title `Keitora — {wt}`, body `escalation_body` (ported with its tests), else the worktree's active task title, else "needs attention"; key `attention-{wt}`. A click goes to the Focus view (React goes to Grid, which is not ported) and selects the lane through the rail, which switches nothing (it's the active project). |
| D10 | **Mock hook.** `MockBackend::set_attention(worktree, Option<AttentionKind>)` on the active project emits `SessionsChanged`, which the rail already answers with an attention read. The ticker never calls it, so the perf suites are unchanged. |
| D11 | **Tests.** Model: `ToastStack` (replace, key de-duplication, the three durations, pause/resume with the time left, expiry, regions independent), `AttentionWatch` (seed, baseline, transition, project switch, kind change is not a new arrival), and the ported `isWorktreeFocused` (3), `shouldSuppressNotification` (4) and `escalationBody` (3) tests. Headless GPUI (MockBackend, fixed metrics): each kind renders with its text; close; auto-hide at 5/15/6 s on the manual clock; hover pauses; an action runs and closes; de-duplication keeps one card; each routed surface raises the expected toast (rail failure via `fail_next`, a reorder failure, removal success, board queue and failure, a pane paste refusal and failed write, a link refusal); attention fires for a non-selected worktree, not for the selected one in Focus, fires in Board view, and its click selects the lane and shows Focus. |
| D12 | **Screenshots.** `--toast-demo error|success|info|action|attention` (screenshot only) raises a fixed toast before the capture; dark and light; inspected. |
| D13 | **Perf.** `pwsh scripts/gpui-perf.ps1 --runs 3` before landing; no toast shows in any suite, so a real regression would mean the empty layer costs something. |

## Revisions after the refine pass (binding; these replace D1–D13 where they conflict)

One read-only review (a fact check against the code plus an adversarial pass) confirmed the parity
table, the `Notification` claims in D1 (`notification.rs:30-34, 346-352, 554, 581-588, 884-885`),
the Radix pause/resume behaviour (`react-toast/dist/index.mjs:118-123, 340-349`; each provider has
its own pause flag, matching separate regions), the TS test counts (3/4/3) and the silent rail
switches. It changed the following:

- **V1. Attention seeds only on a fresh attention read.** On a cold switch the mock sends
  `WorktreesChanged` (which reads worktrees only) before `SessionsChanged`, so the store turns
  ready while it still holds the old project's attention map, read on `ProjectChanged`. Seeding
  from that map would toast every worktree of the new project that already needs input. The shell
  therefore feeds `AttentionWatch` only from a rail batch that carried an `Update::Attention` (the
  rail reports it with its `Focus`-style event), never from an unrelated batch. With the mock's
  ordered batches the first such batch after ready belongs to the new project. Out-of-order batches
  on the real backend are a risk recorded for the RealBackend task (tag attention reads with their
  project there).
- **V2. Test windows start inactive** (`TestWindow::is_active` is false). The toast tests activate
  the window first, and the inactive pause is tested end to end with
  `VisualTestContext::deactivate_window`, not only in the model.
- **V3. Paint order settled:** gpui-component's menus paint at `POPUP_PRIORITY = 100` plus one per
  submenu level; gpui-component's own notification layer sits near 11. `LAYER_PRIORITY = 1_000`
  clears both. Risk 1 is closed.
- **V4. Drive confirmations** (missed in D6): React toasts each drive action's result
  (`drives.ts:runDriveAction`): "Took over N prompt(s) in X." / "No pending prompts to take
  over.", "Paused {driver}'s drive of X.", "Resumed {driver}'s drive of X.", "Released X.", and
  the error verbatim. The message half is ported as `drive_action_toast` in `model/drive.rs` with
  the two TS tests' expectations; the rail shows them as `Success` toasts.
- **V5. Every `call()` site, spelled out.** Lane actions (restart, launch, transfer, switch), the
  reveal, and the UI stubs (new worktree, diff, open, open health, deps, footer, add project) toast
  the backend's message on failure (React's `String(e)`); terminate says "Could not terminate
  {wt}: {e}"; the daemon restart "Could not restart daemon: {e}"; restart-to-finish "Could not
  restart herdr: {e}". `call` takes an optional prefix instead of the stderr label.
- **V6. Second pane departure recorded:** a failed clipboard-image save toasts "Could not save the
  pasted image: {e}" where React falls back to a text paste. In GPUI the image path is only taken
  when the clipboard has no text, so there is nothing to fall back to; recorded in parity.
- **V7. The attention card's gap is 8 px** (`gap-2`); 12 px is the notice card's.
- **V8. An attention click never switches project.** `store.select_lane` parks a pending focus and
  switches back when the project changed within the 6 s. The click captures the project it was
  raised for and only selects the lane while that project is still the active, ready one;
  otherwise it just closes.
- **V9. Tests that change** (listed so none is missed): `board/interaction_tests.rs` (the
  `BOARD_NOTICE` checks and the queued drop now assert the toast), `board/store.rs`'s messages
  test (`set_notice` goes), `focus/tests.rs` (the paste refusal, the failed write and the link
  refusal now assert toasts; `banner()`, `BANNER_TIME` and `pane_banner*` go), `ids.rs`, and
  `rail_tests.rs`'s reorder failure (keeps `reorder_error()` and also asserts the toast).
  `DispatchEffect::Queued { notice }` is renamed `{ toast }`, as TS's `effect.toast`.
- **V10. The layer when empty** renders a bare element with no hitbox; with toasts it is a
  deferred, absolutely positioned, full-window box whose only hitboxes are the cards. The rail
  draws the layer only when it is the window's root (`RailView::host_toasts`), never inside the
  shell, so it is never drawn twice. The layer is drawn uncached: it is an empty element almost
  always, and a cached view around a deferred child gains nothing.
- **V11. Keys stay, used sparingly.** The review notes that with no motion an in-place update looks
  like a replacement. The brief asks for de-duplication by key, and keeping the id is what lets a
  re-raised toast keep its handlers and the pointer's pause, so it stays in the model (small, tested);
  only the board's queued line and attention (`attention-{wt}`) use keys. Pane toasts carry none.

## Architecture

```
keitora-ui-model
  toast.rs           ToastKind, Toast, ToastStack (pure timing + replacement + dedupe)
  attention.rs       AttentionWatch, is_worktree_focused, should_suppress_notification,
                     escalation_body (ports of attention.ts pieces + tests)
gpui/app
  toast.rs           ToastCenter global, ToastLayer view (cards, timers, hover/activation
                     pause), toast::show / Toast builder with callbacks
  focus/mod.rs       renders the layer; attention → toasts; jump on click
  rail.rs            call/reorder/switch/remove/restart → toasts; renders the layer when root
  board/mod.rs       queued → Info toast; dispatch/release failures → Error toast + inline error
  focus/pane.rs      banner strip removed; paste/link failures → Error toasts
gpui/backend
  mock.rs            set_attention hook
```

## Risks

- **Deferred priority vs gpui-component's `PopupMenu`.** If the menu's deferred priority is higher
  than ours, a toast would paint under an open menu. Checked in a test by reading the paint order,
  or by picking a priority above gpui-component's.
- **Hover pause in headless tests.** Simulated mouse moves drive `on_hover`; if that proves
  unreliable, the hover path is tested through the model and the layer's handler directly.
- **Window activation in tests.** The test platform may not expose deactivation; then the
  inactive pause is covered at the model level only.
- **Board perf.** The board's header no longer has a notice child: nothing else changes in the
  board's render, so the board suite should be flat.

## Open questions (settled with the recommendation)

1. *Stack several toasts instead of one?* No: React shows one per region; parity first.
2. *Keep the pane banner for errors React drops?* No: one surface for failures; the failed write
   becomes a toast.
3. *Show attention in-app on Windows?* Yes, until the app shell adds OS notifications, so the
   feature is visible; the shell task applies React's macOS-only rule.
