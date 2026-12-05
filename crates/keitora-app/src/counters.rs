//! Render counters: every group, rail and terminal pane render, for the perf runs (`--features perf`)
//! and the render-count tests; and the attention notifications the app posted, for the
//! home's session run. Plain builds compile them out, so a render costs no atomic
//! increment there.
//!
//! Also the perf reports' `counters` object ([`probe_json`]): the process-wide registry of
//! backend and paint counters, histograms and gauges (`keitora-probe-counters`).

#[cfg(any(test, feature = "perf"))]
mod imp {
    use std::sync::atomic::{AtomicU64, Ordering};

    static GROUP_RENDERS: AtomicU64 = AtomicU64::new(0);
    static RAIL_RENDERS: AtomicU64 = AtomicU64::new(0);
    static PANE_RENDERS: AtomicU64 = AtomicU64::new(0);

    pub fn group_rendered() {
        GROUP_RENDERS.fetch_add(1, Ordering::Relaxed);
    }

    pub fn rail_rendered() {
        RAIL_RENDERS.fetch_add(1, Ordering::Relaxed);
    }

    pub fn pane_rendered() {
        PANE_RENDERS.fetch_add(1, Ordering::Relaxed);
    }

    /// Terminal pane renders since the process started (no perf run reads it yet).
    #[cfg(test)]
    pub fn pane_renders() -> u64 {
        PANE_RENDERS.load(Ordering::Relaxed)
    }

    /// Group view renders since the process started.
    pub fn group_renders() -> u64 {
        GROUP_RENDERS.load(Ordering::Relaxed)
    }

    /// Rail (root view) renders since the process started: one per drawn frame that had
    /// any view to re-render.
    pub fn rail_renders() -> u64 {
        RAIL_RENDERS.load(Ordering::Relaxed)
    }

    /// One OS notification the app posted (what it asked the platform to show, not that
    /// the OS showed it).
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Posted {
        pub tag: String,
        pub title: String,
        /// For a project that isn't the active one.
        pub background: bool,
    }

    static POSTED: std::sync::Mutex<Vec<Posted>> = std::sync::Mutex::new(Vec::new());

    pub fn notification_posted(p: Posted) {
        POSTED.lock().unwrap_or_else(|e| e.into_inner()).push(p);
    }

    /// Every post with `tag`, oldest first. Tests run in parallel and share the record,
    /// so a reader only ever asks for a tag of its own.
    pub fn notifications_posted(tag: &str) -> Vec<Posted> {
        let posted = POSTED.lock().unwrap_or_else(|e| e.into_inner());
        posted.iter().filter(|p| p.tag == tag).cloned().collect()
    }
}

#[cfg(any(test, feature = "perf"))]
pub use imp::*;

/// The registry now, as a report's `counters` object, with `since` (`"process_start"` or
/// `"window_start"`) saying when it was last reset. `{"enabled": false}` in a build without
/// the registry.
#[cfg(any(test, feature = "perf"))]
pub fn probe_json(since: &str) -> serde_json::Value {
    snapshot_json(&keitora_probe_counters::snapshot(), since)
}

/// [`probe_json`] of a given snapshot. Histogram percentiles are bucket upper bounds
/// (within a factor of two, never below the truth); `max` is exact.
#[cfg(any(test, feature = "perf"))]
fn snapshot_json(s: &keitora_probe_counters::Snapshot, since: &str) -> serde_json::Value {
    use serde_json::{json, Map, Value};
    if !s.enabled {
        return json!({ "enabled": false });
    }
    let mut m = Map::new();
    m.insert("enabled".into(), json!(true));
    m.insert("since".into(), json!(since));
    for (name, v) in &s.counters {
        m.insert((*name).into(), json!(v));
    }
    for (name, v) in &s.gauges {
        m.insert((*name).into(), json!(v));
    }
    let deliveries = s
        .counters
        .iter()
        .find(|(n, _)| *n == "event_deliveries")
        .map_or(0, |(_, v)| *v);
    let peak = s
        .gauges
        .iter()
        .find(|(n, _)| *n == "subscribers_peak")
        .map_or(0, |(_, v)| *v);
    let per = deliveries as f64 / peak.max(1) as f64;
    m.insert(
        "events_per_subscriber".into(),
        json!((per * 100.0).round() / 100.0),
    );
    let hist: Map<String, Value> = s
        .hists
        .iter()
        .map(|h| {
            (
                h.name.to_string(),
                json!({ "n": h.n, "mean": h.mean_us, "p50": h.p50_us, "p95": h.p95_us, "max": h.max_us }),
            )
        })
        .collect();
    m.insert("hist".into(), Value::Object(hist));
    Value::Object(m)
}

#[cfg(not(any(test, feature = "perf")))]
#[inline(always)]
pub fn group_rendered() {}

#[cfg(not(any(test, feature = "perf")))]
#[inline(always)]
pub fn rail_rendered() {}

#[cfg(not(any(test, feature = "perf")))]
#[inline(always)]
pub fn pane_rendered() {}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_probe_counters::{Counter, Gauge, Hist, Registry};

    #[test]
    fn probe_json_has_every_key() {
        let r = Registry::new();
        r.inc_by(Counter::EventDeliveries, 10);
        r.set_max(Gauge::SubscribersPeak, 3);
        r.inc(Counter::LinkRowScan);
        r.record_us(Hist::WorkerQueueWait, 600);
        let v = snapshot_json(&r.snapshot(), "window_start");
        assert_eq!(v["enabled"], true);
        assert_eq!(v["since"], "window_start");
        for key in [
            "herdr_spawns",
            "sqlite_opens",
            "toml_parses",
            "dir_reads",
            "discover_walks",
            "events_sent",
            "event_deliveries",
            "subscribers_peak",
            "pane_wakes",
            "rows_painted",
            "rows_rebuilt",
            "glyphs_painted",
            "link_row_scans",
        ] {
            assert!(v[key].is_u64(), "{key}: {v}");
        }
        assert_eq!(v["link_row_scans"], 1);
        // 10 / 3, to two decimals.
        assert_eq!(v["events_per_subscriber"], 3.33);
        for h in [
            "worker_queue_wait_us",
            "pump_visible_us",
            "pump_hidden_us",
            "stream_send_lock_wait_us",
            "stream_reader_lock_wait_us",
        ] {
            for k in ["n", "mean", "p50", "p95", "max"] {
                assert!(v["hist"][h][k].is_u64(), "{h}.{k}: {v}");
            }
        }
        assert_eq!(v["hist"]["worker_queue_wait_us"]["max"], 600);
        // No subscribers yet: divided by one, not by zero.
        assert_eq!(
            snapshot_json(&Registry::new().snapshot(), "process_start")["events_per_subscriber"],
            0.0
        );
    }

    #[test]
    fn probe_json_disabled_shape() {
        let off = keitora_probe_counters::Snapshot {
            enabled: false,
            counters: Vec::new(),
            gauges: Vec::new(),
            hists: Vec::new(),
        };
        assert_eq!(
            snapshot_json(&off, "process_start"),
            serde_json::json!({ "enabled": false })
        );
        // The live object says whether this build has the registry.
        assert_eq!(
            probe_json("process_start")["enabled"],
            keitora_probe_counters::ENABLED
        );
    }

    #[test]
    fn renders_count_up() {
        let (g, r, p) = (group_renders(), rail_renders(), pane_renders());
        group_rendered();
        rail_rendered();
        pane_rendered();
        assert!(group_renders() > g && rail_renders() > r && pane_renders() > p);
    }

    #[test]
    fn posts_are_kept_by_tag() {
        let post = |tag: &str, n: usize| Posted {
            tag: tag.into(),
            title: format!("t{n}"),
            background: n == 0,
        };
        notification_posted(post("counters-test-a", 0));
        notification_posted(post("counters-test-b", 0));
        notification_posted(post("counters-test-a", 1));
        assert_eq!(
            notifications_posted("counters-test-a"),
            [post("counters-test-a", 0), post("counters-test-a", 1)]
        );
        assert_eq!(notifications_posted("counters-test-b").len(), 1);
        assert!(notifications_posted("counters-test-none").is_empty());
    }
}
