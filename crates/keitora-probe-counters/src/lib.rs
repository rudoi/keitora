//! Process-wide counters, histograms and gauges for the perf runs, a named-moment sink
//! ([`stamps`]) and Tracy zone macros.
//!
//! The crate has no dependencies (the `tracy` feature adds the tracing one) so the lowest
//! crates in the build graph can reach it. Without the `enabled` feature every function is an
//! empty `#[inline(always)]` stub and [`snapshot`] returns an empty value with `enabled`
//! false, so a normal build pays nothing at the call sites. Only the perf build turns
//! `enabled` on; one crate instance means one feature set for every user.
//!
//! Every operation uses relaxed atomics. [`reset`] and [`snapshot`] are not atomic across
//! fields: call them when the measured window has no samples in flight.

use std::sync::atomic::{AtomicU64, Ordering};

pub mod stamps;

#[cfg(feature = "tracy")]
#[doc(hidden)]
pub use ztracing as __ztracing;

/// Open a Tracy zone covering the rest of the enclosing function; put it first in the
/// function. Expands to nothing unless the `tracy` feature is on. (Zones are only live when
/// the build also sets `ZTRACING`; otherwise the tracing crate's stub spans are used.)
#[cfg(feature = "tracy")]
#[macro_export]
macro_rules! zone {
    ($name:literal) => {
        let __zone_span = $crate::__ztracing::info_span!($name);
        #[allow(clippy::let_unit_value)]
        let _zone = __zone_span.enter();
    };
}

/// Open a Tracy zone covering the rest of the enclosing function; put it first in the
/// function. Expands to nothing unless the `tracy` feature is on.
#[cfg(not(feature = "tracy"))]
#[macro_export]
macro_rules! zone {
    ($name:literal) => {};
}

/// Install the Tracy subscriber. Call once, first thing in `main`. A no-op unless the
/// `tracy` feature is on (and an empty function inside the tracing crate unless the build set
/// `ZTRACING`).
#[inline(always)]
pub fn init_tracing() {
    #[cfg(feature = "tracy")]
    __ztracing::init();
}

/// Declares an enum of named slots with an `ALL` array, a `COUNT` and snake_case names.
macro_rules! slots {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $text:literal,)+ }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$vmeta])* $variant,)+
        }

        impl $name {
            /// Every variant, in declaration order.
            pub const ALL: [$name; [$($text),+].len()] = [$($name::$variant),+];
            /// The number of variants.
            pub const COUNT: usize = Self::ALL.len();

            /// The snake_case name used as the report key.
            pub const fn name(self) -> &'static str {
                match self {
                    $($name::$variant => $text,)+
                }
            }

            const fn index(self) -> usize {
                self as usize
            }
        }
    };
}

slots! {
    /// A monotonically increasing count.
    Counter {
        /// Herdr CLI processes launched through the backend runner.
        HerdrSpawn => "herdr_spawns",
        /// SQLite connections opened outside tests.
        SqliteOpen => "sqlite_opens",
        /// TOML documents parsed from disk.
        TomlParse => "toml_parses",
        /// Directory reads in the backend (in a workflow discovery walk, the directories visited).
        DirRead => "dir_reads",
        /// Workflow-state discovery walks (one worktree, one pass).
        DiscoverWalk => "discover_walks",
        /// Backend events published.
        EventsSent => "events_sent",
        /// Events delivered, summed over subscribers.
        EventDeliveries => "event_deliveries",
        /// Main-thread wakes of a terminal pane's service step.
        PaneWake => "pane_wakes",
        /// Terminal rows drawn, summed over frames.
        RowsPainted => "rows_painted",
        /// Terminal rows re-shaped (line-cache misses).
        RowsRebuilt => "rows_rebuilt",
        /// Text painted, in shaped bytes (a proxy for glyphs).
        GlyphsPainted => "glyphs_painted",
        /// Grid rows scanned for links by the pointer's hover (cache misses).
        LinkRowScan => "link_row_scans",
    }
}

slots! {
    /// A latency histogram, in microseconds.
    Hist {
        /// From a job being queued to the worker starting it.
        WorkerQueueWait => "worker_queue_wait_us",
        /// One stream pump while the pane is the shown one.
        PumpVisible => "pump_visible_us",
        /// One stream pump while the pane is hidden.
        PumpHidden => "pump_hidden_us",
        /// Acquiring the stream's shared state to send input, a resize or a history fetch.
        StreamSendLockWait => "stream_send_lock_wait_us",
        /// Acquiring the stream's shared state to apply one received message.
        StreamReaderLockWait => "stream_reader_lock_wait_us",
    }
}

slots! {
    /// A gauge that keeps the largest value seen since the last reset.
    Gauge {
        /// The most event subscribers seen at once.
        SubscribersPeak => "subscribers_peak",
        /// The final concurrency cap a recovery ended with.
        RecoveryFinalCap => "recovery_final_cap",
    }
}

/// Power-of-two buckets: bucket `i` holds `[2^i, 2^(i+1))` microseconds; the last one holds
/// everything from about 36 minutes up.
const BUCKETS: usize = 32;

/// The most one sample adds to a histogram's sum (about 12.7 days): far past any real
/// sample, and low enough that the sum cannot wrap before 2^23 such samples.
const SUM_SAMPLE_CAP_US: u64 = 1 << 40;

/// The state of one histogram.
struct HistState {
    buckets: [AtomicU64; BUCKETS],
    n: AtomicU64,
    sum_us: AtomicU64,
    max_us: AtomicU64,
}

impl HistState {
    const fn new() -> Self {
        Self {
            buckets: [const { AtomicU64::new(0) }; BUCKETS],
            n: AtomicU64::new(0),
            sum_us: AtomicU64::new(0),
            max_us: AtomicU64::new(0),
        }
    }

    fn record(&self, micros: u64) {
        let bucket = (micros.max(1).ilog2() as usize).min(BUCKETS - 1);
        self.buckets[bucket].fetch_add(1, Ordering::Relaxed);
        self.n.fetch_add(1, Ordering::Relaxed);
        // Capped, so one huge sample cannot wrap the mean.
        self.sum_us
            .fetch_add(micros.min(SUM_SAMPLE_CAP_US), Ordering::Relaxed);
        self.max_us.fetch_max(micros, Ordering::Relaxed);
    }

    fn reset(&self) {
        for b in &self.buckets {
            b.store(0, Ordering::Relaxed);
        }
        self.n.store(0, Ordering::Relaxed);
        self.sum_us.store(0, Ordering::Relaxed);
        self.max_us.store(0, Ordering::Relaxed);
    }

    fn snapshot(&self, name: &'static str) -> HistSnapshot {
        let n = self.n.load(Ordering::Relaxed);
        let max_us = self.max_us.load(Ordering::Relaxed);
        let counts: [u64; BUCKETS] =
            std::array::from_fn(|i| self.buckets[i].load(Ordering::Relaxed));
        HistSnapshot {
            name,
            n,
            mean_us: self
                .sum_us
                .load(Ordering::Relaxed)
                .checked_div(n)
                .unwrap_or(0),
            p50_us: percentile(&counts, n, max_us, 50),
            p95_us: percentile(&counts, n, max_us, 95),
            max_us,
        }
    }
}

/// The inclusive upper bound of bucket `i`, in microseconds.
fn bucket_upper_us(i: usize) -> u64 {
    if i >= BUCKETS - 1 {
        u64::MAX
    } else {
        (1u64 << (i + 1)) - 1
    }
}

/// The nearest-rank percentile: the upper bound of the bucket holding sample
/// `ceil(p/100 * n)`, clamped to the exact maximum. Accurate within a factor of two and never
/// below the truth. Zero for an empty histogram.
fn percentile(counts: &[u64; BUCKETS], n: u64, max_us: u64, p: u64) -> u64 {
    if n == 0 {
        return 0;
    }
    let rank = ((u128::from(p) * u128::from(n)).div_ceil(100)).max(1) as u64;
    let mut seen = 0u64;
    for (i, c) in counts.iter().enumerate() {
        seen += c;
        if seen >= rank {
            return bucket_upper_us(i).min(max_us);
        }
    }
    max_us
}

/// The storage behind the free functions. Public so tests (and tools that want their own
/// isolated instance) can build one with [`Registry::new`] instead of sharing the global.
pub struct Registry {
    counters: [AtomicU64; Counter::COUNT],
    gauges: [AtomicU64; Gauge::COUNT],
    hists: [HistState; Hist::COUNT],
}

impl Registry {
    /// An all-zero registry.
    pub const fn new() -> Self {
        Self {
            counters: [const { AtomicU64::new(0) }; Counter::COUNT],
            gauges: [const { AtomicU64::new(0) }; Gauge::COUNT],
            hists: [const { HistState::new() }; Hist::COUNT],
        }
    }

    /// Add one to a counter.
    pub fn inc(&self, c: Counter) {
        self.inc_by(c, 1);
    }

    /// Add `n` to a counter.
    pub fn inc_by(&self, c: Counter, n: u64) {
        self.counters[c.index()].fetch_add(n, Ordering::Relaxed);
    }

    /// Record a histogram sample, in microseconds.
    pub fn record_us(&self, h: Hist, micros: u64) {
        self.hists[h.index()].record(micros);
    }

    /// Keep the largest value seen since the last reset.
    pub fn set_max(&self, g: Gauge, v: u64) {
        self.gauges[g.index()].fetch_max(v, Ordering::Relaxed);
    }

    /// Zero every counter, gauge and histogram.
    pub fn reset(&self) {
        for c in &self.counters {
            c.store(0, Ordering::Relaxed);
        }
        for g in &self.gauges {
            g.store(0, Ordering::Relaxed);
        }
        for h in &self.hists {
            h.reset();
        }
    }

    /// A plain-data copy of every value, in declaration order, with `enabled` true.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            enabled: true,
            counters: Counter::ALL
                .iter()
                .map(|c| (c.name(), self.counters[c.index()].load(Ordering::Relaxed)))
                .collect(),
            gauges: Gauge::ALL
                .iter()
                .map(|g| (g.name(), self.gauges[g.index()].load(Ordering::Relaxed)))
                .collect(),
            hists: Hist::ALL
                .iter()
                .map(|h| self.hists[h.index()].snapshot(h.name()))
                .collect(),
        }
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

/// A copy of the registry's values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// False when the crate was built without the `enabled` feature; every list is then empty.
    pub enabled: bool,
    /// Counter values by snake_case name, in declaration order.
    pub counters: Vec<(&'static str, u64)>,
    /// Gauge values by snake_case name, in declaration order.
    pub gauges: Vec<(&'static str, u64)>,
    /// Histogram summaries, in declaration order.
    pub hists: Vec<HistSnapshot>,
}

/// A histogram's summary. Percentiles are bucket upper bounds clamped to `max_us` (accurate
/// within a factor of two, never below the truth); `max_us` is exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistSnapshot {
    /// The snake_case name, ending in the unit.
    pub name: &'static str,
    /// Sample count.
    pub n: u64,
    /// Mean, in microseconds.
    pub mean_us: u64,
    /// Median, in microseconds.
    pub p50_us: u64,
    /// 95th percentile, in microseconds.
    pub p95_us: u64,
    /// Largest sample, in microseconds.
    pub max_us: u64,
}

impl Snapshot {
    /// The gauge named `name` (snake_case), or `None` when there is no such gauge (as in a
    /// build without the `enabled` feature).
    pub fn gauge(&self, name: &str) -> Option<u64> {
        self.gauges
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }

    /// The counter named `name` (snake_case), or `None` when there is no such counter (as in
    /// a build without the `enabled` feature).
    pub fn counter(&self, name: &str) -> Option<u64> {
        self.counters
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }
}

/// Whether the registry is real (the `enabled` feature). Call sites that would pay for
/// something beyond the increment itself (reading a clock for a histogram) test it first, so
/// a normal build compiles the measurement away.
pub const ENABLED: bool = cfg!(feature = "enabled");

/// Where a call site records: the process-wide registry ([`Global`]) in the app, a local
/// [`Registry`] in a test, so tests can check a site's counts without sharing the global.
/// Call sites that tests check are generic over it; production passes [`Global`], which
/// inlines to the free functions (nothing at all without `enabled`).
pub trait Probe {
    /// Whether recording does anything; a site skips its extra work (a clock read) when not.
    const ACTIVE: bool;
    /// Add `n` to a counter.
    fn inc_by(&self, c: Counter, n: u64);
    /// Record a histogram sample, in microseconds.
    fn record_us(&self, h: Hist, micros: u64);
    /// Keep the largest value seen since the last reset.
    fn set_max(&self, g: Gauge, v: u64);
    /// Add one to a counter.
    #[inline(always)]
    fn inc(&self, c: Counter) {
        self.inc_by(c, 1);
    }
}

/// The process-wide registry, as a [`Probe`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Global;

impl Probe for Global {
    const ACTIVE: bool = ENABLED;
    #[inline(always)]
    fn inc_by(&self, c: Counter, n: u64) {
        inc_by(c, n);
    }
    #[inline(always)]
    fn record_us(&self, h: Hist, micros: u64) {
        record_us(h, micros);
    }
    #[inline(always)]
    fn set_max(&self, g: Gauge, v: u64) {
        set_max(g, v);
    }
}

impl Probe for Registry {
    const ACTIVE: bool = true;
    fn inc_by(&self, c: Counter, n: u64) {
        Registry::inc_by(self, c, n);
    }
    fn record_us(&self, h: Hist, micros: u64) {
        Registry::record_us(self, h, micros);
    }
    fn set_max(&self, g: Gauge, v: u64) {
        Registry::set_max(self, g, v);
    }
}

impl<P: Probe> Probe for &P {
    const ACTIVE: bool = P::ACTIVE;
    #[inline(always)]
    fn inc_by(&self, c: Counter, n: u64) {
        (**self).inc_by(c, n);
    }
    #[inline(always)]
    fn record_us(&self, h: Hist, micros: u64) {
        (**self).record_us(h, micros);
    }
    #[inline(always)]
    fn set_max(&self, g: Gauge, v: u64) {
        (**self).set_max(g, v);
    }
}

impl Registry {
    /// One counter's value (for tests that check a call site through a local registry).
    pub fn counter(&self, c: Counter) -> u64 {
        self.counters[c.index()].load(Ordering::Relaxed)
    }

    /// One gauge's value.
    pub fn gauge(&self, g: Gauge) -> u64 {
        self.gauges[g.index()].load(Ordering::Relaxed)
    }

    /// One histogram's summary.
    pub fn hist(&self, h: Hist) -> HistSnapshot {
        self.hists[h.index()].snapshot(h.name())
    }
}

#[cfg(feature = "enabled")]
static REGISTRY: Registry = Registry::new();

/// Add one to a counter. A no-op unless the `enabled` feature is on.
#[inline(always)]
pub fn inc(c: Counter) {
    #[cfg(feature = "enabled")]
    REGISTRY.inc(c);
    #[cfg(not(feature = "enabled"))]
    let _ = c;
}

/// Add `n` to a counter. A no-op unless the `enabled` feature is on.
#[inline(always)]
pub fn inc_by(c: Counter, n: u64) {
    #[cfg(feature = "enabled")]
    REGISTRY.inc_by(c, n);
    #[cfg(not(feature = "enabled"))]
    let _ = (c, n);
}

/// Record a histogram sample in microseconds. A no-op unless the `enabled` feature is on.
#[inline(always)]
pub fn record_us(h: Hist, micros: u64) {
    #[cfg(feature = "enabled")]
    REGISTRY.record_us(h, micros);
    #[cfg(not(feature = "enabled"))]
    let _ = (h, micros);
}

/// Keep the largest value seen since the last reset. A no-op unless the `enabled` feature is on.
#[inline(always)]
pub fn set_max(g: Gauge, v: u64) {
    #[cfg(feature = "enabled")]
    REGISTRY.set_max(g, v);
    #[cfg(not(feature = "enabled"))]
    let _ = (g, v);
}

/// Zero every counter, gauge and histogram. Call it only when no samples are in flight. A
/// no-op unless the `enabled` feature is on.
#[inline(always)]
pub fn reset() {
    #[cfg(feature = "enabled")]
    REGISTRY.reset();
}

/// A copy of every value. Without the `enabled` feature: `enabled` false and empty lists.
#[inline(always)]
pub fn snapshot() -> Snapshot {
    #[cfg(feature = "enabled")]
    return REGISTRY.snapshot();
    #[cfg(not(feature = "enabled"))]
    Snapshot {
        enabled: false,
        counters: Vec::new(),
        gauges: Vec::new(),
        hists: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counter(s: &Snapshot, name: &str) -> u64 {
        s.counters.iter().find(|(n, _)| *n == name).unwrap().1
    }

    fn hist(r: &Registry, h: Hist) -> HistSnapshot {
        r.snapshot().hists[h.index()]
    }

    #[test]
    fn inc_and_inc_by_add_up() {
        let r = Registry::new();
        r.inc(Counter::TomlParse);
        r.inc(Counter::TomlParse);
        r.inc_by(Counter::TomlParse, 5);
        r.inc_by(Counter::DirRead, 3);
        let s = r.snapshot();
        assert_eq!(counter(&s, "toml_parses"), 7);
        assert_eq!(counter(&s, "dir_reads"), 3);
        assert_eq!(counter(&s, "herdr_spawns"), 0);
    }

    #[test]
    fn set_max_keeps_the_largest() {
        let r = Registry::new();
        r.set_max(Gauge::SubscribersPeak, 4);
        r.set_max(Gauge::SubscribersPeak, 9);
        r.set_max(Gauge::SubscribersPeak, 2);
        assert_eq!(
            r.snapshot().gauges,
            [("subscribers_peak", 9), ("recovery_final_cap", 0)]
        );
    }

    #[test]
    fn reset_zeroes_counters_gauges_and_hists() {
        let r = Registry::new();
        r.inc_by(Counter::EventsSent, 10);
        r.set_max(Gauge::SubscribersPeak, 3);
        r.record_us(Hist::PumpVisible, 500);
        r.reset();
        let s = r.snapshot();
        assert!(s.counters.iter().all(|(_, v)| *v == 0));
        assert!(s.gauges.iter().all(|(_, v)| *v == 0));
        assert!(s.hists.iter().all(|h| h.n == 0
            && h.mean_us == 0
            && h.p50_us == 0
            && h.p95_us == 0
            && h.max_us == 0));
        // The buckets are zeroed too: a fresh sample is the only one.
        r.record_us(Hist::PumpVisible, 7);
        assert_eq!(hist(&r, Hist::PumpVisible).n, 1);
        assert_eq!(hist(&r, Hist::PumpVisible).p95_us, 7);
    }

    #[test]
    fn histogram_buckets_1_2_3_1000_and_u64_max() {
        let r = Registry::new();
        for v in [1, 2, 3, 1000, u64::MAX] {
            r.record_us(Hist::WorkerQueueWait, v);
        }
        let h = &r.hists[Hist::WorkerQueueWait.index()];
        let at = |i: usize| h.buckets[i].load(Ordering::Relaxed);
        assert_eq!(at(0), 1, "1 is in [1, 2)");
        assert_eq!(at(1), 2, "2 and 3 are in [2, 4)");
        assert_eq!(at(9), 1, "1000 is in [512, 1024)");
        assert_eq!(at(31), 1, "u64::MAX lands in the last bucket");
        let total: u64 = (0..BUCKETS).map(at).sum();
        assert_eq!(total, 5);
        let s = hist(&r, Hist::WorkerQueueWait);
        assert_eq!(s.n, 5);
        assert_eq!(s.max_us, u64::MAX);
        // The huge sample adds only the cap to the sum, so the mean cannot wrap.
        assert_eq!(s.mean_us, (1 + 2 + 3 + 1000 + SUM_SAMPLE_CAP_US) / 5);
        // A zero sample counts in the first bucket.
        r.record_us(Hist::PumpHidden, 0);
        let z = &r.hists[Hist::PumpHidden.index()];
        assert_eq!(z.buckets[0].load(Ordering::Relaxed), 1);
    }

    #[test]
    fn percentile_is_bucket_upper_bound_clamped_to_max() {
        let r = Registry::new();
        // Empty: everything is zero.
        let empty = hist(&r, Hist::PumpVisible);
        assert_eq!(
            (empty.n, empty.p50_us, empty.p95_us, empty.max_us),
            (0, 0, 0, 0)
        );

        // One sample: the bucket's upper bound (1023) is clamped to the exact max.
        r.record_us(Hist::PumpVisible, 600);
        let one = hist(&r, Hist::PumpVisible);
        assert_eq!((one.p50_us, one.p95_us, one.max_us), (600, 600, 600));

        // 100 samples: 90 of 5 us (bucket [4, 8) -> 7), 10 of 5000 us (bucket [4096, 8192)).
        for _ in 0..90 {
            r.record_us(Hist::PumpHidden, 5);
        }
        for _ in 0..10 {
            r.record_us(Hist::PumpHidden, 5000);
        }
        let s = hist(&r, Hist::PumpHidden);
        assert_eq!(s.n, 100);
        assert_eq!(s.p50_us, 7, "upper bound of the bucket holding rank 50");
        // rank 95 is in the slow bucket: its upper bound 8191 clamps to the max, 5000.
        assert_eq!(s.p95_us, 5000);
        assert_eq!(s.max_us, 5000);
        assert!(s.p50_us >= 5, "never below the truth");
    }

    #[test]
    fn all_arrays_are_complete_and_names_unique_snake_case() {
        fn check(names: Vec<&'static str>, count: usize, variants: usize) {
            assert_eq!(count, variants);
            assert_eq!(names.len(), variants);
            let mut sorted = names.clone();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), names.len(), "names are unique");
            for n in names {
                assert!(
                    !n.is_empty()
                        && n.bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                    "{n} is snake_case"
                );
            }
        }
        // The variant counts are written out so a new variant missing from `ALL` fails here.
        check(
            Counter::ALL.iter().map(|c| c.name()).collect(),
            Counter::COUNT,
            12,
        );
        check(Hist::ALL.iter().map(|c| c.name()).collect(), Hist::COUNT, 5);
        check(
            Gauge::ALL.iter().map(|c| c.name()).collect(),
            Gauge::COUNT,
            2,
        );
        for (i, c) in Counter::ALL.iter().enumerate() {
            assert_eq!(c.index(), i, "ALL is in declaration order");
        }
    }

    #[test]
    fn snapshot_counter_looks_a_counter_up_by_name() {
        let r = Registry::new();
        r.inc_by(Counter::SqliteOpen, 3);
        let s = r.snapshot();
        assert_eq!(s.counter("sqlite_opens"), Some(3));
        assert_eq!(s.counter("herdr_spawns"), Some(0));
        assert_eq!(s.counter("no_such_counter"), None);
    }

    #[test]
    fn snapshot_gauge_is_none_when_unknown_and_the_max_after_set_max() {
        let r = Registry::new();
        assert_eq!(r.snapshot().gauge("no_such_gauge"), None);
        assert_eq!(r.snapshot().gauge("recovery_final_cap"), Some(0));
        r.set_max(Gauge::RecoveryFinalCap, 3);
        r.set_max(Gauge::RecoveryFinalCap, 6);
        r.set_max(Gauge::RecoveryFinalCap, 4);
        let s = r.snapshot();
        assert_eq!(s.gauge("recovery_final_cap"), Some(6));
        assert_eq!(s.gauge("subscribers_peak"), Some(0));
        // A snapshot from a build without `enabled` has no gauges at all.
        let off = Snapshot {
            enabled: false,
            counters: Vec::new(),
            gauges: Vec::new(),
            hists: Vec::new(),
        };
        assert_eq!(off.gauge("recovery_final_cap"), None);
    }

    #[test]
    fn snapshot_lists_counters_in_declaration_order() {
        let r = Registry::new();
        let s = r.snapshot();
        assert!(s.enabled);
        let names: Vec<_> = s.counters.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            [
                "herdr_spawns",
                "sqlite_opens",
                "toml_parses",
                "dir_reads",
                "discover_walks",
                "events_sent",
                "event_deliveries",
                "pane_wakes",
                "rows_painted",
                "rows_rebuilt",
                "glyphs_painted",
                "link_row_scans",
            ]
        );
        let hists: Vec<_> = s.hists.iter().map(|h| h.name).collect();
        assert_eq!(
            hists,
            [
                "worker_queue_wait_us",
                "pump_visible_us",
                "pump_hidden_us",
                "stream_send_lock_wait_us",
                "stream_reader_lock_wait_us",
            ]
        );
    }

    #[cfg(not(feature = "enabled"))]
    #[test]
    fn stub_snapshot_is_empty_and_disabled() {
        inc(Counter::EventsSent);
        record_us(Hist::PumpVisible, 10);
        set_max(Gauge::SubscribersPeak, 3);
        reset();
        let s = snapshot();
        assert!(!s.enabled);
        assert!(s.counters.is_empty() && s.gauges.is_empty() && s.hists.is_empty());
    }

    #[cfg(feature = "enabled")]
    #[test]
    fn enabled_snapshot_lists_every_slot() {
        // Reads only: the global is shared by every test thread, so nothing here writes it.
        let s = snapshot();
        assert!(s.enabled);
        assert_eq!(s.counters.len(), Counter::COUNT);
        assert_eq!(s.gauges.len(), Gauge::COUNT);
        assert_eq!(s.hists.len(), Hist::COUNT);
    }

    #[test]
    fn a_registry_probe_records_and_reads_back_by_slot() {
        fn site(p: impl Probe) {
            p.inc(Counter::DirRead);
            p.inc_by(Counter::DirRead, 2);
            p.set_max(Gauge::SubscribersPeak, 4);
            p.record_us(Hist::PumpHidden, 9);
        }
        let r = Registry::new();
        site(&r);
        const { assert!(<&Registry as Probe>::ACTIVE) };
        assert_eq!(r.counter(Counter::DirRead), 3);
        assert_eq!(r.gauge(Gauge::SubscribersPeak), 4);
        assert_eq!(r.hist(Hist::PumpHidden).n, 1);
        assert_eq!(<Global as Probe>::ACTIVE, ENABLED);
    }

    #[test]
    fn zone_macro_compiles_in_both_forms() {
        fn measured() -> u32 {
            crate::zone!("test.measured");
            41 + 1
        }
        init_tracing();
        assert_eq!(measured(), 42);
    }

    #[test]
    fn init_tracing_is_callable_in_every_feature_set() {
        init_tracing();
    }
}
