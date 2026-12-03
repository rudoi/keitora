# 003: the harness drops `--live scratch` and documents the re-baseline

**Goal.** `gpui-perf` runs real panes only on an isolated keitora-herdr server, and its README holds
the live-run and re-baseline procedure (D3–D8, R1–R4).

**Prerequisites.** 002.

**Implementation.**
- `gpui/perf/src/suites.rs`: `Source::LiveScratch` and its arm, and the test update.
- `gpui/perf/src/cli.rs`: the parse arm with the removal message, the unknown-value message,
  `USAGE` and the tests.
- `gpui/perf/src/main.rs`: the banner.
- `gpui/perf/README.md`: replace the "Live suites (opt-in only)" section with "Live runs (opt-in,
  isolated servers only)". It covers:
  - the keitora-herdr suite;
  - the live smoke command;
  - why the stock number comes from the spike;
  - the preconditions (D10–D14, the snapshot script);
  - the R1–R4 table;
  - the comparison and the order.

  Keep it compact, and link to `plans/0118-gpui-isolated-perf/proposal.md` for the decisions.
- `gpui/FRICTION.md`: one new entry under the focus-view section, saying that `--terminals scratch`
  is gone and why, and that the live smoke is now `--smoke --terminals isolated-patched`.

**Validation.**
- Test first: the new `cli.rs` test asserts the `--live scratch` message.
- Run `cargo test -p keitora-gpui-perf -j 4` and `cargo clippy -p keitora-gpui-perf --all-targets
  -- -D warnings`.

**Commit.** `refactor(gpui-perf): run live typing only on an isolated keitora-herdr server`
