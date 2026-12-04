# 0224 — GPUI: publish session views to status.db on real projects (draft, before #223 lands)

## Goal

On real projects, the installed Keitora's own build (main identity) publishes `sessions` rows,
the herdr link and `last_snapshot_at` in the user's `status.db`, as the desktop app does. Then
`keitora status`, `gate`, `task watch` and `wait` read its engine view (Fresh) instead of the
hook rows.

It lands with or after turn recording (#223). A Fresh view with an agent and a `delivery_id`
makes `wait` skip the hook reply and wait for `drive_turns`.

## Builds on

- **#195:** `StatusLink` (lease, generation, `pass` returns early unless `Owned`), and
  `Home::status_target` (`RealProjects` only in the installed build).
- **#223** (ren):
  - the core `status::{model, derive, turns}` and `herdr::agents`;
  - `SessionHost::agents()`;
  - the per-pass hook evidence through `ReadStores`;
  - the turn engine in the poll pass, which keeps `Vec<(SessionKey, View)>` per pass;
  - deliveries stamped with the preview's server (R1).

## Design

1. **One snapshot per lease-holding pass, for every hosted lane, not only driven ones.**
   - #223 calls `agents()` only when a hosted lane is driven (R5). The views need it on every
     pass that holds the lease: one `agent list` on the preview's own server per 2.5 s pass,
     already bounded.
   - Every hosted lane is derived, with `obs = None` when its pane runs no agent (R2's lane
     mapping by `HostPane` pane id). The engine keeps `KeyMemory` per key across passes, as the
     desktop engine does, and the views come from that same derive. No second derivation.
   - #223's engine and this task share one `derive` per key per pass. The turn step consumes the
     `Derived`, and the views publish `View::to_status`.
2. **Rows for every configured worktree of every real project.**
   - **A hosted lane:** its view (`to_status`).
   - **A configured worktree with no lane** (not on disk, no `keitora.toml`, or added since
     start-up): a row with `stale = 1`. The CLI reads that as NotReady for that worktree alone
     (`ProjectStatus::engine_read`), so the gate, `task watch` and `wait` use its hook rows, as
     today.
   - This keeps an agent the preview can't see from reading as `offline`. That was the review's
     hole: with no row, Fresh means `offline`, which ends a brokered wait with "driver offline".
   - **A lane whose open delivery the engine doesn't judge** (a synthetic or foreign baseline,
     #223 R1): `stale = 1` while that delivery is open, so `wait` keeps the hook reply for it
     rather than waiting on turns nobody records.
3. **The link and the snapshot.**
   - **After a successful `agents()`:** `set_link(Up)`, then `set_last_snapshot(now)`, then
     `publish(rows)`, in that order, so a reader never sees Fresh with old rows.
   - **When the server is down or unreachable** (the read fails): `set_link(Down)`, every row
     `stale`, and the snapshot kept. The file reads NotReady, as the desktop app's does when
     herdr is down.
   - **When the lease isn't held:** nothing (#195's early return).
4. **Generations.** A lease taken back (a new #195 generation) clears the views' `KeyMemory`,
   like the turn memory. The publisher's takeover already rewrites the rows it holds. The
   server's own generation (`DeriveInput.generation`) resets settling, as in the desktop app.
5. **Where it lives.** In `StatusLink::pass`, or a sibling called from the same point in
   `run_once`, after #223's turn step, so one pass yields turns and then views. The link takes
   the engine's last `Vec<(SessionKey, View)>` plus the configured worktrees. It doesn't call
   herdr itself.

## Not changed

- **The sandbox link** keeps reading NotReady: no views, and turns stay hook-only there (#223's
  scope).
- **#211's checks.**

## Tests (first)

- **backend-real, FakeHost with scripted agent lists**, on the live-shaped rig with a temp
  `status.db` and the main build's target:
  - a lane with an idle agent publishes a Fresh `idle`/`present` row, and `StatusReader` reads
    `Fresh`;
  - a working agent reads `busy`, and a settled idle reads `settled`;
  - a configured worktree with no lane publishes `stale`, and `engine_read` says NotReady for
    it, Fresh for the others;
  - a lane with a synthetic or foreign delivery open publishes `stale` until it closes;
  - the server down (`agents()` fails) means link `down`, all rows stale, and NotReady;
  - standby or a lost lease publishes nothing; a lease taken back rewrites the rows and
    clears memory;
  - the order: a reader between `set_link` and `publish` never sees Fresh with the old rows.
- **The CLI over the published file:**
  - `gate`'s engine view for a present agent;
  - a worktree with no lane falls back to hooks, so a brokered wait on it isn't ended
    "offline";
  - `task watch`'s `fresh_sessions`;
  - `wait` on a delivery the engine records finishes on the recorded turn.
- **Validation:** gated clippy (the workspace and the gpui feature sets), both cross-checks,
  the touched crates' tests, and the full suite once at land prep.

## Open points (for ren / refine)

- Can #223's engine expose the per-pass `Derived` for every hosted lane (not only driven
  ones)? Or should the views task widen the derive loop, with turn stepping still only for
  driven keys?
- Where should "this lane has an open, unjudged delivery" come from? #223's evidence read has
  the drive rows and the baseline's `server` stamp. A small accessor on the engine would do.
- Does #223's main-identity test path (its open point) give a test-only way to own the lease?
  This task's tests need the same.

## Answers from #223 (ren)

1. Every lease-holding pass: one `agents()` call, and every hosted lane derived (`obs = None`
   without an agent), with `KeyMemory` kept across passes. The output is
   `TurnEngine::views() -> Vec<(SessionKey, View)>`, plus the pass's `at_ms` and the server
   generation. The "skip `agents()` when nothing is driven" optimisation is dropped.
2. `TurnEngine::unjudged(&SessionKey) -> bool`: an open delivery whose baseline doesn't name
   this server.
3. Tests use `status_target_as(true)` and a temp-file publisher.

## For #211 (stella-02), folded into the design

- **A2.** `StatusLink` keeps the link state it last published, and exposes it as
  `link_facts() -> Option<LinkFacts>` (state, since, last snapshot).
- **A3.** `link_facts()` answers `None` unless the lease is Owned, so a sandbox's `Unavailable`
  link never fires `herdr_link`.
- **A3b.** The engine says whether its last `agents()` read succeeded:
  `TurnEngine::last_read() -> Option<Result<at_ms, String>>`. #224 adds it, unless #223 lands
  one first.
- **A4.** One stale rule, `status::row_stale(view, unjudged, has_lane) -> bool`, used by the
  link's rows and by the health monitor, so the badge and `keitora status` agree. A parity
  test pins it.
- **A5.** A failed read means every row stale and the link `Down`: the view checks go quiet
  and `herdr_link` speaks.

## From #223's quality pass (ren)

- `TurnEngine::last_read() -> Option<Result<i64, String>>` (`pub(crate)`) is in #223 itself,
  so #224 doesn't add it. `key_health()` sits beside it.
- A foreign delivery (a baseline naming another server, or none) stays tracked and is judged
  by the Stop hook alone. `unjudged(key)` is true while one is open on the lane (same
  meaning).

## Implementation against #223 (landed, ef7e04e1)

- **`poll.rs`** passes the turn engine to the status pass in the same tick:
  `link.pass(state, now, engine.as_deref())`. The engine runs just before it, under the same
  lease.
- **`StatusLink::pass(state, now_ms, engine: Option<&TurnEngine>)`:** after presence, with the
  lease Owned and an engine (a real-projects home of the installed build):
  - `engine.last_read()`:
    - `None` (no pass yet): nothing more, and the file stays NotReady.
    - `Some(Ok(at))`: rows from `engine.views()`, then `set_link(Up, at)` and
      `set_last_snapshot(at)`, in that order. A reader between the two sees NotReady, never
      Fresh with the old rows.
    - `Some(Err(_))`: `set_link(Down, now)` first, then every row stale.
  - **The rows:** one per configured worktree of every real project (`configs_by_key`,
    `worktrees()`), keyed `SessionKey { project: <project name>, worktree }` as the engine's.
    - A hosted lane's `View::to_status`, with `stale = row_stale(view.stale,
      engine.unjudged(key), true)`.
    - A worktree with no view: a placeholder row (`state "offline"`, `agent "absent"`,
      `stale = true`). The CLI reads it NotReady and uses the hook rows.
- **`status::row_stale(view_stale, unjudged, has_lane) -> bool`:** `!has_lane || view_stale ||
  unjudged`. It's `pub(crate)` for #211's monitor, with a parity test.
- **`StatusLink::link_facts() -> Option<LinkFacts>`:** `{ link, since_ms, last_snapshot_at }`,
  the last link it published, and `None` unless the lease is Owned (#211's A2/A3).
- **The sandbox's link is unchanged:** it has no engine, so presence only, NotReady.

## Refine (adversarial review), these replace the sections above where they differ

- **R1. A stale row never overwrites the hook state** (`keitora_tasks::overlay_sessions`).
  It used to copy `state` and `agent` from any view, so a stale view cleared the task, pid
  and brokered flags in `task watch` and `drives`. Now a stale view keeps the hook row's
  fields and only marks it stale. The desktop app benefits too: its rows go stale on a
  takeover. Tested in keitora-tasks.
- **R2. An old read is a failed read.** `last_read` stays `Some(Ok(old))` when a pass
  returns early or panics. So `StatusLink::pass` treats a read older than `STALE_READ_MS`
  (10 s, four passes) as a failure: link `Down`, every row stale.
- **R3. A takeover never replays old rows.** While the lease isn't held, the link empties the
  publisher's rows, sets the link `Starting` and forgets the snapshot
  (`StatusPublisher::forget_snapshot`). Taking the lease back then writes nothing Fresh
  until a new pass.
- **R4. `wait` reports a stall on a NotReady lane** (`keitora-cli` `stall`). With the link up
  but the lane's view stale, it uses the hook branch ("no hook activity"), not the snapshot
  age, which refreshes every pass. Tested in keitora-cli.
- **R5. The link is set only when it changes**, at that moment: `StatusLink` keeps the link it
  last set, and `link_facts().since_ms` is when it changed. The order is the implementation
  section's: rows, then link, then snapshot.
- **R6. Keys.** The rows are the union of the engine's views and every configured worktree.
  Projects whose name two registered projects share are skipped (`resolve_unique`), as the
  engine skips them.
- **R7. A lane with no evidence reads stale.** `TurnEngine` notes keys whose project's
  evidence couldn't be read on the pass (`evidence_missing(key)`). `row_stale` takes it, so
  `wait` keeps the hook reply rather than waiting on turns nobody records.
- **R8. On shutdown the link's session rows go too** (`publish(vec![])` before `release`), as
  its doc says.
- **R9. Tests.**
  - `FakeHost` gains a switch that fails `agents()`.
  - `StatusLink` gains a test-only `beat()`.
  - The new tests pass the real `StatusLink` as the engine's lease.
  - CLI-side tests live in keitora-tasks and keitora-cli, so they run on every OS.
- **Accepted behaviour change:** once rows read Fresh, a hosted lane with no agent in its pane
  reads `offline`, even if an agent runs on that worktree in another terminal. The gate then
  doesn't broker there. That's the desktop app's behaviour too.

## Quality pass (`/code-review high` and `/simplify`)

Fixed:
- **A stopped pass never leaves old views fresh** (code review: an early return on an
  unreadable registry; a lease lost and taken back inside one heartbeat).
  - The publisher can age its snapshot (`StatusPublisher::set_snapshot_ttl`). At each beat,
    and at a takeover, an `up` link whose snapshot is older than the TTL is written `down`.
  - The installed build's real-projects link sets it to `STALE_READ_MS`. The standby step
    (forgetting the views and snapshot, the `Starting` link) is gone with it (altitude), and so
    is `forget_snapshot`.
- **A name two registered projects share no longer reads `offline`** (code review). Every
  configured worktree gets a row, stale where the app has no view, so the CLI reads its hook
  rows.
- **A stale view with no hook row shows its own offline state**, not a blank one (code review,
  `overlay_sessions`).
- **The unseen rows keep a fixed `last_change_at`** (the link's start), so they're written
  once, not every pass (code review, efficiency).
- **One read of the engine per pass** (`TurnEngine::published`: views, unjudged and the last
  read under one lock), and `unjudged` now covers a project with no evidence. That folds in
  `evidence_missing` (altitude, efficiency).
- **The configs are resolved once per pass**, and the quadratic shared-name check is gone
  (efficiency).
- **The link state isn't mirrored.** `link_facts()` reads the publisher's
  (`StatusPublisher::link_state`), and the publisher's `set_link` treats only a change of
  link as news (simplify, reuse).
- **`SessionKey` orders**, so the rows come from a `BTreeSet` with no hand-written sort
  (reuse).
- **Small fixes:** `hook_stall` takes its reason from the caller; `row_stale`'s wrong
  `allow(dead_code)` and a misplaced doc comment are fixed (simplify).

Noted, not changed:
- **`row_stale` keeps its `has_lane` input.** The health checks (#211) call it for worktrees
  with no lane.
- **The unseen row is built by hand**, not through a core `View::offline`: it's one
  constructor, beside the only writer that needs it.
- **No separate `EngineRead` variant for "the hooks decide"** (altitude). It would touch every
  CLI reader of `EngineRead`, which is wider than this change.

## Land prep (on gpui-poc 804df451)

Rebased cleanly. Green: fmt, workspace clippy, keitora-gpui clippy (`perf,screenshot`), keitora-gpui
clippy (`main-identity`), and the full workspace tests (53 suites). The macOS and Linux
cross-checks failed first on the status link's Windows-test-only helpers (`LinkFacts`,
`link_facts`, `link_named`, `beat`). Those are now gated or allowed off Windows, and both are green.
