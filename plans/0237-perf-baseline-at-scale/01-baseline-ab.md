# 01 — Old-vs-new A/B and re-baseline

## Purpose

Tell real drift apart from load noise (the A/B, run first, before any code stage), then, after all
code stages have landed, record fresh per-machine baselines for every default suite, including
`grid-live-large`, which has none, and re-record `focus-typing-isolated-patched`.

## Context it depends on

- Source proposal: [../0237-perf-baseline-at-scale.md](../0237-perf-baseline-at-scale.md) (section "1. Old-vs-new A/B, then re-baseline").
- Index and global decisions: [00-index.md](00-index.md).
- Platform and script rules (`perf.ps1`, fingerprint handling): [06-platform-and-scripts.md](06-platform-and-scripts.md).
- Scale-home seeding rule for `--update-baselines` with `--live scale-home`: [03-scale-home.md](03-scale-home.md).
- Results deliverable that receives the A/B conclusions: [07-improvement-map-and-results.md](07-improvement-map-and-results.md).

## Design

The first mock run on `main` (2026-12-03, on a busy machine with roughly half its CPU in use)
failed 21 of 48 gated metrics against `baselines.json`, mostly by 20-60%. The baselines were
recorded ~800 commits earlier, so drift and load noise can't be told apart from that run alone.
The committed baseline file mixes six recording commits from before the GPUI cutover, two
`-dirty`; `grid-live-large` has no baseline at all (verified: it is in `suites.rs` but not in
`tools/keitora-perf/baselines.json`).

### The old build (verified facts about `bb182562`)

- It is not an ancestor of public `main` (public history is squashed) but the object is present
  in the local clone (`git show bb182562:<path>` works). Dated 2026-11-29.
- Its runner is the package `keitora-gpui-perf` (`gpui/perf`, binary `gpui-perf`); its app is
  the package `keitora-gpui` (binary `keitora-gpui`, built with feature `keitora-gpui/perf`).
  Its own script, `scripts/gpui-perf.ps1`, builds both with
  `cargo build --release -j 4 -p keitora-gpui -p keitora-gpui-perf --features keitora-gpui/perf`
  and then runs `target/release/gpui-perf.exe`. The runner insists on running from the old repo
  root (it checks `gpui/perf/Cargo.toml`) and defaults `--app` to `target/release/keitora-gpui`.
- It builds with cargo alone: `-p` limits the build to those two packages and their `gpui/*`
  path dependencies, none of which depends on tauri or node (checked in every `gpui/*`
  `Cargo.toml`); `src-tauri` is a workspace member but is not built. Same `rust-toolchain.toml`
  (1.96.1) as HEAD, and the patched GPUI is vendored in-tree (`gpui/vendor/gpui-pre-windows`),
  so no patch step. The first build still needs the cargo registry (network or cache).
- Its CLI has every flag the driver needs, with the same meaning as HEAD's `keitora-perf`:
  `--runs` (1-20), `--warmup` (0-5), `--only`, `--out`, `--no-confirm`, `--app`, `--baselines`,
  `--list`, `--update-baselines`, `--threshold`, `--timeout`. It writes the same
  `<out>/summary.json` (fields `metrics[]` with `suite`, `metric`, `unit`, `median`, `runs[]`),
  and the app flags differ only in spelling (`--startup-perf` vs `perf startup`), which the
  runners hide.
- Both runners compare against `--baselines`. With a file containing `{"suites": {}}` (no
  `machine`) every metric is verdict `new`, there is no machine check, and the exit code is 0.
  The driver uses that, so neither runner's real baselines file can affect or be touched by an
  A/B run.

### Suite and metric mapping, old to new

Suite names and metric paths are unchanged between the eras for every default (mock) suite, so
the mapping is identity. The driver compares the intersection of (suite, metric) pairs found in
both outputs.

| Old suite (`bb182562`) | New suite (HEAD) | Metric paths |
|---|---|---|
| `rail-startup-normal`, `rail-startup-large`, `focus-startup-large` | same | same (3 each) |
| `rail-live-large`, `focus-live-large` | same | same (6 each) |
| `rail-idle-reduced`, `rail-idle-pulsing` | same | same |
| `all-surfaces`, `board`, `rail-drag`, `focus-typing-mock`, `focus-smoke-mock` | same | same |

Dropped from the comparison (present on one side only):

- New only: `diff` (11 metrics) and `grid-live-large` (6 metrics). No old counterpart; they get
  baselines from the re-baseline without an A/B.
- Old only, opt-in: `focus-typing-scratch` (`--live scratch`, removed at HEAD). Neither era's
  opt-in live suite (`focus-typing-isolated-patched`) runs in the A/B: it needs a herdr server.
- Semantic change, not a rename: `live.group_renders_per_s` is gated lower-is-better in the old
  runner and steady in the new one for `rail-live-large` and `focus-live-large`. The driver
  compares the raw medians as for any metric; the gate rule is irrelevant here.

### The driver: `scripts/perf-ab.ps1`

PowerShell 7 (pwsh), repo root as working directory (refuses otherwise: no
`tools/keitora-perf/Cargo.toml`). The A/B is only run on the Windows dev machine (the old build
is the Windows-era GPUI app); the script still resolves the binary suffix with `$IsWindows`
instead of hard-coding `.exe`, per [06-platform-and-scripts.md](06-platform-and-scripts.md).
Parameters:

| Parameter | Default | Meaning |
|---|---|---|
| `-OldRoot <dir>` | none, required | where the scratch worktree is created; must not exist; use a path on a drive with room (the old build is a full cargo `target/`; the script refuses under 30 GB free, a chosen threshold) |
| `-OldRev <rev>` | `bb182562` | commit to check out |
| `-Rounds <n>` | `10` | counted alternating pairs |
| `-Out <dir>` | `target/perf-ab` | raw outputs; must not exist or be empty (git-ignored via `/target`) |
| `-Keep` | off | keep the scratch worktree afterwards |
| `-AggregateOnly` | off | skip steps 1-6, just rebuild `ab.json`/`ab.md` from the `pair-*` folders already in `-Out` |

Steps, in order; any failure stops the script with the failing command and its log path:

1. Preflight: refuse if a `keitora-harness` or `keitora-gpui` process is running (a running
   real `keitora-app` is fine); `git rev-parse --verify <OldRev>^{commit}`; `-OldRoot` absent;
   free-space check above.
2. Create the old checkout: `git worktree add --detach <OldRoot> <OldRev>`. Cleanup runs in a
   `finally` block, so it happens on failure and Ctrl-C too (unless `-Keep`):
   `git worktree remove --force <OldRoot>` then `git worktree prune`. The old build's `target/`
   is `<OldRoot>/target`, never the main checkout's; never set `CARGO_TARGET_DIR`. Removal
   deletes it, so a re-run rebuilds (accepted).
3. Build old, run in `<OldRoot>`: the cargo line above with `-j 4` dropped (default jobs).
   A build failure of the old build: make **one** fix attempt (a missing registry entry, a stale
   lock, a toolchain pin; never a source change to the old tree beyond what makes it build), then,
   if it still fails, stop the A/B, skip to the re-baseline (which does not depend on it), and
   record the failed A/B and the reason in `results.md` ("A/B verdicts" section). There is no
   partial fallback, because one build gives every suite.
4. Build new, run in the repo root:
   `cargo build --release -p keitora-harness -p keitora-perf --features keitora-harness/perf`
   (the line in `scripts/perf.ps1`, without `-j 4`). "New" is **main as checked out before any code
   stage of this task** (the branch holds only plan documents until the first code stage, so its
   HEAD builds the same code as main). Run the A/B first, before any code stage. If a code stage has
   already landed by the time the A/B is run, run the script from a scratch worktree of
   `git merge-base HEAD main` instead (the script works from any checkout with
   `tools/keitora-perf/Cargo.toml`), so the counters, stamps and new suites cannot skew it.
5. Write `<Out>/empty-baselines.json` containing `{"suites": {}}`.
6. Run `-Rounds + 1` pairs, numbered `pair-00` to `pair-NN`. `pair-00` is a warm-up (cold
   disk/caches), kept on disk and excluded from aggregation. Within a pair the order alternates
   (even pairs old first, odd pairs new first) so position bias cancels. Each side is one whole
   invocation of the full default suite list:
   - old: working directory `<OldRoot>`, `target/release/gpui-perf --runs 1 --warmup 0 --no-confirm --baselines <Out>/empty-baselines.json --out <Out>/pair-NN/old`
   - new: working directory repo root, `target/release/keitora-perf --runs 1 --warmup 0 --no-confirm --baselines <Out>/empty-baselines.json --out <Out>/pair-NN/new`

   (`--out` is made absolute by the runner; the runner clears only folders carrying its marker,
   so the `old`/`new` folders must not pre-exist; the script creates only `pair-NN`.) A non-zero
   exit (2 means a broken run, e.g. a failed check) stops the script: a broken run is not noise,
   and there are no retries. Expected duration: roughly 2 minutes per invocation, so about
   45-50 minutes for 11 pairs (estimate; the old runner's full default run is documented as
   ~12 min for 1 warm-up + 5 runs).
7. Aggregate (also what `-AggregateOnly` does). Read every `summary.json` under `pair-01` to
   `pair-NN`; per (suite, metric) in both sides, take each side's `runs[0]` per pair.
   - old median, new median: median of the `-Rounds` values per side (mean of the two middle
     values for an even count, as `stats.rs` does).
   - delta % = (new median - old median) / |old median| x 100; shown as `n/a` when the old
     median is 0.
   - verdict `drift` when |delta %| > 10 **and** |new median - old median| is above the unit's
     noise floor; otherwise `same`. This is the harness's own rule (`gate.rs`: 10% and the
     floor) applied symmetrically, with no better/worse direction.
   - noise floor by the metric's `unit` field in `summary.json`: `MiB` 1, `%cpu` 1, `/s` 5;
     `ms` is 0.05, except 15 for the startup-class metrics `startup.first_frame_ms`,
     `startup.loaded_ms` and `board.first_show_ms` (the same values as `Unit::floor` in
     `tools/keitora-perf/src/suites.rs`; `summary.json` labels both ms kinds "ms", so the script
     keeps this three-path list, with a comment pointing at `suites.rs`).
   - pair agreement: the number of pairs whose new value is on the same side of the old value
     as the median delta (ties count as disagreeing); `survives` is `yes` when the verdict is
     `drift` and agreement is at least 7 of `-Rounds`, else `no`.
8. Outputs in `<Out>`: `ab.json` (every row, plus the new-only/old-only suite lists and both
   commit shas) and `ab.md` (one table: suite, metric, unit, old median, new median, delta %,
   verdict, agreement, survives; `drift` rows first). The script prints `ab.md` at the end.
9. Cleanup (step 2's `finally`).

The aggregation is tested through `-AggregateOnly`: before the quiet-window run, check it on a
hand-made fixture (two fake pairs with a known drift, a known same, a zero old median, an `ms`
and a startup metric) kept outside the repo; no fixture is committed.

### Procedure and what is committed

- The A/B runs first, before any code stage; the code under test is "new" = main as checked out
  then (see step 4). Its conclusions are diagnostic: raw outputs in `<Out>` stay local and uncommitted; only the
  per-metric table and conclusions go into the results doc.
- Report per metric: old median, new median, delta, verdict, `survives`. Every `survives = yes`
  row that is worse in the new build is a real regression and becomes an improvement-map entry
  with the commit range to bisect (old rev as the good end, branch HEAD as the bad end).
- Re-baseline **after all code stages of this task have landed** (so the counters, stamps and new
  suites cannot skew the numbers), in a user-picked quiet window of its own, from a clean tree
  (`git status --porcelain --untracked-files=no` empty, so the recorded sha has no `-dirty`):
  `pwsh scripts/perf.ps1 --update-baselines --runs 10` (no `--only`, no `--live`; the default
  1 warm-up applies). A full update replaces `machine` (CPUs, refresh interval) and rewrites the
  `value` and `source` (`keitora-perf <sha>, median of 10 runs`) of every default suite's
  metrics, including `grid-live-large`, which gains its six entries, and the new default mock
  suites of [02-scale-mock.md](02-scale-mock.md) (`soak-scale` is opt-in and is seeded separately,
  as 02 says; 02's stable-only rule is applied to this output: a metric over 10% spread becomes
  `info` in the suite table, which is a table edit, not a re-measurement). `historical` fields are
  left as they are. A partial update on a different machine is refused by the runner, so never use
  `--only` for this full update.
- `focus-typing-isolated-patched` is not run by that update (it needs a herdr server). It is
  re-recorded during the user-approved isolated-run window (the once-per-session isolated go-ahead
  of [03-scale-home.md](03-scale-home.md)), as a separate partial update on the same machine:
  `pwsh scripts/perf.ps1 --live isolated-patched --only focus-typing-isolated-patched --update-baselines --runs 10`.
- Attributing this task's own cost: the re-baselined values of the existing suites are compared with
  the A/B's "new" medians (same machine, main before any code stage), with the A/B's own rule
  (10% beyond the unit floor). A shift that survives is introduced by this task's code (stubs,
  counters, stamps): fix it or report it in `results.md`.
- Committed: `tools/keitora-perf/baselines.json` and `scripts/perf-ab.ps1` only (the script's
  header comment is its usage; README wording belongs to [06](06-platform-and-scripts.md)).
- Right after the re-baseline, one more `pwsh scripts/perf.ps1` (gate mode, default runs) must
  pass against the new baselines (a stability check of the recording itself).
- Pause rule: the implementer must stop and ask the user before running the A/B (at the start,
  before any code stage) and again before the re-baseline (at the end, after the last code stage),
  and before any build for either; the user picks each quiet window (agents paused, no builds, no
  games). Building the scratch worktree counts as part of the A/B window.
  Never measure on the real home; these suites use the mock backend only.

## Decisions that apply

- Run the old-vs-new interleaved A/B first, before any code stage, and re-baseline only after all code stages have landed.
- Quiet-machine runs (A/B, re-baseline, load suites): implementation pauses at them and the user
  picks a window (agents paused, no builds or games). (User, 2026-12-03.)
- Baselines are per-machine (fingerprint rules above).
- New mock suites enter the gate only when stable (the full re-baseline records them, then 02's spread rule decides gated or `info`; `soak-scale` is seeded by 02); see [02-scale-mock.md](02-scale-mock.md).
- The old commit builds with cargo alone: confirmed by reading its manifests; the first real
  build confirms it. If it fails: one fix attempt, then skip to the re-baseline and record it in `results.md`.
- The driver is `scripts/perf-ab.ps1`; the comparison rule is 10% beyond the unit noise floor.
- Never measure on the real home (applies to every run here; see [00-index.md](00-index.md)).

## Acceptance criteria

- `scripts/perf-ab.ps1` exists with the parameters above, creates the scratch worktree with `git worktree add --detach` and removes it (`git worktree remove --force` + `prune`) on success and on failure; no stray worktree in `git worktree list` afterwards.
- `-AggregateOnly` on a fixture gives the expected `drift`/`same`, delta, agreement and `survives` values, including the zero-old-median and startup-floor cases.
- A per-metric A/B table exists (old median, new median, delta, survives yes/no) for every suite and metric path present in both eras, from 10 counted alternating pairs (plus the discarded `pair-00`).
- Each `survives = yes` regression has an improvement-map entry with a bisect commit range.
- `tools/keitora-perf/baselines.json` is re-recorded after all code stages with `--runs 10` and no `--only`, from a clean tree, with the commit sha (no `-dirty`) in `source` and `machine` replaced; `focus-typing-isolated-patched` is re-recorded in the isolated-run window.
- `grid-live-large` has a baseline entry (six metrics).
- A default `perf.ps1` gate run immediately after the re-baseline passes, and no existing metric shifted against the A/B's "new" medians without being reported.
- Raw A/B outputs are not committed; only conclusions reach the results doc.

## Out of scope

- Fixing any regression found (each becomes a follow-up task).
- macOS/Linux baseline numbers (owed until someone runs them there).
- Baselines for the scale-home suites ([03-scale-home.md](03-scale-home.md)) and for `soak-scale` (seeded by [02-scale-mock.md](02-scale-mock.md)'s rule; the other new mock suites are recorded by the full re-baseline above).
- Loaded (report-only) suites ([05-load-track.md](05-load-track.md)); they are never written by `--update-baselines`.
- CI gating.
