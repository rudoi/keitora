# 0200 — GPUI drive swap: confirm in the app, then a transfer

## Problem

`keitora swap @wt --to codex` files a drive request. The desktop app serves it in five steps. It
holds the row as `pending_confirm` and shows the human its transfer dialog. On OK it runs its
transfer, and it resolves the row with the transfer's outcome. The preview refuses every swap with
`NO_SWAP` ("it can't ask you to confirm a swap"), so a driver on the preview can't move a lane
between Claude and Codex.

## Design

Sandbox only. On real projects a swap stays refused, as transfers on live data are: the
transfer flow refuses off a sandbox.

### Contract (`gpui/backend`, `gpui/model`)

- **`keitora_ui_model::drive::DriveSwapAsk { request_id, project, worktree, driver, to: CliKind }`.**
  `project` is the resolved name the rail and the transfer calls use.
- **`keitora_ui_model::drive::SwapReport { Accepted, Applied(String), Refused(String) }`:** the
  desktop app's `DriveReport`.
- **`Event::DriveSwap(DriveSwapAsk)`:** the backend asks the app to confirm.
- **`Backend::drive_swap_report(project, request_id, report) -> BackendFuture<()>`:** the app's
  answer and, later, the transfer's outcome. It errors with `Unavailable` when nothing waits for
  that request: it timed out, or it was already answered. The mock records it and answers that
  nothing waits unless a test armed a waiter.

### Real backend (`flows/drive_serve.rs`, `flows/drive.rs`, `real.rs`)

- **`pre`:**
  - A parseable swap whose lane passes `common` and whose target is a transfer (Claude ↔ Codex,
    from a different agent) becomes `Pre::Swap(to)`.
  - It waits `SLOT_REASON` while the lane's slot is held.
  - Anything else is decided at claim time and refused, as now.
- **`decide` (swap):** the refusals are the desktop app's own texts.
  - "@wt is already on X".
  - "swap can't carry context from A to B; use reset --to B instead" (Antigravity on either side).
  - `NO_SWAP` stays as the live refusal.
- **`start_swap`** runs on the serve thread once the row is claimed:
  1. Take the lane's slot. If it is held, the row is deferred with `SLOT_REASON`.
  2. Register a waiter in `DriveRuntime.swaps`, keyed `(resolved, request_id)`: an mpsc sender.
  3. `drive_request_await_confirm` moves the row to `pending_confirm`. If that fails: release, and
     refuse "the request is no longer running".
  4. Send `Event::DriveSwap`.
  5. Spawn a named thread holding only a `Weak<State>`, then return `None`: the outcome comes
     later, as a relaunch's does.
- **The waiter thread** waits in one-second slices while the backend lives:
  - **Confirm phase, `SWAP_CONFIRM_TIMEOUT` (300 s):**
    - `Refused(m)` resolves refused `m`. `Applied(m)` resolves applied, as the desktop app
      accepts an early outcome.
    - `Accepted` is followed by `drive_request_resume` (back to `running`).
    - A timeout refuses "swap was not confirmed in Keitora Preview within 5 minutes".
  - **Run phase, `SWAP_RUN_TIMEOUT` (420 s):**
    - `Applied(m)` clears `awaiting_turn` and resolves applied with
      `{"provider": "<config key>"}`.
    - `Refused(m)` refuses `m`.
    - A second `Accepted` refuses "the swap was confirmed twice".
    - A timeout refuses "the transfer did not finish within 7 minutes; check @wt's pane".
  - **Either way:** it removes its waiter and releases the slot. If the backend goes away, it
    stops, and the row is left to the store's expiry: `DRIVE_CONFIRM_MAX_AGE_SECS` for
    `pending_confirm`, and the next run's leftover sweep for `running`.
- **`RealBackend::drive_swap_report`** looks up the waiter and sends the report, or answers
  `Unavailable("the swap is no longer waiting for Keitora Preview")`.

### App (`pane_overlay_store.rs`, `dialog`)

- **`Event::DriveSwap(ask)`:**
  - If a transfer for that key is already in the map, refuse "a transfer or switch is in progress
    for @wt".
  - If no window has a dialog host, refuse "the preview has no window to confirm a swap in".
    `dialog::Host::any(cx)` returns the first window's host.
  - Otherwise open the confirm (`drive_swap_confirm(ask)`):
    - title "Transfer @wt to Codex?" / "… to Claude?";
    - body "{driver} asked to transfer {wt} in {project} to {Cli}.", then the direction's warning;
    - To Codex: the conversation moves into a new Codex session and can't be undone.
    - To Claude: Claude starts with a summary, and details can be lost.
    - Danger tone. Label "Transfer to Codex" / "Transfer to Claude".
- **Cancel:** report `Refused("swap cancelled in Keitora Preview")`.
- **Confirm:**
  - Report `Accepted` and await it. An error, such as an expired request, shows the toast "That
    swap request expired before you confirmed it" and starts nothing.
  - Otherwise `begin(project, wt, to, Transfer)` and record `drive_swaps[key] = (project, id)`.
- **`TransferEffect::Report { project, worktree, ok, message }`:**
  - If its key is a recorded drive swap, take it and report `Applied(message)` or
    `Refused(message)`.
  - The app's own transfers record nothing and report nothing.

## Tests (first)

- **Model:** none new (types only).
- **Backend real (`flows/tests.rs`, sandbox rig):**
  - A swap row goes to `pending_confirm`, and `Event::DriveSwap` carries its fields.
  - `Accepted` then `Applied("…")` resolves applied, with the provider result, and clears
    `awaiting_turn`.
  - `Refused` (a cancel) resolves refused with the text.
  - A report for an unknown or answered request errors.
  - A second `Accepted` refuses.
  - While a swap holds the lane, a reset waits with `SLOT_REASON`.
  - "already on" and the Antigravity refusals.
  - The timeouts are configurable on `DriveRuntime` (test-short) and refuse with their texts.
  - Live still refuses (the existing test).
- **Existing tests pinning `NO_SWAP` on a sandbox** (`flows/tests.rs`, `sessions/tests.rs`) move to
  the new behaviour.
- **App (`pane_overlay_store` tests with the mock):**
  - An `Event::DriveSwap` opens the confirm.
  - Cancel reports `Refused`.
  - Confirm reports `Accepted`, then begins the transfer. Its `Report` effect reports `Applied`.
  - A failed `Accepted` (expired) shows the toast and begins nothing.
  - A swap for a key already transferring is refused without a dialog.
  - The app's own transfers report nothing.
- **Contract:** `drive_swap_report` with nothing waiting errors `Unavailable` on both backends
  (a `backend_contract!` entry).

## Out of scope

- Swaps on real projects.
- A transcript preview in the confirm. The GPUI transfer has no preview call, so the dialog states
  what happens instead.
- The CLI side (unchanged: it already files swaps and waits on the row).

## Refine

The fact-check (sonnet) found the plan's claims true:
- `Host::any` and `DriveRuntime.swaps` are new.
- The sandbox `NO_SWAP` is pinned by `flows/tests.rs` (`decide("swap")`) and `sessions/tests.rs`
  (`a_swap_is_refused_with_its_reason`).
- `store.rs::route_event` is the one exhaustive `Event` match.
- The leftover sweep refuses both `running` and `pending_confirm` rows.

The adversarial review (opus) bound these revisions, which replace the design above where they
disagree:

- **R1. The swap never adopts the user's own transfer.**
  - `PaneOverlayStore::begin` returns whether it started. `drive_swaps` records only a started
    transfer; otherwise the app reports `Refused("a transfer or switch is in progress for @wt")`.
  - The backend also refuses an `Accepted` while `state.transfers` shows the lane transferring,
    which covers the rail's store-less path. The answer errors with that text, so the app starts
    nothing, and the row is refused with it.
- **R2. No confirmer, no wait.**
  - The store announces itself with `Backend::drive_swaps_confirmed_here()`, called right after it
    subscribes. The real backend keeps a flag; the mock records it.
  - Until it is set (a rail-only window, or before the store exists), a swap is refused at once:
    "the preview can't confirm a swap in this window".
- **R3. Cleanup survives a panic.** A `SwapGuard` owns the slot, the waiter entry and the row.
  - On drop without an outcome (a panic in the thread, or a failed spawn), it resolves the row
    with `SERVE_BUG`.
  - It always releases the slot and removes the waiter.
- **R4. Stop answers the driver.** The waiter checks `is_live()` as well as `Weak::upgrade`. On
  stop it resolves the row with `LEFTOVER` straight away.
- **R5. A report at the deadline is honoured or refused, never both.**
  - At a deadline the waiter removes its entry under the lock first, then drains with
    `try_recv`, and honours anything already queued.
  - `drive_swap_report` sends under the same lock, so a report after removal errors and the app
    starts nothing.
- **R6. A busy lane refuses a swap**, as the desktop app does: "another reset, swap or wake is in
  progress for @wt". A queued swap never sits behind a 12-minute one. A `reset` / `wake` behind a
  swap keeps the preview's `SLOT_REASON` wait.
- **R7. Timeouts are fields.** `DriveRuntime` carries the confirm and run timeouts, which tests set
  to milliseconds. The waiter uses `recv_timeout(min(slice, remaining))`.
- **R8. The confirm opens in the active window's dialog host when it has one**, else any window's.
- **R9. `drive_swaps` can't leak.** An entry is dropped when its report errors (logged, no toast)
  and when the transfer's `Report` arrives.
- **Tests added for the revisions:**
  - a report at the deadline;
  - a panicking waiter frees the slot and refuses the row;
  - no confirmer refuses at once;
  - a confirm while transferring reports `Refused` and records nothing;
  - a user cancel reports `Refused` with the transfer's text;
  - a failed `begin` reports `Refused`;
  - `Accepted` while the backend sees a transfer errors and refuses.

## Quality pass

- **`/code-review high`:** seven findings.
  - Fixed:
    - **Resume before OK:** a first `Accepted` now moves the row back to `running` under the
      reports' lock, before the app hears OK. If the row left `pending_confirm` meanwhile
      (expired, or resolved elsewhere), it errors and the app starts nothing. A test covers this.
    - **Ask after spawn:** the ask is sent from the waiter thread, so a failed spawn shows the
      human nothing.
    - **Sandbox refusal text:** a sandbox swap that reaches `decide` is refused as a bug, not with
      the real-projects text.
    - **Fallback window:** the confirm falls back to the oldest window, not an arbitrary one.
    - **Doc comment:** `forget`'s doc comment is back on it.
  - Kept:
    - **A busy lane refuses a swap,** as R6 chose (the desktop app's behaviour). The review read
      the plan's original wait.
  - Left:
    - **A stale confirm:** a confirm still open after its request stopped waiting ends in the
      "expired" toast. Closing it from the backend needs a new event.
- **`/simplify`:**
  - Fixed:
    - `swap_refusal` uses keitora-core's `is_transfer_pair` (the desktop app's rule);
    - one `keitora_ui_model::drive::swap_in_progress` text for both crates;
    - the waiter and the guard drop the fields they duplicated;
    - `decide`'s refusal is flat;
    - one `log_swap_report` and one `refuse_swap` in the app;
    - one `wait_row` test helper.
  - Skipped:
    - an RAII slot guard shared with relaunches (`DriveRuntime::start`);
    - carrying the drive request on `TransferEntry` instead of the `drive_swaps` side map (a
      model change);
    - folding `Claimed` into `Pre` (it would add an unreachable arm);
    - the test-only timeouts lock;
    - one store open per swap;
    - a `CliKind` conversion impl.

## Validation

Every step ran after a minute clear of UBT, cl.exe and link.exe.

- **Land-prep full suite (on 7dabe200):**
  - every commit builds; fmt and three clippy runs are clean;
  - clippy on the main-identity build is clean;
  - the bins with perf and screenshot pass, and so does `yarn test`;
  - the gated real-server smokes pass on the `ff4c425` sidecar.
  - **`cargo test --workspace`:** green except one load-timed live-projects test that this change doesn't touch, `a_leftover_this_preview_claimed_is_refused_at_its_next_start`. It passed 3/3 alone.
  - **Cross-checks:** the macOS and Linux checks failed on the swap tests' Windows-only `drain` helper, since ungated, and on trunk's own `settle_background_reads`, which trunk then fixed.
- **Re-check after rebasing onto 81c4bdeb:**
  - every commit builds; fmt and clippy are clean, the main-identity clippy too;
  - the model, backend, real backend and app tests pass;
  - the macOS and Linux cross-checks with clippy pass.
- **Wording:** the new user-facing texts name the app through `brand::pick` / `APP_NAME`, after the wording pass landed on trunk.
