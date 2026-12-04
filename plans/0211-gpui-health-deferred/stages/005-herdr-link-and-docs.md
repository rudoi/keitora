# 005: herdr_link and docs

## Goal
`herdr_link` fires from the link state #224 publishes. The docs say which health checks run where. Needs #224.

## Implementation (proposal: scope 5–6, A2, A3, A3b, A5, Q4)
- **Link facts.** `StatusLink::link_facts() -> Option<LinkFacts>` (A2):
  - the link and `since_ms` that `pass` last set, and `last_snapshot_ms` from the last successful `agents()` read;
  - `None` unless the lease is Owned and the target is `RealProjects` (A3), so a sandbox's `Unavailable` and a standby
    never raise it.

  Use #224's own getter if it has one.
- **Monitor feed.** `tick` takes `link: Option<LinkFacts>`. `Poller::run_once` upgrades its `status` link and passes
  `link_facts()`; it is read before this tick's status pass, so it lags at most one poll. `gather` sets `HealthInputs.link`
  (today `None`, `be/health.rs:383`).
- **Docs:**
  - `be/health.rs`'s module docs (`:13-18`): what now runs, and where (the proposal's by-home table);
  - `gpui/packaging/README.md`: a short health section naming the checks that need the installed Keitora on real projects;
  - `plans/0178-gpui-health.md`: mark the deferred rows as done by #211, except the watcher checks.

## Tests
- `Down` for 15 s warns, for 120 s errors (core's message, "herdr unavailable for … (down); status is stale (last snapshot
  … ago)"), and an `Up` read clears it at once.
- `Down` silences the view checks (stage 004's fixtures with the link down).
- A sandbox `StatusLink` and a standby give `None`: no finding after any wait.
- A pass with no read keeps the last link and `since` (Q4 default).
- Wording: every newly enabled finding equals core's text for the same inputs (`be/wording_tests.rs` style).
