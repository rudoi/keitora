# 0124 — Notifications for attention in background projects

Branch `llm/andrew/keitora/0124-gpui-bg-notify`, off gpui-poc `b84d8b12`. Task #124, found by
the rail gaps work (#100).

## Goal

When a worktree in a project that isn't the active one newly needs the user (a prompt, or a
finished turn), notify them, as the Tauri app's `bg_notifier.rs` does. A click takes them to
it: the project switches and the worktree is selected.

## What exists

- **Tauri (`src-tauri/src/bg_notifier.rs`).**
  - It watches every project's `tasks.db` and the engine.
  - It steps a per-project, per-worktree latch with the `attention.ts` rules, and fires on a
    rising edge while the project isn't active. The first sighting seeds silently, and
    stale rows are skipped.
  - Its title is `Keitora — {key}/{worktree}`, and its body is the escalation, the task
    title or `needs attention`. It has no badge and no suppression.
  - A click switches project and selects the lane (`App.tsx`).
- **GPUI.**
  - `AttentionLatch` (`gpui/model/src/attention.rs`) holds the rules, seeding, baselines,
    stale handling and news.
  - The store derives attention for the active project only.
  - The store already holds every project's sessions and active tasks
    (`snap.overview`). It re-reads them in the same batch as the active sessions on
    `SessionsChanged`, `WorktreesChanged`, `TasksChanged` and project changes.
  - A notification click calls `rail.jump_to`, which acts only when the project is
    already active.

## Decisions

- **D1. The tracker lives in the store.**
  - It is `bg_latches: HashMap<registry key, AttentionLatch>`, fed from `snap.overview`.
  - Each project whose resolved name isn't the active one gets
    `update(Some(key), true, &entry.sessions, None)`. Twin keys of the active project are
    skipped.
  - Keys that leave the overview are dropped.
  - The pass runs only when the overview changed (an `overview_gen` bumped in `set`, like
    `sessions_gen`) or the active project did.
  - No backend change and no new event are needed.
- **D2. Handover between the two trackers.**
  - **Becoming active:** the project's background latch goes, and the active latch seeds
    silently once the project is ready, as `useAttention` does.
  - **Leaving active:** the active latch moves into `bg_latches` under the old key, keeping
    its states, latches and acknowledgements, so nothing fires again.
  - This deliberately departs from Tauri. There, a background pass after a switch re-fires
    everything still needing input (`background_pass_after_active_waiting_fires`),
    re-notifying what the user was already told about or looked at. Recorded in the parity
    notes.
- **D3. Background news says which project.**
  - `AttentionNews` gains `background: bool`.
  - Its title is `Keitora — {key}/{worktree}` (a new `background_notification_title`).
  - Its in-app toast is keyed `attention-{key}/{worktree}`, so it never replaces an active
    worktree's toast of the same name.
  - Its body is the escalation, else the overview entry's task title for the worktree,
    else `needs attention`.
  - The OS tag already carries the key.
  - Suppression (`should_suppress_notification`) compares worktree names, so it is skipped
    for background news, which is never on screen.
- **D4. Only where the OS shows it.**
  - Background news is delivered only when the shell posts OS notifications (`Route::Os`,
    or in-app on a focused Mac). With them off (mock runs and a root rail) it is dropped.
  - The store's background tracking is switched off entirely in that case
    (`set_background_tracking(false)`), so mock and perf runs compute nothing.
  - Otherwise the mock ticker, which finishes turns in every project, would flood the
    window with toasts.
- **D5. A click switches project.** `rail.jump_to(key, worktree)` routes through
  `select_lane` for any known project key. It switches through the existing pending path,
  lands the selection when ready, and shows Focus. An unknown key still only raises the
  window. This also closes the parity "Click" gap for active news clicked after switching
  away.
- **D6. The badge stays the active project's,** as in React. Background lanes keep showing
  Waiting from the raw state (parity). A background `Finished` lane kind is out of scope.
- **D7. A locked database is no change.** The overview returns an entry with no sessions
  when the project's DB can't be read. Feeding that would reset the latch and lose a
  transition across the gap. An entry with worktrees but no sessions is skipped, like
  Tauri leaving its latches untouched when its read fails.
- **D8. The real backend is plumbing only for now.**
  - Its rows are stale until a herdr server confirms them (#102), and stale rows never
    step a latch, as in Tauri. So nothing fires on real yet.
  - A test checks that a background project's hook-row change reaches `SessionsChanged`
    and the overview, so the tracker is fed once rows go live.

## Tests

- **Store (mock):**
  - A background busy→waiting and busy→idle each give news once.
  - The seed is silent.
  - Brokered then escalated fires; a driven idle doesn't; releasing a latched idle drive
    fires.
  - A stale row between waiting rows fires once.
  - Projects are isolated and pruned, and a returning worktree re-seeds.
  - The active project's twin key is skipped.
  - Switching away keeps state: a turn that finishes later fires, one already notified or
    seen doesn't.
  - Becoming active drops the background latch and seeds silently.
  - The badge ignores background projects.
  - With tracking off, there's no news.
  - A locked DB (no sessions) isn't a reset.
- **Model:** the background title and toast key.
- **App (mock, with OS notifications on):**
  - A background project posts `Keitora — {key}/{wt}` with its key in the tag.
  - A click switches project and selects the lane.
  - A same-named selected lane doesn't suppress it.
  - With OS notifications off, there's no toast.
  - A foreign tag still only raises the window.
- **Real:** the plumbing check (D8).

## Commits

1. `plan(gpui): propose background-project notifications`.
2. `feat(gpui-model): a background notification's title and toast key`.
3. `feat(gpui): track attention in background projects` (store: D1, D2, D4 flag, D6, D7).
4. `feat(gpui): notify and jump for background projects` (focus, notify, rail: D3, D4
   routing, D5).
5. `test(gpui-backend-real): background session changes reach the overview` (D8), and
   parity notes.

## Refine: binding revisions (fact-check + adversarial review)

Where these conflict with the decisions above, they win.

- **V1. One background latch per resolved name (replaces D1's keying).**
  - Twin registry keys share one task DB, so a latch per key would notify twice.
  - `bg_latches` is keyed by resolved name, as Tauri's are.
  - The news is labelled with one key: the twin the registry marks active, else the first
    in registry order.
  - Every key sharing the active project's resolved name is skipped, and latches already
    held under it are dropped.
- **V2. Tracking is off by default and seeds when it turns on.**
  - `set_background_tracking(true)` runs the pass at once over the current overview. Every
    latch's first look is a silent seed, so the next real transition fires.
  - `false` clears `bg_latches`.
  - `FocusShell::new` and `set_os_notifications` forward the shell's OS-notification
    setting.
  - A root rail never turns tracking on, and its `emit_attention` also drops any news marked
    background, as a second guard.
- **V3. The handover runs at the top of `rebuild`, before `derive_attention`.**
  - The store records the key the active latch was last updated with *while ready*.
  - When the active key moves away from it, that latch moves into `bg_latches` under its
    resolved name, before the reset it would otherwise get.
  - It isn't stepped again until the overview changes after the move, so a stale overview
    can't step it backwards.
  - Ported test: Tauri's `single_delayed_pass_fires_when_active_flips_mid_event`. The
    project is busy while active, a waiting row lands in the switch batch, and it fires.
    `background_pass_after_active_waiting_fires` is inverted: no re-fire after a switch.
- **V4. Becoming active keeps React's gap.** The background latch goes in the switch batch,
  and the active latch seeds silently when the project is ready. A turn that finishes during
  a cold switch isn't news (React has the same gap). Recorded in the parity notes.
- **V5. The commit split.** Commit 3 adds `AttentionNews.background` and the store tracking,
  with tracking still unwired (off). Commit 4 turns it on from the shell, routes the news
  and handles the click.
- **V6. No locked-DB skip (D7 dropped).** An empty session list resets the latch, and the
  next look seeds. A deleted or recreated DB would otherwise keep old latches and fire
  spurious "finished" turns. A transition across a locked-DB blip is lost instead: a missed
  notification, never a false one.
- **V7. Dormant until live rows.**
  - Mock runs keep OS notifications off, and real rows are stale. So in every configuration
    that runs today, background tracking is off or sees nothing. Only the tests run it.
  - **Recorded as a dependency of #102:** once sessions get live views, the overview must
    carry them too, or background latches keep seeing stale rows.
  - The existing `a_project_s_first_hook_row_tells_sessions_changed` already covers D8's
    plumbing, so no new real test is added.
- **V8. Click details.**
  - The known-key check comes first: an unknown key only raises the window, with no pending
    switch and no failure toast.
  - A key that is the active project but not ready yet is selected in place (parked) without
    calling `set_active_project` again.
  - A Missing worktree lands on the project in Focus, as a rail click would.
  - The comment at `rail.rs` `jump_to` and its test change to the new behaviour.
- **V9. The active toast keeps `attention-{worktree}`.** After a switch, a background toast
  and an active toast for the same worktree can both show once. This is rare, and changing
  the active key would churn the toast tests, so it's left as is.
