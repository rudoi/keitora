# Stage 7: zero per-frame cost, pinned

**Goal:** `03-verification.md` Perf tests 1–5.
**Prerequisites:** stage 6.
**Implementation:** tests only (focus rig): idle frames, output batches, caching kept, drag
renders; the `ForceA11y` cost probe (printed, not gated).
**Validation:** the tests; the targeted perf suites if the harness starts quickly.
**Commit:** `test(gpui): pin accessibility's zero per-frame cost`
