//! `tools/keitora-perf/baselines.json`: one value per suite and metric, with where it
//! came from.
//!
//! ```json
//! { "about": "...", "threshold_pct": 10,
//!   "suites": { "board": { "tasks_changed.draw.p50_ms":
//!       { "value": 2.608, "source": "perf-board.json summary" } } } }
//! ```
//!
//! Anything else in an entry (a `historical` value, a `note`) is kept as it is
//! when the entry is updated.

use serde_json::{json, Map, Value};

/// The committed baselines file, relative to the repo root.
pub const BASELINES_PATH: &str = "tools/keitora-perf/baselines.json";

#[derive(Clone, Debug, PartialEq)]
pub struct Baselines {
    doc: Value,
}

impl Baselines {
    pub fn parse(text: &str) -> Result<Self, String> {
        let doc: Value = serde_json::from_str(text).map_err(|e| format!("baselines.json: {e}"))?;
        if !doc.get("suites").is_some_and(Value::is_object) {
            return Err("baselines.json: no \"suites\" object".into());
        }
        Ok(Self { doc })
    }

    /// An empty file, for a first `--update-baselines`.
    pub fn empty() -> Self {
        Self {
            doc: json!({ "suites": {} }),
        }
    }

    pub fn value(&self, suite: &str, metric: &str) -> Option<f64> {
        self.doc["suites"]
            .get(suite)?
            .get(metric)?
            .get("value")?
            .as_f64()
    }

    /// Set `suite`'s `metric` to `value` from `source`, keeping the entry's other
    /// fields.
    pub fn set(&mut self, suite: &str, metric: &str, value: f64, source: &str) {
        let suites = self.doc["suites"]
            .as_object_mut()
            .expect("checked in parse");
        let entries = suites
            .entry(suite.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entries.is_object() {
            *entries = Value::Object(Map::new());
        }
        let entry = entries
            .as_object_mut()
            .expect("an object")
            .entry(metric.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        let entry = entry.as_object_mut().expect("an object");
        entry.insert("value".into(), json!(round(value)));
        entry.insert("source".into(), json!(source));
    }

    /// The memory definition (a report's `memory_source`) `suite`'s `metric` was measured
    /// with, when its entry records one.
    pub fn memory_source(&self, suite: &str, metric: &str) -> Option<&str> {
        self.doc["suites"]
            .get(suite)?
            .get(metric)?
            .get("memory_source")?
            .as_str()
    }

    /// Record the memory definition of `suite`'s `metric` (an entry [`Self::set`] made).
    pub fn set_memory_source(&mut self, suite: &str, metric: &str, source: &str) {
        if let Some(entry) = self.doc["suites"]
            .get_mut(suite)
            .and_then(|s| s.get_mut(metric))
            .and_then(Value::as_object_mut)
        {
            entry.insert("memory_source".into(), json!(source));
        }
    }

    /// The machine the values were measured on.
    pub fn machine(&self) -> Option<Machine> {
        let m = self.doc.get("machine")?;
        Some(Machine {
            logical_cpus: m.get("logical_cpus")?.as_u64()?,
            refresh_interval_ms: m.get("refresh_interval_ms")?.as_f64()?,
        })
    }

    pub fn set_machine(&mut self, m: Machine) {
        self.doc["machine"] = json!({
            "logical_cpus": m.logical_cpus,
            "refresh_interval_ms": round(m.refresh_interval_ms),
        });
    }

    pub fn to_pretty(&self) -> String {
        serde_json::to_string_pretty(&self.doc).unwrap_or_default() + "\n"
    }
}

/// What the numbers depend on beyond the code: frame pacing follows the display's
/// refresh interval, and CPU shares the cores.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Machine {
    pub logical_cpus: u64,
    pub refresh_interval_ms: f64,
}

impl Machine {
    /// Whether baselines from `self` can judge a run on `other` (refresh intervals
    /// within 2%: 4.167 and 4.166 ms are the same 240 Hz display).
    pub fn matches(&self, other: &Machine) -> bool {
        self.logical_cpus == other.logical_cpus
            && (self.refresh_interval_ms - other.refresh_interval_ms).abs()
                <= self.refresh_interval_ms * 0.02
    }
}

fn describe(cpus: u64, refresh: Option<f64>) -> String {
    match refresh {
        Some(r) => format!("{cpus} CPUs, {r} ms refresh"),
        None => format!("{cpus} CPUs, unknown refresh"),
    }
}

/// Whether baselines recorded on `base` may judge a run on this machine: `cpus`
/// logical CPUs and, if a run reported a real one, the display's `refresh` interval.
/// The CPUs are always compared. An unknown refresh interval can't be compared, so it
/// is judged on the CPUs alone and `Ok(Some(warning))` says so; it never skips the
/// check.
pub fn check_machine(
    base: Option<Machine>,
    cpus: u64,
    refresh: Option<f64>,
) -> Result<Option<String>, String> {
    let Some(base) = base else {
        return Ok(None);
    };
    let mismatch = || {
        format!(
            "the baselines are from another machine ({}) than this one ({}): run with --update-baselines for a local baseline",
            describe(base.logical_cpus, Some(base.refresh_interval_ms)),
            describe(cpus, refresh),
        )
    };
    let Some(refresh) = refresh else {
        if base.logical_cpus != cpus {
            return Err(mismatch());
        }
        return Ok(Some(
            "no run reported the display's refresh interval, so the machine check compared the CPUs only"
                .into(),
        ));
    };
    let now = Machine {
        logical_cpus: cpus,
        refresh_interval_ms: refresh,
    };
    if base.matches(&now) {
        Ok(None)
    } else {
        Err(mismatch())
    }
}

/// The machine fingerprint an update writes. The file has one fingerprint for every
/// suite, so only an update of every suite may replace it. A partial update
/// (`--only`) keeps the file's fingerprint, and refuses when this machine doesn't
/// match it: its values would otherwise sit beside other suites' values from another
/// machine under one label. A file without a fingerprint takes this machine's, when a
/// run reported a real refresh interval.
pub fn machine_for_update(
    base: Option<Machine>,
    cpus: u64,
    refresh: Option<f64>,
    every_suite: bool,
) -> Result<Option<Machine>, String> {
    let now = refresh.map(|r| Machine {
        logical_cpus: cpus,
        refresh_interval_ms: r,
    });
    if every_suite {
        return match now {
            Some(m) => Ok(Some(m)),
            None => Err(
                "no run reported the display's refresh interval, so the baselines can't record this machine"
                    .into(),
            ),
        };
    }
    match base {
        None => Ok(now),
        Some(b) => match check_machine(Some(b), cpus, refresh) {
            Ok(_) => Ok(Some(b)),
            Err(_) => Err(format!(
                "a partial --update-baselines can't mix machines: the file is from {}, this machine is {}; update every suite (no --only) to re-baseline here",
                describe(b.logical_cpus, Some(b.refresh_interval_ms)),
                describe(cpus, refresh),
            )),
        },
    }
}

/// Three decimals: the reports' own precision.
fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = r#"{
      "about": "a",
      "threshold_pct": 10,
      "suites": {
        "board": {
          "tasks_changed.draw.p50_ms": { "value": 2.608, "source": "perf-board.json", "historical": 2.0 }
        }
      }
    }"#;

    #[test]
    fn values_are_read_by_suite_and_metric() {
        let b = Baselines::parse(DOC).unwrap();
        assert_eq!(b.value("board", "tasks_changed.draw.p50_ms"), Some(2.608));
        assert_eq!(b.value("board", "nope"), None);
        assert_eq!(b.value("nope", "tasks_changed.draw.p50_ms"), None);
    }

    #[test]
    fn a_file_without_suites_is_refused() {
        assert!(Baselines::parse("{}").is_err());
        assert!(Baselines::parse("not json").is_err());
    }

    #[test]
    fn an_update_replaces_value_and_source_and_keeps_the_rest() {
        let mut b = Baselines::parse(DOC).unwrap();
        b.set(
            "board",
            "tasks_changed.draw.p50_ms",
            2.71234,
            "keitora-perf abc1234",
        );
        let v: Value = serde_json::from_str(&b.to_pretty()).unwrap();
        let e = &v["suites"]["board"]["tasks_changed.draw.p50_ms"];
        assert_eq!(e["value"], json!(2.712));
        assert_eq!(e["source"], json!("keitora-perf abc1234"));
        assert_eq!(e["historical"], json!(2.0));
        assert_eq!(v["about"], json!("a"));
    }

    #[test]
    fn the_machine_round_trips_and_matches_on_cpus_and_refresh() {
        let mut b = Baselines::empty();
        assert_eq!(b.machine(), None);
        let m = Machine {
            logical_cpus: 32,
            refresh_interval_ms: 4.167,
        };
        b.set_machine(m);
        assert_eq!(Baselines::parse(&b.to_pretty()).unwrap().machine(), Some(m));
        let same = Machine {
            refresh_interval_ms: 4.166,
            ..m
        };
        assert!(m.matches(&same));
        let sixty = Machine {
            refresh_interval_ms: 16.667,
            ..m
        };
        assert!(!m.matches(&sixty));
        let fewer = Machine {
            logical_cpus: 8,
            ..m
        };
        assert!(!m.matches(&fewer));
    }

    const M32: Machine = Machine {
        logical_cpus: 32,
        refresh_interval_ms: 4.167,
    };

    #[test]
    fn the_machine_check_always_compares_cpus() {
        assert_eq!(check_machine(None, 8, None), Ok(None));
        assert_eq!(check_machine(Some(M32), 32, Some(4.166)), Ok(None));
        assert!(check_machine(Some(M32), 32, Some(16.667)).is_err());
        // An unknown refresh interval still compares the CPUs.
        let e = check_machine(Some(M32), 8, None).unwrap_err();
        assert!(e.contains("8 CPUs, unknown refresh"), "{e}");
        let warn = check_machine(Some(M32), 32, None).unwrap();
        assert!(warn.unwrap().contains("CPUs only"));
    }

    #[test]
    fn only_a_full_update_replaces_the_fingerprint() {
        let other = Some(16.667);
        assert_eq!(
            machine_for_update(Some(M32), 8, other, true),
            Ok(Some(Machine {
                logical_cpus: 8,
                refresh_interval_ms: 16.667
            }))
        );
        assert!(machine_for_update(Some(M32), 32, None, true).is_err());
        // A partial update on another machine is refused, not relabelled.
        let e = machine_for_update(Some(M32), 8, other, false).unwrap_err();
        assert!(e.contains("partial"), "{e}");
        assert!(machine_for_update(Some(M32), 32, other, false).is_err());
        // On the same machine it keeps the file's fingerprint.
        assert_eq!(
            machine_for_update(Some(M32), 32, Some(4.166), false),
            Ok(Some(M32))
        );
        assert_eq!(
            machine_for_update(Some(M32), 32, None, false),
            Ok(Some(M32))
        );
        // A file without one takes this machine's, if it is known.
        assert_eq!(
            machine_for_update(None, 32, Some(4.167), false),
            Ok(Some(M32))
        );
        assert_eq!(machine_for_update(None, 32, None, false), Ok(None));
    }

    #[test]
    fn an_update_adds_new_suites_and_metrics() {
        let mut b = Baselines::empty();
        b.set("rail-drag", "draw.p50_ms", 1.5, "s");
        assert_eq!(b.value("rail-drag", "draw.p50_ms"), Some(1.5));
        let again = Baselines::parse(&b.to_pretty()).unwrap();
        assert_eq!(again, b);
    }
}
