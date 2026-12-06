//! Startup phases: named stamps of the process's age on the way to the first frame
//! (`main`, the platform, GPUI's init, fonts, theme, backend, window, first render,
//! loaded, first frame), so the startup reports can say where the time goes. They are
//! taken on the same clock as `startup.first_frame_ms` (process creation, through
//! `proc_stats::since_start`) and reported under `startup.phases`.
//!
//! Perf builds (and tests) record them; plain builds compile every stamp to nothing.

#[cfg(any(test, feature = "perf"))]
mod imp {
    use std::sync::Mutex;
    use std::time::Duration;

    use serde_json::{Map, Value};

    use crate::proc_stats;

    /// `d` in milliseconds, to the microsecond.
    fn ms_f64(d: Duration) -> f64 {
        keitora_probe::round_ms(keitora_probe::duration_ms(d), 3)
    }

    /// The stamps so far, in the order they were taken.
    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct Phases(Vec<(&'static str, Duration)>);

    impl Phases {
        pub const fn new() -> Self {
            Phases(Vec::new())
        }

        /// Record `name` at `age`. A name stamped again keeps its first stamp, so a stamp
        /// in a render or a loop marks the first time only.
        pub fn record(&mut self, name: &'static str, age: Duration) {
            if !self.has(name) {
                self.0.push((name, age));
            }
        }

        pub fn has(&self, name: &str) -> bool {
            self.0.iter().any(|(n, _)| *n == name)
        }

        /// An object of milliseconds, in stamp order.
        pub fn json(&self) -> Value {
            let mut m = Map::new();
            for (name, age) in &self.0 {
                m.insert((*name).to_string(), Value::from(ms_f64(*age)));
            }
            Value::Object(m)
        }
    }

    static PHASES: Mutex<Phases> = Mutex::new(Phases::new());

    /// Stamp `name` at `age` (an age already taken for a report field, so the two
    /// agree), or not at all when the clock couldn't be read.
    pub fn stamp_at(name: &'static str, age: Option<Duration>) {
        if let (Some(age), Ok(mut p)) = (age, PHASES.lock()) {
            p.record(name, age);
        }
    }

    /// Stamp `name` now. A name already stamped returns before reading the clock, so a
    /// stamp in a render costs a lock and a short scan after its first time.
    pub fn stamp(name: &'static str) {
        let Ok(mut p) = PHASES.lock() else {
            return;
        };
        if p.has(name) {
            return;
        }
        if let Some(age) = proc_stats::since_start() {
            p.record(name, age);
        }
    }

    /// Stamp the first render of the window's root view, whichever view is the root (the
    /// rail or the focus shell). It runs in every root render, so after the first time
    /// it costs one atomic load, not a lock.
    pub fn stamp_first_root_render() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static DONE: AtomicBool = AtomicBool::new(false);
        if DONE.load(Ordering::Relaxed) {
            return;
        }
        DONE.store(true, Ordering::Relaxed);
        stamp("first_root_render");
    }

    /// What opening the status file cost the thread that opened it: its end stamp minus its
    /// start stamp in `phases` (a `startup.phases` object), in milliseconds. `None` unless
    /// both stamps are there.
    pub fn status_publisher_open_ms(phases: &Value) -> Option<f64> {
        let start = at(phases, "status_publisher_open_start")?;
        let end = at(phases, "status_publisher_open")?;
        Some(span_ms(start, end))
    }

    /// How long after the live backend opened the first frame was drawn: `first_frame_ms`
    /// minus the `live_open` stamp in `phases`, in milliseconds. `None` without `live_open`.
    pub fn first_frame_after_live_open_ms(first_frame_ms: f64, phases: &Value) -> Option<f64> {
        Some(span_ms(at(phases, "live_open")?, first_frame_ms))
    }

    /// The stamp `key` in `phases` (a `startup.phases` object), if present.
    fn at(phases: &Value, key: &str) -> Option<f64> {
        phases.get(key).and_then(Value::as_f64)
    }

    /// `end - start` in milliseconds, rounded to three decimals.
    fn span_ms(start: f64, end: f64) -> f64 {
        ((end - start) * 1000.0).round() / 1000.0
    }

    /// Every stamp so far, as `startup.phases` reports them.
    pub fn json() -> Value {
        PHASES
            .lock()
            .map(|p| p.json())
            .unwrap_or_else(|_| Value::Object(Map::new()))
    }
}

#[cfg(any(test, feature = "perf"))]
pub use imp::*;

#[cfg(not(any(test, feature = "perf")))]
mod imp {
    #[inline(always)]
    pub fn stamp(_: &'static str) {}

    #[inline(always)]
    pub fn stamp_first_root_render() {}
}

#[cfg(not(any(test, feature = "perf")))]
pub use imp::{stamp, stamp_first_root_render};

/// Stamp a phase in the middle of a builder chain (`.stamped("platform_ready")`),
/// passing the value through.
pub trait Stamped: Sized {
    fn stamped(self, name: &'static str) -> Self {
        stamp(name);
        self
    }
}

impl<T> Stamped for T {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Whether a stamp taken now is recorded: only where the process's age can be read
    /// (Windows and a Mac); elsewhere a stamp is skipped, as in [`stamp_at`].
    fn clock_reads() -> bool {
        crate::proc_stats::since_start().is_some()
    }

    #[test]
    fn the_first_root_render_is_stamped_once() {
        stamp_first_root_render();
        let first = json()["first_root_render"].clone();
        assert_eq!(first.is_number(), clock_reads(), "{first}");
        stamp_first_root_render();
        assert_eq!(json()["first_root_render"], first);
    }

    #[test]
    fn startup_status_publisher_open_ms_derived_only_when_both_stamps_exist() {
        let both = serde_json::json!({
            "main": 1.0,
            "status_publisher_open_start": 40.25,
            "status_publisher_open": 52.5,
        });
        assert_eq!(status_publisher_open_ms(&both), Some(12.25));
        let start_only = serde_json::json!({ "status_publisher_open_start": 40.0 });
        assert_eq!(status_publisher_open_ms(&start_only), None);
        let end_only = serde_json::json!({ "status_publisher_open": 40.0 });
        assert_eq!(status_publisher_open_ms(&end_only), None);
        assert_eq!(status_publisher_open_ms(&serde_json::json!({})), None);
    }

    #[test]
    fn first_frame_after_live_open_needs_the_live_open_stamp() {
        let phases = serde_json::json!({ "live_open": 100.25 });
        assert_eq!(first_frame_after_live_open_ms(350.5, &phases), Some(250.25));
        assert_eq!(
            first_frame_after_live_open_ms(350.5, &serde_json::json!({ "main": 1.0 })),
            None
        );
    }

    #[test]
    fn phases_keep_their_call_order() {
        let mut p = Phases::new();
        p.record("main", Duration::from_millis(5));
        p.record("fonts", Duration::from_millis(40));
        p.record("backend", Duration::from_millis(60));
        let keys: Vec<String> = p.json().as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["main", "fonts", "backend"]);
    }

    #[test]
    fn a_repeated_name_keeps_its_first_stamp() {
        let mut p = Phases::new();
        p.record("first_root_render", Duration::from_micros(120_500));
        p.record("loaded", Duration::from_millis(200));
        p.record("first_root_render", Duration::from_millis(300));
        assert!(p.has("loaded") && !p.has("first_frame"));
        assert_eq!(
            p.json(),
            serde_json::json!({ "first_root_render": 120.5, "loaded": 200.0 })
        );
    }

    #[test]
    fn the_json_text_is_in_stamp_order_not_sorted() {
        let mut p = Phases::new();
        p.record("window_opened", Duration::from_millis(1));
        p.record("first_frame", Duration::from_millis(2));
        p.record("after", Duration::from_millis(3));
        assert_eq!(
            p.json().to_string(),
            r#"{"window_opened":1.0,"first_frame":2.0,"after":3.0}"#
        );
    }

    #[test]
    fn a_chained_stamp_passes_its_value_through() {
        assert_eq!(41.stamped("test-only-chained"), 41);
        assert_eq!(json().get("test-only-chained").is_some(), clock_reads());
    }

    #[test]
    fn the_global_recorder_keeps_the_given_age() {
        stamp_at("test-only-phase", Some(Duration::from_millis(7)));
        stamp_at("test-only-unread", None);
        let all = json();
        assert_eq!(all["test-only-phase"], serde_json::json!(7.0));
        assert!(all.get("test-only-unread").is_none());
    }
}
