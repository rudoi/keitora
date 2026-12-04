# 0090 — Toast parity (GPUI against React)

React: `Toast.tsx` (`useToast().showToast`) and `AttentionBanners.tsx` (`showAttention`), both
Radix Toast. GPUI: `gpui/app/src/toast.rs` over `keitora_ui_model::toast`.

## The toast itself

| Feature | Status | Note |
|---|---|---|
| Two corners: notices bottom-right, attention top-right, 16 px in, 320 px wide (90 % cap) | done | |
| One toast per corner; a newer one replaces it and restarts the timer | done | |
| 5 s; 15 s with an action; 6 s for attention | done | tested on the test clock |
| Pause on hover (per corner) and while the window is inactive; resume with the time left | done | Radix also pauses while focus is inside the viewport: no keyboard focus here (see below) |
| Message, one action button (closes after running), × close | done | |
| Attention: semibold title over a muted body, both truncated; a body click jumps and closes | done | |
| Look: `bg2`, 8 px radius, kind border, soft shadow, 12 px text; gaps 12 / 8 px | done | |
| Kinds | **departure** | React draws every dispatcher toast urgent-red, confirmations too. GPUI: error = React's urgent look, success green, info accent. No warning kind (React has none) |
| De-duplication by key | done (beyond React) | a same-key push updates the shown card in place and restarts its timer; used by the board's queued line and attention |
| No motion (`animate-none`), so reduced motion needs nothing | done | |
| Above menus and dialogs (`--z-toast: 2500`) | done | deferred at priority 1000, above gpui-component's popups (100+) |
| Swipe right to dismiss; F8 to focus the viewport; Escape | gap | keymap and accessibility tasks |
| Screen-reader live region (Radix announces) | gap | accessibility task |
| Zero idle cost | done | one timer task per corner, armed for the deadline; an empty layer is a bare element |

## Surfaces routed through it

| Surface | React | GPUI now | Status |
|---|---|---|---|
| Rail lane actions, reveal, UI stubs (failure) | `String(e)` | error toast with the backend's message | done |
| Terminate (failure) | "Could not terminate {name}: {e}" | same | done |
| Daemon restart / restart-to-finish (failure) | "Could not restart daemon: …" / "Could not restart herdr: …" | same | done |
| Project removal | "Removed {key} from the registry." / `String(e)` | success / error toast | done |
| Reorder save (failure) | `String(err)` | error toast (the order rolls back) | done |
| Project switch from the rail | silent; failure toasts | same | done |
| Drive actions | "Took over N prompt(s) in X." / "No pending prompts to take over." / "Paused/Resumed {driver}'s drive of X." / "Released X." / error verbatim | same (`drive_action_toast`, ported with the TS expectations) | done |
| Board queued dispatch | toast "Queued #id — @wt busy" | info toast; the notice line is gone | done |
| Board dispatch / release (failure) | toast **and** inline error | same | done |
| Board claim and other `act` paths (failure) | inline error only | same | done |
| Pane paste refused (size) | toast | error toast; the banner strip is gone | done |
| Pane link that won't open | toast | error toast | done |
| Pane paste write failure | dropped silently | error toast "Paste failed: {e}" (`write_error` kept) | **departure** |
| Pane clipboard-image save failure | falls back to a text paste | error toast (GPUI takes the image path only when there is no text) | **departure** |
| Pane status overlays, reattached pill, live pill | inline | inline | done (unchanged) |
| Snapshot read failures, state-file saves | console | stderr | done (unchanged) |
| Settings, deps, updates, recovery, transfer, diagnostics toasts | toasts | — | later, with each surface |

## Attention

| Feature | Status | Note |
|---|---|---|
| Fires on none → some (`!before && now`); seed and project switch silent; late worktrees are a baseline | done | `AttentionWatch`; a change of kind is not news |
| Suppressed for the worktree on screen (`shouldSuppressNotification`, `isWorktreeFocused`) | done | ported with their 7 TS tests |
| Body: escalation, else the active task's title, else "needs attention"; title "Keitora — {wt}" | done | `escalationBody` ported with its 3 TS tests |
| Click: show a terminal view and select the worktree | done | React goes to Grid (not ported), GPUI to Focus; never switches project |
| In-app only on macOS when focused; OS notification elsewhere | **departure** | in-app on every platform until the app shell adds OS notifications |
| Acknowledgement, latch, dock badge | gap | rail-parity task (latch rules) and app shell (badge) |
| Seed race on a cold switch | done | the watch reads only batches that carried an attention read; tested by mutation |

## Screenshots (offscreen, 1200×760, `--toast-demo`)

Dark and light: an error plus an attention toast in the focus view, and an error with an action on
the board; a success toast (dark) and an info toast on the board (light). Inspected: corners, widths,
borders by kind, truncation and the action button match the React styling above.

## Performance

`pwsh scripts/gpui-perf.ps1 --runs 3` (no toast shows in any suite): **PASS**, 34 gated metrics,
0 regressed, 31 ok, 3 "improved" (board drag per move −29 %, dispatch menu −26 %, tag-filter key
−29 %). All startup, memory, live, idle, typing and smoke numbers sit within ±9 % of the
baselines. The board's gains may partly be the header losing its notice child, but they are
within this machine's known spread for those three metrics, so the baselines were not updated.
