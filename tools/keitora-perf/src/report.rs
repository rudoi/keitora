//! The table the harness prints: one row per metric, failures first.

use crate::gate::{delta_pct, judge, Verdict};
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
    pub verdict: Verdict,
    /// Whether the verdict can fail the harness.
    pub gated: bool,
    pub budget: Option<f64>,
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
            runs,
            gated: metric.gated,
            budget: metric.budget,
        }
    }

    /// Whether this row fails the harness: a gated regression or missing metric.
    pub fn fails(&self) -> bool {
        self.gated && self.verdict.fails()
    }

    /// The verdict column: the gate's word, or an `info` note for an ungated row.
    pub fn verdict_text(&self) -> String {
        if self.gated {
            return self.verdict.label().to_string();
        }
        match self.verdict {
            Verdict::Regressed => "info: worse".into(),
            Verdict::Improved => "info: better".into(),
            Verdict::Pass => "info".into(),
            Verdict::New => "info: new".into(),
            Verdict::Missing => "info: missing".into(),
        }
    }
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
        "suite", "metric", "unit", "baseline", "median", "delta", "budget", "verdict",
    ];
    let cells: Vec<[String; 8]> = sorted
        .iter()
        .map(|r| {
            [
                r.suite.clone(),
                r.metric.clone(),
                r.unit.to_string(),
                num(r.baseline),
                num(r.median),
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
                if (3..=6).contains(&i) {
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

/// Whether any row fails the harness.
pub fn failed(rows: &[Row]) -> bool {
    rows.iter().any(Row::fails)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::{Better, REGRESSION_PCT};
    use crate::suites::Unit;

    fn metric(path: &str, unit: Unit) -> Metric {
        Metric {
            path: path.into(),
            unit,
            better: Better::Lower,
            gated: true,
            budget: None,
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
