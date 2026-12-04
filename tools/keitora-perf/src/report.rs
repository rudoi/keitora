//! The table the harness prints: one row per metric, failures first.

use serde_json::Value;

use crate::baselines::Baselines;
use crate::gate::{delta_pct, judge, Verdict};
use crate::path::{lookup_value, Lookup};
use crate::suites::Metric;

/// One metric's outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub suite: String,
    pub metric: String,
    pub unit: &'static str,
    pub baseline: Option<f64>,
    pub median: Option<f64>,
    /// The per-run values the median came from.
    pub runs: Vec<f64>,
    /// How far apart the runs are, in percent of the median (`None` without runs).
    pub spread_pct: Option<f64>,
    pub verdict: Verdict,
    /// Whether the verdict can fail the harness.
    pub gated: bool,
    pub budget: Option<f64>,
    /// A report-only suite's row: whether its median is within its budget (`None` without
    /// a budget or a median, and for every row of a gated suite).
    pub budget_met: Option<bool>,
    /// The row of a report-only suite: no baseline, verdict `report` (or `OVER BUDGET`).
    pub report_only: bool,
}

/// Whether `median` is within `budget` (`median <= budget`); `None` when either is missing.
pub fn budget_met(budget: Option<f64>, median: Option<f64>) -> Option<bool> {
    Some(median? <= budget?)
}

impl Row {
    /// Judge `metric`'s `runs` (their median) against `baseline`.
    pub fn judge(
        suite: &str,
        metric: &Metric,
        baseline: Option<f64>,
        runs: Vec<f64>,
        threshold_pct: f64,
    ) -> Row {
        let median = crate::stats::median(&runs);
        Row {
            suite: suite.to_string(),
            metric: metric.path.clone(),
            unit: metric.unit.label(),
            baseline,
            median,
            verdict: judge(
                baseline,
                median,
                metric.better,
                metric.unit.floor(),
                threshold_pct,
            ),
            spread_pct: crate::stats::spread_pct(&runs),
            runs,
            gated: metric.gated,
            budget: metric.budget,
            budget_met: None,
            report_only: false,
        }
    }

    /// A metric every run reported as an explicit `null` (not measurable on this OS):
    /// shown as `n/a`, reported only.
    pub fn not_applicable(suite: &str, metric: &Metric, baseline: Option<f64>) -> Row {
        Row {
            suite: suite.to_string(),
            metric: metric.path.clone(),
            unit: metric.unit.label(),
            baseline,
            median: None,
            runs: Vec::new(),
            spread_pct: None,
            verdict: Verdict::NotApplicable,
            gated: false,
            budget: metric.budget,
            budget_met: None,
            report_only: false,
        }
    }

    /// A memory metric whose baseline used another memory definition: its runs are shown,
    /// reported only, and never compared with that baseline.
    pub fn source_changed(
        suite: &str,
        metric: &Metric,
        baseline: Option<f64>,
        runs: Vec<f64>,
    ) -> Row {
        Row {
            suite: suite.to_string(),
            metric: metric.path.clone(),
            unit: metric.unit.label(),
            baseline,
            median: crate::stats::median(&runs),
            spread_pct: crate::stats::spread_pct(&runs),
            runs,
            verdict: Verdict::SourceChanged,
            gated: false,
            budget: metric.budget,
            budget_met: None,
            report_only: false,
        }
    }

    /// This row as a report-only suite's: never gated, its budget judged.
    pub fn report_only(mut self) -> Row {
        self.report_only = true;
        self.gated = false;
        // Never baselined, so never compared.
        self.baseline = None;
        self.budget_met = budget_met(self.budget, self.median);
        self
    }

    /// Whether this row fails the harness: a gated regression or missing metric.
    pub fn fails(&self) -> bool {
        self.gated && self.verdict.fails()
    }

    /// The verdict column: the gate's word, an `info` note for an ungated row, or for a
    /// report-only row `report` (`OVER BUDGET` when its median is over its budget).
    pub fn verdict_text(&self) -> String {
        if self.report_only {
            return match self.budget_met {
                Some(false) => "OVER BUDGET".into(),
                _ => "report".into(),
            };
        }
        if self.gated {
            return self.verdict.label().to_string();
        }
        match self.verdict {
            Verdict::Regressed => "info: worse".into(),
            Verdict::Improved => "info: better".into(),
            Verdict::Pass => "info".into(),
            Verdict::New => "info: new".into(),
            Verdict::Missing => "info: missing".into(),
            Verdict::NotApplicable => "info: n/a".into(),
            Verdict::SourceChanged => "info: source changed, re-baseline".into(),
        }
    }
}

/// The memory definition the reports were measured with: the first top-level
/// `memory_source` among them.
pub fn memory_source(reports: &[Value]) -> Option<&str> {
    reports
        .iter()
        .find_map(|r| r.get("memory_source").and_then(Value::as_str))
}

/// Judge `metric` of `suite` over its runs' `reports`: an OS-optional metric every run
/// reported as `null` is `n/a`; a memory metric whose baseline recorded another memory
/// definition is "source changed" (not compared); anything else is the median of the
/// runs' numbers against the baseline.
pub fn judge_metric(
    suite: &str,
    metric: &Metric,
    reports: &[Value],
    baselines: &Baselines,
    threshold_pct: f64,
) -> Row {
    let found: Vec<Lookup> = reports
        .iter()
        .map(|r| lookup_value(r, &metric.path))
        .collect();
    let runs: Vec<f64> = found.iter().filter_map(|l| l.number()).collect();
    let baseline = baselines.value(suite, &metric.path);
    if metric.os_optional && runs.is_empty() && found.contains(&Lookup::Null) {
        return Row::not_applicable(suite, metric, baseline);
    }
    if metric.is_memory() {
        let was = baselines.memory_source(suite, &metric.path);
        if let (Some(was), Some(now)) = (was, memory_source(reports)) {
            if was != now {
                return Row::source_changed(suite, metric, baseline, runs);
            }
        }
    }
    Row::judge(suite, metric, baseline, runs, threshold_pct)
}

fn num(v: Option<f64>) -> String {
    match v {
        Some(v) if v.abs() >= 100.0 => format!("{v:.1}"),
        Some(v) => format!("{v:.3}"),
        None => "-".into(),
    }
}

/// The table, failures first (otherwise in the order given), and a closing
/// verdict line.
pub fn render(rows: &[Row], threshold_pct: f64) -> String {
    let mut sorted: Vec<&Row> = rows.iter().collect();
    sorted.sort_by_key(|r| !r.fails());
    let header = [
        "suite", "metric", "unit", "baseline", "median", "spread", "delta", "budget", "verdict",
    ];
    let cells: Vec<[String; 9]> = sorted
        .iter()
        .map(|r| {
            [
                r.suite.clone(),
                r.metric.clone(),
                r.unit.to_string(),
                num(r.baseline),
                if r.verdict == Verdict::NotApplicable {
                    "n/a".into()
                } else {
                    num(r.median)
                },
                r.spread_pct
                    .map(|p| format!("{p:.1}%"))
                    .unwrap_or_else(|| "-".into()),
                delta_pct(r.baseline, r.median)
                    .map(|d| format!("{d:+.1}%"))
                    .unwrap_or_else(|| "-".into()),
                match (r.budget, r.median) {
                    (Some(b), Some(m)) if m > b => format!("{} over", num(Some(b))),
                    (Some(b), _) => num(Some(b)),
                    (None, _) => String::new(),
                },
                r.verdict_text(),
            ]
        })
        .collect();
    let mut widths = header.map(str::len);
    for row in &cells {
        for (w, c) in widths.iter_mut().zip(row) {
            *w = (*w).max(c.len());
        }
    }
    let line = |row: &[String]| {
        let parts: Vec<String> = row
            .iter()
            .enumerate()
            .map(|(i, c)| {
                // Text columns left-aligned, numbers right-aligned.
                if (3..=7).contains(&i) {
                    format!("{c:>w$}", w = widths[i])
                } else {
                    format!("{c:<w$}", w = widths[i])
                }
            })
            .collect();
        parts.join("  ").trim_end().to_string()
    };
    let mut out = String::new();
    out.push_str(&line(&header.map(String::from)));
    out.push('\n');
    out.push_str(&line(&widths.map(|w| "-".repeat(w))));
    out.push('\n');
    for row in &cells {
        out.push_str(&line(row));
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&summary(rows, threshold_pct));
    out.push('\n');
    out
}

/// The closing line.
pub fn summary(rows: &[Row], threshold_pct: f64) -> String {
    let gated: Vec<&Row> = rows.iter().filter(|r| r.gated).collect();
    let count = |v: Verdict| gated.iter().filter(|r| r.verdict == v).count();
    let (regressed, missing) = (count(Verdict::Regressed), count(Verdict::Missing));
    let improved = count(Verdict::Improved);
    let tail = format!(
        "{} gated metrics: {regressed} regressed, {missing} missing, {improved} improved, {} new, {} ok; {} reported (gate: more than {threshold_pct}% worse and past the unit's noise floor)",
        gated.len(),
        count(Verdict::New),
        count(Verdict::Pass),
        rows.len() - gated.len(),
    );
    let mut line = if regressed + missing > 0 {
        format!("FAIL: {tail}. Re-run on a quiet machine before trusting a regression.")
    } else {
        format!("PASS: {tail}.")
    };
    if improved > 0 {
        line.push_str(" Improvements: lock them in with --update-baselines.");
    }
    line
}

/// The spread over which a gated metric is too noisy to gate: it should be `info`.
pub const MAKE_INFO_SPREAD_PCT: f64 = 10.0;

/// What a baseline update says about noisy metrics: one line per gated metric whose runs
/// spread more than [`MAKE_INFO_SPREAD_PCT`], asking for it to be made `info`.
pub fn make_info_lines(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .filter(|r| r.gated)
        .filter_map(|r| {
            let spread = r.spread_pct?;
            (spread > MAKE_INFO_SPREAD_PCT).then(|| {
                format!(
                    "make info: {} {} spreads {spread:.1}% over its runs (more than {MAKE_INFO_SPREAD_PCT}%)",
                    r.suite, r.metric
                )
            })
        })
        .collect()
}

/// Whether any row fails the harness.
pub fn failed(rows: &[Row]) -> bool {
    rows.iter().any(Row::fails)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::{Better, REGRESSION_PCT};
    use crate::suites::Unit;
    use serde_json::json;

    fn metric(path: &str, unit: Unit) -> Metric {
        Metric {
            path: path.into(),
            unit,
            better: Better::Lower,
            gated: true,
            budget: None,
            os_optional: false,
        }
    }

    #[test]
    fn a_row_takes_the_median_of_its_runs() {
        let r = Row::judge(
            "board",
            &metric("draw.p50_ms", Unit::Ms),
            Some(2.0),
            vec![2.1, 9.0, 2.0],
            REGRESSION_PCT,
        );
        assert_eq!(r.median, Some(2.1));
        assert_eq!(r.verdict, Verdict::Pass);
        assert_eq!(r.unit, "ms");
    }

    #[test]
    fn a_metric_no_run_reported_is_missing_and_fails() {
        let r = Row::judge(
            "s",
            &metric("x", Unit::Ms),
            Some(1.0),
            vec![],
            REGRESSION_PCT,
        );
        assert_eq!(r.verdict, Verdict::Missing);
        assert!(failed(&[r]));
    }

    #[test]
    fn the_table_puts_failures_first_and_ends_with_the_verdict() {
        let rows = vec![
            Row::judge("a", &metric("ok_ms", Unit::Ms), Some(1.0), vec![1.0], 10.0),
            Row::judge("b", &metric("bad_ms", Unit::Ms), Some(1.0), vec![2.0], 10.0),
            Row::judge("c", &metric("new_ms", Unit::Ms), None, vec![3.0], 10.0),
        ];
        let t = render(&rows, 10.0);
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines[0].starts_with("suite"), "{t}");
        assert!(lines[2].starts_with("b "), "{t}");
        assert!(
            lines[2].contains("+100.0%") && lines[2].ends_with("REGRESSED"),
            "{t}"
        );
        assert!(lines[4].contains(" - ") && lines[4].ends_with("new"), "{t}");
        let last = lines.last().unwrap();
        assert!(
            last.starts_with("FAIL: 3 gated metrics: 1 regressed, 0 missing"),
            "{t}"
        );
        assert!(failed(&rows));
    }

    #[test]
    fn a_clean_run_passes() {
        let rows = vec![Row::judge(
            "a",
            &metric("x", Unit::StartupMs),
            Some(400.0),
            vec![405.0, 395.0, 398.0],
            10.0,
        )];
        assert!(!failed(&rows));
        let t = render(&rows, 10.0);
        assert!(t.contains("400.0") && t.contains("398.0"), "{t}");
        assert!(
            t.lines()
                .last()
                .unwrap()
                .starts_with("PASS: 1 gated metrics"),
            "{t}"
        );
    }

    #[test]
    fn an_ungated_row_is_reported_but_never_fails() {
        let mut p95 = metric("draw.p95_ms", Unit::Ms);
        p95.gated = false;
        let worse = Row::judge("a", &p95, Some(1.0), vec![5.0], 10.0);
        assert_eq!(worse.verdict, Verdict::Regressed);
        assert!(!worse.fails());
        assert_eq!(worse.verdict_text(), "info: worse");
        let gone = Row::judge("a", &p95, Some(1.0), vec![], 10.0);
        assert!(!gone.fails());
        assert_eq!(gone.verdict_text(), "info: missing");
        let t = render(&[worse, gone], 10.0);
        assert!(
            t.lines()
                .last()
                .unwrap()
                .starts_with("PASS: 0 gated metrics"),
            "{t}"
        );
    }

    #[test]
    fn a_budget_shows_and_says_when_the_median_is_over_it() {
        let mut first = metric("startup.first_frame_ms", Unit::StartupMs);
        first.budget = Some(300.0);
        let over = Row::judge("s", &first, Some(380.0), vec![381.0], 10.0);
        let t = render(&[over], 10.0);
        assert!(t.contains("300.0 over"), "{t}");
    }

    fn memory(path: &str) -> Metric {
        Metric {
            os_optional: true,
            ..metric(path, Unit::Mib)
        }
    }

    #[test]
    fn os_optional_null_is_na_and_never_fails() {
        let m = memory("memory_after_load.memory_mib");
        let reports = [
            json!({ "memory_after_load": { "memory_mib": null } }),
            json!({ "memory_after_load": { "memory_mib": null } }),
        ];
        let r = judge_metric("s", &m, &reports, &Baselines::empty(), 10.0);
        assert_eq!(r.verdict, Verdict::NotApplicable);
        assert!(!r.fails() && !failed(std::slice::from_ref(&r)));
        assert_eq!(r.verdict_text(), "info: n/a");
        let t = render(&[r], 10.0);
        assert!(t.lines().nth(2).unwrap().contains("n/a"), "{t}");
        // A null on a metric that isn't OS-optional is not n/a: it is missing.
        let plain = metric("memory_after_load.memory_mib", Unit::Mib);
        let r = judge_metric("s", &plain, &reports, &Baselines::empty(), 10.0);
        assert_eq!(r.verdict, Verdict::Missing);
        assert!(r.fails());
    }

    #[test]
    fn memory_source_change_reports_info_not_a_comparison() {
        let m = memory("memory_after_live.memory_mib");
        let mut b = Baselines::empty();
        b.set("s", &m.path, 50.0, "test");
        b.set_memory_source("s", &m.path, "private_working_set");
        let run = |mib: f64, source: &str| json!({ "memory_source": source, "memory_after_live": { "memory_mib": mib } });
        // Twice the baseline, but measured another way: shown, not judged.
        let r = judge_metric("s", &m, &[run(100.0, "rss")], &b, 10.0);
        assert_eq!(r.verdict, Verdict::SourceChanged);
        assert_eq!(r.median, Some(100.0));
        assert!(!r.fails());
        assert_eq!(r.verdict_text(), "info: source changed, re-baseline");
        // The same source is compared as ever.
        let r = judge_metric("s", &m, &[run(100.0, "private_working_set")], &b, 10.0);
        assert_eq!(r.verdict, Verdict::Regressed);
        assert!(r.fails());
        // A baseline that recorded no source is compared too.
        b.set("s", "other.memory_mib", 50.0, "test");
        let other = memory("other.memory_mib");
        let r = judge_metric(
            "s",
            &other,
            &[json!({ "memory_source": "rss", "other": { "memory_mib": 50.0 } })],
            &b,
            10.0,
        );
        assert_eq!(r.verdict, Verdict::Pass);
        assert_eq!(memory_source(&[json!({}), run(1.0, "pss")]), Some("pss"));
    }

    #[test]
    fn row_spread_pct_known_values() {
        let r = Row::judge(
            "s",
            &metric("x", Unit::Ms),
            None,
            vec![9.0, 10.0, 11.0],
            10.0,
        );
        assert_eq!(r.spread_pct, Some(20.0));
        let one = Row::judge("s", &metric("x", Unit::Ms), None, vec![4.0], 10.0);
        assert_eq!(one.spread_pct, Some(0.0));
        // A zero median is no share of anything.
        let zero = Row::judge("s", &metric("x", Unit::Ms), None, vec![0.0, 0.0, 3.0], 10.0);
        assert_eq!(zero.spread_pct, Some(0.0));
        let none = Row::judge("s", &metric("x", Unit::Ms), None, vec![], 10.0);
        assert_eq!(none.spread_pct, None);
        let t = render(&[r, none], 10.0);
        assert!(t.lines().next().unwrap().contains("spread"), "{t}");
        assert!(t.contains("20.0%"), "{t}");
    }

    #[test]
    fn update_prints_make_info_for_spread_over_ten() {
        let noisy = Row::judge(
            "a",
            &metric("noisy_ms", Unit::Ms),
            None,
            vec![1.0, 1.2, 1.0],
            10.0,
        );
        let calm = Row::judge(
            "a",
            &metric("calm_ms", Unit::Ms),
            None,
            vec![1.0, 1.05, 1.0],
            10.0,
        );
        let mut info = metric("info_ms", Unit::Ms);
        info.gated = false;
        let ungated = Row::judge("a", &info, None, vec![1.0, 5.0], 10.0);
        let exactly = Row::judge(
            "a",
            &metric("edge_ms", Unit::Ms),
            None,
            vec![1.0, 1.1],
            10.0,
        );
        let lines = make_info_lines(&[noisy, calm, ungated, exactly]);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with("make info: a noisy_ms spreads 20.0%"),
            "{lines:?}"
        );
    }

    fn report_only_row(budget: Option<f64>, runs: Vec<f64>) -> Row {
        let mut mt = metric("runs[repeat=0].hops.t0_to_painted.p99", Unit::Ms);
        mt.gated = false;
        mt.budget = budget;
        Row::judge("focus-typing-mock-loaded", &mt, None, runs, 10.0).report_only()
    }

    #[test]
    fn budget_met_known_values_and_none_cases() {
        assert_eq!(budget_met(Some(50.0), Some(49.9)), Some(true));
        assert_eq!(budget_met(Some(50.0), Some(50.0)), Some(true));
        assert_eq!(budget_met(Some(50.0), Some(50.1)), Some(false));
        assert_eq!(budget_met(None, Some(10.0)), None);
        assert_eq!(budget_met(Some(50.0), None), None);
        assert_eq!(budget_met(None, None), None);
        // A row takes its median's judgement; a gated suite's row never judges its budget.
        assert_eq!(
            report_only_row(Some(50.0), vec![40.0, 60.0, 45.0]).budget_met,
            Some(true)
        );
        assert_eq!(
            report_only_row(Some(50.0), vec![70.0]).budget_met,
            Some(false)
        );
        assert_eq!(report_only_row(None, vec![70.0]).budget_met, None);
        assert_eq!(report_only_row(Some(50.0), vec![]).budget_met, None);
        let mut gated = metric("startup.first_frame_ms", Unit::StartupMs);
        gated.budget = Some(300.0);
        let over = Row::judge("s", &gated, Some(380.0), vec![381.0], 10.0);
        assert_eq!((over.budget_met, over.report_only), (None, false));
    }

    #[test]
    fn report_only_rows_print_report_and_over_budget() {
        let within = report_only_row(Some(50.0), vec![20.0]);
        let over = report_only_row(Some(50.0), vec![80.0]);
        let missing = report_only_row(Some(50.0), vec![]);
        assert_eq!(within.verdict_text(), "report");
        assert_eq!(over.verdict_text(), "OVER BUDGET");
        assert_eq!(missing.verdict_text(), "report");
        for r in [&within, &over, &missing] {
            assert!(!r.gated && !r.fails(), "{r:?}");
        }
        let rows = vec![within, over, missing];
        assert!(!failed(&rows));
        let t = render(&rows, 10.0);
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines[2].ends_with("report"), "{t}");
        assert!(
            lines[3].ends_with("OVER BUDGET") && lines[3].contains("50.000 over"),
            "{t}"
        );
        assert!(lines[4].ends_with("report"), "{t}");
        // Never failing, every row reported.
        assert!(
            lines.last().unwrap().starts_with("PASS: 0 gated metrics"),
            "{t}"
        );
    }

    #[test]
    fn an_improvement_suggests_locking_it_in() {
        let rows = vec![Row::judge(
            "a",
            &metric("x_ms", Unit::Ms),
            Some(10.0),
            vec![5.0],
            10.0,
        )];
        assert!(summary(&rows, 10.0).contains("--update-baselines"));
    }
}
