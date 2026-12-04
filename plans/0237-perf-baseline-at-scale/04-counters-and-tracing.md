# 04 — Counters, process metrics and tracing

## Purpose

Remove the measurement blind spots: a cross-platform counters registry, per-OS process metrics
behind one trait, and an opt-in Tracy build with zones on the keystroke path.

## Context it depends on

- Source proposal: [../0237-perf-baseline-at-scale.md](../0237-perf-baseline-at-scale.md) (sections "5. Counters", "7. Profiling").
- Index and global decisions: [00-index.md](00-index.md).
- Consumers: new mock suites ([02-scale-mock.md](02-scale-mock.md)), scale-home suites ([03-scale-home.md](03-scale-home.md), which also uses this crate's `stamps` module), loaded suites ([05-load-track.md](05-load-track.md)).
- Platform rules and cross-check: [06-platform-and-scripts.md](06-platform-and-scripts.md).
- Implementation rules for the code this document produces: `AGENTS.md` (no plan or task ids in
  source or commit messages, placeholder names only, `#[cfg(test)]` coverage for new logic).

## Verified facts (read 2026-12-03)

Crate dependency graph, from the `Cargo.toml` files:

| Crate | Local dependencies |
|---|---|
| `keitora-stream` | none (bincode, serde, tokio and windows-sys on Windows) |
| `keitora-terminal` | `keitora-stream` only |
| `keitora-tasks` | none that matter here; it holds the SQLite stores and every TOML parse |
| `keitora-core` | `keitora-tasks` (also `sysinfo` 0.37 with `features = ["system"]`, `rusqlite` through tasks, tree-sitter, `windows` 0.58) |
| `keitora-live` | `keitora-core`, `keitora-tasks`, `keitora-terminal`, `keitora-surfaces`, `keitora-stream` |
| `keitora-app` | `keitora-live`, `keitora-core`, `keitora-terminal`, `keitora-stream`, `keitora-surfaces`, `keitora-demo`, `keitora-updater`; optional `keitora-probe` |

So **`keitora-stream` and `keitora-terminal` do not depend on `keitora-core`, and `keitora-core`
does not depend on either of them.** A registry inside `keitora-core` (as the source proposal
said) is not reachable from the stream crate, where the keystroke-path zones belong.

Existing pieces this builds on:

- `perf` feature of `keitora-app` (`crates/keitora-app/Cargo.toml`): `perf = ["windows-sys/Win32_Graphics_Dwm", "windows-sys/Win32_System_Performance", "dep:keitora-probe"]`. Only `tools/keitora-harness` turns it on (`perf = ["keitora-app/perf", "dep:keitora-test-home"]`); the shipping bin never does. Nothing else forwards it: today no library crate has a perf feature.
- `crates/keitora-app/src/counters.rs`: render counters (`group_rendered`, `rail_rendered`, `pane_rendered`, the posted notifications), compiled with `#[cfg(any(test, feature = "perf"))]`, with `#[inline(always)]` empty stubs otherwise. This is the pattern the new registry follows; it stays as is and is not migrated.
- `crates/keitora-app/src/proc_stats.rs`: Windows-only process age, CPU time and memory (`GetProcessTimes`, `GetProcessMemoryInfo`); `cpu_time()` and `memory()` return `None` elsewhere and exist only with `perf`. Exposed to the harness through `keitora_app::harness::proc_stats` (`crates/keitora-app/src/harness.rs`). `Memory { working_set, private_working_set, private_bytes }`. It only samples the current process. The harness turns it into JSON in `tools/keitora-harness/src/live_perf.rs` (`memory_json`: fields `working_set_mib`, `private_working_set_mib`, `private_bytes_mib`).
- `sysinfo` is a `keitora-core` dependency only (used in `activity/progress/procs.rs` and `headroom.rs`). `keitora-app` does not depend on it.
- Reports: every harness run writes its JSON through `emit_report` in `tools/keitora-harness/src/perf.rs` (adds `env` via `platform_frames::add_env`, scrubs through `keitora_probe::scrub::write_public_json`). Typing runs put their `env` map together in `tools/keitora-harness/src/drive.rs` (around the `load_panes` entry). `tools/keitora-perf` reads report numbers with `path::lookup` (numbers only; a string or missing value is "not a number", so it can never gate).
- `keitora_core::perf` (`crates/keitora-core/src/perf/`) is the overlay sampler (`sampler.rs`, `gauge.rs`, ...). It is a different thing and is not touched.
- `gpui-pre-ztracing` 0.3.14 (lib name `ztracing`), from the crates.io registry (not under `vendor/`; Cargo.lock lists it, pulled today by `gpui-pre-sum-tree`; `vendor/` is excluded from the workspace). Its features: `tracy = ["tracing-tracy", "tracy-client"]`, `tracing-tracy = ["dep:tracing-tracy", "dep:tracing-subscriber", "dep:zlog"]`, `web`. **Zones are only live when the crate is built with the cfg `ztracing`, which its `build.rs` sets when the environment variable `ZTRACING` (or `ZTRACING_WITH_MEMORY`) is set at build time.** With the cfg off, `info_span!(..)` and friends expand to a unit `Span` stub (`Span::enter(&self)` returns `()`, there is no `entered()`), and `ztracing::init()` is an empty function. With the cfg on, `ztracing::init()` installs a global `tracing` subscriber with the Tracy layer (`tracing-tracy` with `ondemand`: data flows only once the Tracy profiler GUI connects). `tracy-client` 0.18 builds Tracy's C++ client, so a C++ compiler is needed for a tracy build (the cross-check scripts' fake compiler covers `cargo check`). Cargo.lock does not contain `tracy-client`, `tracing-tracy` or `gpui-pre-zlog` yet; adding the optional dependency adds them to the lock file even for default builds (they are not compiled).

## Design

### Where the registry lives: a new leaf crate `crates/keitora-probe-counters`

Decision: a new zero-dependency crate `crates/keitora-probe-counters`, not a module of
`keitora-core`.

Why this is the least invasive option:

- Adding `keitora-core` as a dependency of `keitora-stream` would pull `rusqlite`,
  tree-sitter, zip, `windows` and `keitora-tasks` into the byte-stream client, which today has
  no local dependencies, and would put the stream below the backend core in the layering. It
  would also mean every `keitora-stream` unit test builds the core.
- `tools/keitora-probe` is not a leaf either (it depends on `keitora-terminal` and
  `keitora-live`).
- A std-only crate of a few hundred lines (the registry plus the small `stamps` module below) costs nothing to depend on, compiles in under a second
  and can be reached by `keitora-tasks` (which needs it too: SQLite opens, TOML parses, dir
  reads), `keitora-core`, `keitora-live`, `keitora-stream` and `keitora-app`.
  `keitora-terminal` needs no counter and no zone today, so it does not depend on it.

The crate holds two things: the counter registry (crate root) and the startup/session-start stamp sink
(module `stamps`, below). Both compile to nothing unless `enabled` is on.

The crate is added to the workspace `members` (root `Cargo.toml`; see [06](06-platform-and-scripts.md))
and uses `[lints] workspace = true`. The module name inside the crate is the crate's root; the
name `probe_counters` of the source proposal is the crate name (`keitora_probe_counters`).

Cargo features of `keitora-probe-counters`:

| Feature | Effect |
|---|---|
| `enabled` | the atomics are real; without it every function is an `#[inline(always)]` empty stub |
| `tracy` | the `zone!` macro opens a Tracy zone, `init_tracing()` installs the Tracy subscriber; pulls the optional dependency `ztracing = { package = "gpui-pre-ztracing", version = "=0.3.14", optional = true, features = ["tracy"] }` and re-exports it as a doc-hidden `__ztracing` |

Feature propagation (one crate instance in the build graph, so one feature set applies to
every user of it):

```
keitora-harness  perf   -> keitora-app/perf
keitora-harness  tracy  -> keitora-app/tracy         (new)
keitora-app      perf   -> ..., "keitora-probe-counters/enabled"      (added to the existing list)
keitora-app      tracy  -> "keitora-probe-counters/tracy"             (new; independent of perf)
```

Every user (`keitora-stream`, `keitora-tasks`, `keitora-core`, `keitora-live`, `keitora-app`) lists
`keitora-probe-counters = { path = "../keitora-probe-counters" }` with **no** features of its
own. Because only `keitora-app` turns features on, a normal `cargo build -p keitora-app`
compiles every call site to nothing. `cargo test --workspace` runs with the default (stub)
build; the crate's own tests that need real counters run with `--features enabled` (see Tests).

### API

```rust
// keitora_probe_counters
pub enum Counter { /* see the list below */ }
pub enum Hist    { WorkerQueueWait, PumpVisible, PumpHidden }
pub enum Gauge   { SubscribersPeak }

pub fn inc(c: Counter);                 // += 1, Relaxed
pub fn inc_by(c: Counter, n: u64);
pub fn record_us(h: Hist, micros: u64); // histogram sample in microseconds
pub fn set_max(g: Gauge, v: u64);       // keeps the largest value seen since reset
pub fn reset();                         // zero everything (counters, histograms, gauges)
pub fn snapshot() -> Snapshot;          // plain data, see below

pub struct Snapshot {
    pub enabled: bool,
    pub counters: Vec<(&'static str, u64)>,     // snake_case names, declaration order
    pub gauges:   Vec<(&'static str, u64)>,
    pub hists:    Vec<HistSnapshot>,
}
pub struct HistSnapshot { pub name: &'static str, pub n: u64, pub mean_us: u64, pub p50_us: u64, pub p95_us: u64, pub max_us: u64 }

#[macro_export] macro_rules! zone { ($name:literal) => { ... } }   // see Tracy section
pub fn init_tracing();                                              // no-op unless `tracy`

// module keitora_probe_counters::stamps  (no-op unless `enabled`)
pub fn set_sink(sink: Option<fn(&'static str)>);   // replaces any earlier sink; None removes it
pub fn stamp(name: &'static str);                  // calls the sink if one is set
```

`stamps` is the named-moment hook the startup phases and `perf session-start` use
([03-scale-home.md](03-scale-home.md) owns the stamp names and their call sites; `keitora-core` stamps too, for `status_publisher_open_start`/`status_publisher_open` and the recovery stamps, through the same dependency). The sink is one
`static` slot (an `AtomicPtr`-style cell holding the `fn` pointer; `stamp` with no sink installed
is a relaxed load and a return). It lives here, not in `keitora-core`, because `keitora-stream`,
`keitora-live` and `keitora-app` can reach this crate and the stream crate cannot reach the core.
Tests: `stamp` with no sink does nothing; `set_sink` then `stamp` delivers the name; `set_sink`
replaces; `None` removes (these use the module's own testable core with a local cell, like the
registry, so they do not race on the global).

Implementation rules (zero ambiguity):

- Storage is `struct Registry` with `const fn new()`, fields `[AtomicU64; Counter::COUNT]`,
  `[AtomicU64; Gauge::COUNT]` and `[HistState; Hist::COUNT]`; one `static REGISTRY: Registry`.
  The free functions forward to it. Tests build their own `Registry::new()` and never touch
  the global (the global is shared by every test thread).
- `Counter::COUNT` etc. come from an `ALL: [Counter; N]` array kept next to the enum; a test
  checks `ALL.len()` equals the number of variants and that every name is unique snake_case.
- Histogram representation: `HistState { buckets: [AtomicU64; 32], n, sum_us, max_us }`.
  A sample `v` goes in bucket `min(31, ilog2(max(v, 1)))`, so bucket `i` holds `[2^i, 2^(i+1))`
  µs (bucket 31 holds everything from about 36 minutes up). `max_us` is exact, `mean_us =
  sum_us / n`. A percentile is the **upper bound** of the bucket that holds the nearest-rank
  sample (`rank = ceil(p/100 * n)`), clamped to `max_us`; so percentiles are accurate within a
  factor of 2 and never below the truth. Say so in the report notes (below).
- All operations use `Ordering::Relaxed`. `reset()` and `snapshot()` are not atomic across
  fields; they are called only when the measured window has no samples in flight (see Reset).
- With `enabled` off: `snapshot()` returns `Snapshot { enabled: false, counters: vec![], gauges: vec![], hists: vec![] }` and `reset()`/`inc`/... are empty.

### The counters

Names are the JSON keys. Units: counts unless stated. Every call site below is a one-line
`keitora_probe_counters::inc(Counter::X)` (or the stated variant) at the first statement of the
named function or at the named statement.

| `Counter` / JSON key | What it counts | Incremented in |
|---|---|---|
| `HerdrSpawn` / `herdr_spawns` | one per herdr CLI process launched through the backend runner | `impl Runner for RealRunner::run`, `crates/keitora-live/src/server/herdr.rs` (about line 463), first statement |
| `SqliteOpen` / `sqlite_opens` | one per SQLite connection opened outside tests | every non-test `Connection::open*`: `open_ro` (`crates/keitora-tasks/src/local_store.rs`, about line 107), the two read-write opens in the same file (about lines 853 and 935), and the open in `crates/keitora-tasks/src/existing.rs` (about line 130). Re-run `grep -rn "Connection::open" crates --include=*.rs` and cover every non-`#[cfg(test)]` hit; the one-time desktop migration in `crates/keitora-live/src/first_run/webkit.rs` is excluded |
| `TomlParse` / `toml_parses` | one per TOML document parsed from disk | `UserConfig::load_from` (`crates/keitora-tasks/src/config.rs`, about line 1176), the project config load (about line 1740) and the project-name read (about line 2213), each right before the `toml::from_str`. `codex_trust.rs` is excluded (agent trust file, never on the rail path) |
| `DirRead` / `dir_reads` | one per `read_dir` call outside tests in the backend (in `workflow::discover` this is the number of directories visited) | `crates/keitora-core/src/activity/workflow.rs` (about line 297) and `crates/keitora-tasks/src/config.rs` (about lines 2893 and 3401). Re-run `grep -rn "read_dir" crates/keitora-core/src crates/keitora-tasks/src --include=*.rs` and cover every non-test hit in those two crates |
| `DiscoverWalk` / `discover_walks` | one per call of the `WORKFLOW_STATE.json` discovery walk (one worktree, one pass); `dir_reads` divided by it is the directories read per walk | `discover`, `crates/keitora-core/src/activity/workflow.rs` (about line 288), first statement |
| `EventsSent` / `events_sent` | backend events published | `send`, `crates/keitora-live/src/real/mod.rs` (about line 1337): `inc` once per call |
| `EventDeliveries` / `event_deliveries` | events delivered, summed over subscribers | same function, after the `retain`: `inc_by(EventDeliveries, subs.len() as u64)`; also `set_max(Gauge::SubscribersPeak, subs.len() as u64)` |
| `PaneWake` / `pane_wakes` | main-thread wakes of a terminal pane's service step (the UI thread's per-wake work) | start of `service`, `crates/keitora-app/src/focus/pane.rs` (about line 1194) |
| `RowsPainted` / `rows_painted` | terminal rows drawn per frame, summed | `paint`, `crates/keitora-app/src/focus/element.rs` (about line 440): `inc_by(RowsPainted, pp.lines.len() as u64)` |
| `RowsRebuilt` / `rows_rebuilt` | terminal rows re-shaped (line-cache misses) | inside the `get_or_insert_with` closure in `prepaint` (about line 337), first statement: this is exactly the cache-miss path |
| `GlyphsPainted` / `glyphs_painted` | text painted, in shaped bytes (a proxy for glyphs: equal for ASCII output, which is what the probes type) | `paint`, in the `for (origin, line) in &pp.lines` loop: `inc_by(GlyphsPainted, line.len() as u64)` |
| `LinkRowScan` / `link_row_scans` | grid rows scanned for links by the pointer's hover (`row_links` cache misses) | `row_links`, `crates/keitora-app/src/focus/pane/pointer.rs` (about line 395), next to the existing `#[cfg(test)] self.pointer.row_scans += 1`: add `keitora_probe_counters::inc(Counter::LinkRowScan)` with **no** `cfg`. The per-pane `row_scans` field and its `link_row_scans()` accessor stay `cfg(test)`, because tests read one pane's count while the registry is process-wide. This promotes the count that exists only under `cfg(test)` today, so a run can report link-scan cost |

| `Hist` / JSON key | Unit | Recorded in |
|---|---|---|
| `WorkerQueueWait` / `worker_queue_wait_us` | µs from the moment a job was queued to the moment the worker starts it | `Worker::run`, `crates/keitora-live/src/real/mod.rs` (about line 1422): take `let queued = Instant::now()` before building the job; as the first statement inside the job closure, `record_us(Hist::WorkerQueueWait, queued.elapsed().as_micros() as u64)`. Jobs queued through `Worker::sender()` directly are not measured (note this in the doc comment) |
| `PumpVisible` / `pump_visible_us` | µs one `stream.pump(&mut self.model)` takes while the pane is the shown one | `service` in `pane.rs`: time the `live.stream.pump` call; the pane's shown flag is the field its show/hide setter (about line 754) writes |
| `PumpHidden` / `pump_hidden_us` | same, pane hidden | same place |

`PaneWake` is deliberately named for what it counts (pane service wakes). Rail and board
wakes are not counted by this task; if a later measurement needs them it adds a counter then.

### Report shape, reset and snapshot semantics

- Each harness run writes one report; `counters` is a top-level object in it, added in
  `emit_report` (`tools/keitora-harness/src/perf.rs`, next to `platform_frames::add_env`) so
  **every** run reports it with no per-suite code. The harness reaches the registry through a
  new function in `crates/keitora-app/src/counters.rs`: `pub fn probe_json() -> serde_json::Value`
  (feature `perf`), re-exported by `keitora_app::harness::counters`; `keitora-app` already has
  `serde_json` with `preserve_order`.
- Shape (all numbers; `n`/counts are integers):

```json
"counters": {
  "enabled": true,
  "since": "window_start",
  "herdr_spawns": 0, "sqlite_opens": 0, "toml_parses": 0, "dir_reads": 0, "discover_walks": 0,
  "events_sent": 0, "event_deliveries": 0, "subscribers_peak": 0,
  "events_per_subscriber": 0.0,
  "pane_wakes": 0, "rows_painted": 0, "rows_rebuilt": 0, "glyphs_painted": 0, "link_row_scans": 0,
  "hist": {
    "worker_queue_wait_us": { "n": 0, "mean": 0, "p50": 0, "p95": 0, "max": 0 },
    "pump_visible_us":      { "n": 0, "mean": 0, "p50": 0, "p95": 0, "max": 0 },
    "pump_hidden_us":       { "n": 0, "mean": 0, "p50": 0, "p95": 0, "max": 0 }
  }
}
```

  `events_per_subscriber = event_deliveries / max(1, subscribers_peak)` (a float, 2 decimals).
  In a build without the feature the object is `{"enabled": false}`. `keitora-perf` metric
  paths are `counters.<key>` and `counters.hist.<name>.<p50|p95|max>`.
- `since`: `"process_start"` or `"window_start"`. Rule: `reset()` is called by a run at the
  start of its **measured window**, and the report says which it was.
  - `perf typing`: just before the first key of the first repeat is injected (after the pane
    is ready and the load panes are up). `since = "window_start"`.
  - `perf live`: when the live window of `--seconds` opens. `since = "window_start"`.
  - Startup, board, diff, drag, smoke and session start: no reset; the counters cover the
    process from the start (boot and load included, which is what those runs measure).
    `since = "process_start"`.
- The registry is never reset by anything else, and `snapshot()` is taken once, when the report is
  written. The one exception is `perf session-start` ([03](03-scale-home.md)), which also takes a
  `snapshot()` before and after each launch to read the `herdr_spawns` delta; it never resets.
- New suite metrics for these counters are added by the documents that need them ([02](02-scale-mock.md),
  [03](03-scale-home.md), [05](05-load-track.md)) as `info` metrics; this document adds only the
  registry, the call sites and the report object.

### Process metrics

One trait, one value type, in a new file `crates/keitora-app/src/process_metrics.rs` (compiled
only with `perf`, exposed as `keitora_app::harness::process_metrics`). It lives in `keitora-app`
next to `proc_stats.rs` because `keitora-app` already has the Windows `windows-sys` features
(`Win32_System_ProcessStatus`, `Win32_System_Threading`) and `libc` on Unix; the harness calls
it through the app's facade. `proc_stats.rs` keeps its current API and users.

```rust
pub enum Reading<T> { Value(T), Unsupported }

/// Which definition of "memory" a reading uses. Baselines are per machine, so the
/// definitions may differ between OSes; a report always says which one it used.
pub enum MemorySource { PrivateWorkingSet, PhysFootprint, Rss, Pss }
// JSON names: "private_working_set", "phys_footprint", "rss", "pss"

pub struct ProcessMetrics {
    pub cpu_time: Reading<Duration>,          // kernel + user
    pub memory: Reading<(u64, MemorySource)>, // the number gated suites judge, see the table
    pub rss_bytes: Reading<u64>,              // working set / resident set (info)
    pub page_faults: Reading<u64>,            // cumulative (minor + major on Unix)
}

pub trait ProcessProbe {
    /// Metrics of process `pid`; `None` pid means the current process.
    fn sample(&mut self, pid: Option<u32>) -> ProcessMetrics;
}
pub fn probe() -> Box<dyn ProcessProbe>;   // the backend of the OS this was built for
```

Per-OS implementation (each in its own `#[cfg]` module of that file; exactly one is compiled):

| OS | cpu_time and rss_bytes | `memory` (with its `MemorySource`) | page_faults |
|---|---|---|---|
| Windows | `sysinfo` (`System::refresh_processes_specifics` for that pid, `cpu_time` from `Process::accumulated_cpu_time`, `rss_bytes` from `Process::memory`) | private working set: `GetProcessMemoryInfo` with `PROCESS_MEMORY_COUNTERS_EX2`, field `PrivateWorkingSetSize` (what `proc_stats::memory()` reads for the current process; the same call on an opened handle for another pid) | `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ)` then `GetProcessMemoryInfo`, field `PageFaultCount` (current process: `GetCurrentProcess`) |
| macOS | `sysinfo` | `phys_footprint`: `libc::proc_pid_rusage(pid, RUSAGE_INFO_V2, ..)`, field `ri_phys_footprint` (Activity Monitor's Memory column); when the call or the libc binding is unavailable, RSS from `sysinfo` with source `rss` | `libc::proc_pidinfo(pid, PROC_PIDTASKINFO, ..)` into `libc::proc_taskinfo`, field `pti_faults`; current process uses the same call with `getpid()` |
| Linux | `sysinfo` | `Pss:` of `/proc/<pid>/smaps_rollup` (kB, the proportional set size) when readable; otherwise `VmRSS` of `/proc/<pid>/status` with source `rss` | parse `/proc/<pid>/stat` (`/proc/self/stat` for the current process): fields 10 (`minflt`) and 12 (`majflt`) after the closing `)` of the comm field; value is their sum |

Rules:

- `keitora-app` gains `sysinfo = { version = "0.37", default-features = false, features = ["system"] }` (the same version and features as `keitora-core`, so no new package), as a dependency of the `perf` feature only (`optional = true`, listed in `perf`).
- Anything that fails (process gone, access denied, a field not parsable) returns `Reading::Unsupported`, never an error and never a panic. `ProcessMetrics` never blocks.
- JSON: `process_json(&ProcessMetrics)` writes `{"cpu_ms": <f64>|"unsupported", "rss_mib": <f64>|"unsupported", "memory_mib": <f64>|null, "memory_source": "<name>"|"unsupported", "page_faults": <u64>|"unsupported"}`. Reports gain a top-level `process` object `{ "self": {...}, "server": {...} | null }` from `emit_report`; `server` is the isolated keitora-herdr's pid when the run has one, else `null`. A string value is not a number to `path::lookup`, so an `Unsupported` CPU, RSS or page-fault reading can never gate: **`process.*` metrics are `info` only in every suite** (page faults and RSS differ by OS).
- **Memory in gated suites (all OSes).** The memory numbers gated suites judge come from this probe's `memory`, not from the Windows-only `proc_stats::memory()`. `live_perf.rs`'s `memory_json` gains two fields next to the existing three: `memory_mib` (f64, or `null` when the probe returns `Unsupported`) and `memory_source` (string, `"unsupported"` when null). On Windows `memory_mib` equals `private_working_set_mib` (the same call), so a Windows baseline of either path means the same number. Every memory metric the new suites gate ([02](02-scale-mock.md) `soak.slope_mib_per_min`; [03](03-scale-home.md) `memory_after_load.memory_mib` and `memory_after_live.memory_mib`) reads `memory_mib`. The existing default suites keep their `...private_working_set_mib` paths and baselines (this task does not touch them); wherever the new code touches an existing memory metric it moves to `memory_mib`. A report records `memory_source` once at its top level, so it says which definition was used. Baselines are per machine, so the definitions differing between OSes is fine; a baseline records the source it was taken with, and a run with a different source reports that metric as "source changed, re-baseline" (info) instead of comparing.
- **Unsupported is missing-on-that-OS, not broken.** A gated metric whose value is an explicit JSON `null` (the probe returned `Unsupported`) is shown as `n/a`, never gates and never fails `check_run`, and the suite's check treats it as info; a metric that is *absent* from the report still fails as a missing gated metric (a real bug). `path::lookup` therefore tells a number, an explicit `null` and an absent path apart (`Lookup::{Number, Null, Missing}`), and the memory metrics are built with `Metric::os_optional()`. The run summary prints the report's `memory_source` once.
- Unit tests: a fake `/proc/<pid>/stat` line parser test (including a comm field with spaces and parentheses, such as `1 (a b) c) S ...`), the `Reading` JSON mapping, a `smaps_rollup` `Pss:` line parser test, the `Lookup` null-versus-missing distinction, and a "sample self returns `Value` for `rss_bytes` on every OS CI builds" smoke test that is allowed to be `Unsupported` only where the OS backend says so.

### Profiling (Tracy)

`keitora-app` gains the feature `tracy = ["keitora-probe-counters/tracy", "keitora-stream/tracy"]`
and `keitora-stream` gains `tracy = ["keitora-probe-counters/tracy"]`; `keitora-harness` gains
`tracy = ["keitora-app/tracy"]`. Default builds are unchanged. (The dependency on
`gpui-pre-ztracing` is owned by `keitora-probe-counters`, so `keitora-app` does not name the
registry crate itself.)

How a tracy build is made and used (this text goes in the README section named below):

```
ZTRACING=1 cargo build --release -p keitora-harness --features perf,tracy
```

`ZTRACING=1` must be set for the build: without it the crate is built with its stub spans and
the profiler sees nothing. Connect the Tracy profiler GUI of the matching client generation
(tracy-client 0.18 speaks Tracy 0.11.x); the client starts in on-demand mode, so no data is
recorded until the GUI connects.

`zone!` macro (in `keitora-probe-counters`):

```rust
// Two definitions chosen where the macro is defined, never with a `cfg` inside the
// expansion (that would test the *calling* crate's features).
#[cfg(feature = "tracy")]
#[macro_export]
macro_rules! zone {
    ($name:literal) => {
        let __zone_span = $crate::__ztracing::info_span!($name);
        #[allow(clippy::let_unit_value)]
        let _zone = __zone_span.enter();
    };
}

#[cfg(not(feature = "tracy"))]
#[macro_export]
macro_rules! zone {
    ($name:literal) => {};
}
```

(Both a live span and the cfg-off stub work: the stub's `enter()` returns `()`, which is what
the `allow` is for. With the `tracy` feature off the macro expands to nothing.) A call is the
first statement of the function it measures, so the zone covers the whole body.
`init_tracing()` calls `ztracing::init()` (an empty function when the cfg is off); it is called
once, as the first statement of `main` in `crates/keitora-app/src/main.rs` and of
`tools/keitora-harness/src/main.rs`.

Zone names are fixed. The keystroke path, in order, with where each one goes:

| Zone name | Where | What it covers |
|---|---|---|
| `keitora.key_down` | `on_key_down`, `crates/keitora-app/src/focus/pane.rs` (about line 1543) | the key event handler |
| `keitora.send_input` | `send_input`, same file (about line 1483) | routing the bytes into the stream's input queue |
| `keitora.stream_write` | `write_input`, `crates/keitora-stream/src/stream.rs` (about line 580) | the writer thread putting input on the link (a different thread in the profiler) |
| `keitora.service` | `service`, `pane.rs` (about line 1194) | one pane wake: source events then one pump; this is where the echo's read lands |
| `keitora.stream_pump` | `Stream::pump`, `crates/keitora-stream/src/stream.rs` (about line 952) | applying queued bytes to the terminal model (includes the model's `feed`) |
| `keitora.prepaint` | `prepaint`, `crates/keitora-app/src/focus/element.rs` (about line 270) | shaping the visible rows |
| `keitora.paint` | `paint`, same file (about line 440) | drawing quads and glyphs into the scene |
| `keitora.present` | the eager present's kick, `EagerPresent::kick` in `crates/keitora-app/src/present.rs` (about line 250, Windows) | the present request that follows output; on macOS and Linux there is no eager present (the stubs in `present.rs` are empty), so this zone does not exist there and the frame ends at `keitora.paint` |

These zone names are part of the interface (the profiling README section lists them); changing
one is a documented change. No other zones are added by this task.

Per-OS companions are documented, not built. They live in a new section **"Profiling
companions"** of `tools/keitora-perf/README.md` (the same file
already documents the live runs, so there is one place for perf procedure). The section has:
the Tracy build and connect steps above and the zone table; **Windows** PresentMon (a
present-to-display latency capture of the harness process, run beside a typing run);
**macOS** Instruments with `os_signpost` (the Points of Interest track; Keitora emits no
signposts, so this is a manual window correlated by time with Tracy); **Linux** `perf`
(`perf record -g -p <pid>`) and, on Wayland, presentation timestamps (`wp_presentation`
feedback via a compositor tool) as the photon-side reference; and a one-paragraph note that
photon-level measurement (Typometer, high-speed camera) is a manual method only. Commands in
that section use placeholder paths, never real ones.

### Intentional omission: pacer vblank re-arms

The proposal's count of pacer vblank re-arms is **not** in the registry. Those re-arms live
inside the vendored GPUI (`vendor/gpui-pre`), which this task does not modify; counting them
needs a GPUI patch, and that patch belongs to the fix task of the pulse item
([07](07-improvement-map-and-results.md) item 21). Until then item 21 is judged by presents per
second and CPU, as 0091 did. This is a recorded, deliberate modification of the source
proposal, not a gap.

### Tests (all in the change that adds the code)

- `keitora-probe-counters` (`#[cfg(test)]`, using a local `Registry::new()`): the `stamps` tests above, inc/inc_by,
  `set_max` keeps the largest, histogram bucketing (1, 2, 3, 1000, `u64::MAX` samples) and the
  percentile rule (upper bound of the bucket, clamped to the max), `reset` zeroes everything,
  `ALL` is complete with unique names. These run under `cargo test -p keitora-probe-counters
  --features enabled`; one extra test, compiled when `enabled` is off, asserts the stub
  snapshot is empty and `enabled == false`. (`cargo test --workspace` runs the stub variant; CI
  and the implementer also run the `--features enabled` command.)
- `keitora-app` (`perf` feature): `probe_json()` shape (every key above present, including `link_row_scans`, `since` set by
  the caller) and `process_metrics` tests as listed.
- Build matrix the implementer runs: `cargo check -p keitora-app`, `--features perf`,
  `--features tracy` without `ZTRACING`, and with `ZTRACING=1`; then the six `pwsh scripts/cross-check.ps1` invocations of
  [06-platform-and-scripts.md](06-platform-and-scripts.md) (plain, `-Features keitora-harness/perf,keitora-harness/screenshot`
  and `-Features keitora-harness/perf,keitora-harness/tracy`, each for macOS and Linux with `-Clippy`).

## Decisions that apply

- Tracy is in scope (feature flag + keystroke-path zones).
- Cross-platform hard rule: one Rust API, Windows/macOS/Linux backends, `Unsupported` degrades.
- Counters compile to no-ops unless `enabled` is on (no cost in normal builds).
- The registry, and the stamp sink (`stamps`), are one leaf crate (`keitora-probe-counters`), not `keitora-core` modules, because the stream crate cannot reach the core (supersedes the source proposal's wording).
- Photon-level measurement is a documented manual method only.

## Acceptance criteria

- `crates/keitora-probe-counters` exists, is a workspace member, has no dependencies without its `tracy` feature, exposes the API above, and compiles every function to a no-op unless `enabled` is on.
- `keitora-app`'s `perf` feature enables `keitora-probe-counters/enabled`; every counter and histogram in the tables (including `herdr_spawns`, `dir_reads`, `discover_walks` and `link_row_scans`) is incremented at the named site, the `stamps` module exists in the same crate and is a no-op without `enabled`, and every report has the `counters` object with every listed key (or `{"enabled": false}` without the feature) and its `since` value.
- The process-metrics trait has Windows, macOS and Linux backends; unsupported values report `Unsupported`; `process.*` is `info` only; the gated memory number is `memory_mib` with a `memory_source` (private working set on Windows, `phys_footprint` or RSS on macOS, `Pss` or RSS on Linux), `null` (shown `n/a`, not broken) when unsupported; reports carry the `process` object.
- `ZTRACING=1 cargo build -p keitora-harness --features perf,tracy` builds and has the eight zones above (seven off Windows); the default build and the `perf` build behave as before and compile no new dependency (the optional packages appear only in Cargo.lock).
- The README section "Profiling companions" exists with the Tracy steps, the zone table and the three per-OS companions.
- Builds and lints on all three OSes (via cross-check); `cargo test --workspace` and `yarn test` stay green.

## Out of scope

- Building PresentMon / Instruments / `perf` integrations.
- Photon-level measurement (Typometer / high-speed camera).
- Using the counters to implement fixes.
- Counters for rail or board wakes, and migrating the existing render counters in `crates/keitora-app/src/counters.rs`.
