//! The regression gate: a metric's median against its baseline.
//!
//! A metric regresses when it is worse than its baseline by more than the
//! threshold (10%, the plan's budget rule) **and** by more than its absolute noise
//! floor, so a 0.02 ms wobble on a 0.15 ms metric never fails the run while a real
//! 10% loss on anything measurable does. A baseline of zero is judged by the floor
//! alone.

/// Any baseline more than this much worse fails the harness.
pub const REGRESSION_PCT: f64 = 10.0;

/// Which way is better for a metric.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Better {
    Lower,
    Higher,
    /// Neither: a change either way past the threshold is a regression (a render
    /// rate that also falls when pulses or ticks break).
    Steady,
}

/// What became of one metric.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Worse than the baseline past the threshold and the floor.
    Regressed,
    /// The run did not report it.
    Missing,
    /// No baseline yet.
    New,
    /// Better than the baseline past the threshold and the floor.
    Improved,
    /// Within the threshold or the floor.
    Pass,
    /// Every run reported an explicit `null`: not measurable on this OS.
    NotApplicable,
    /// The baseline was measured with another memory definition: not compared.
    SourceChanged,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Regressed => "REGRESSED",
            Verdict::Missing => "MISSING",
            Verdict::New => "new",
            Verdict::Improved => "improved",
            Verdict::Pass => "ok",
            Verdict::NotApplicable => "n/a",
            Verdict::SourceChanged => "source changed, re-baseline",
        }
    }

    /// Whether this verdict fails the harness.
    pub fn fails(self) -> bool {
        matches!(self, Verdict::Regressed | Verdict::Missing)
    }
}

/// Judge `median` against `baseline`.
pub fn judge(
    baseline: Option<f64>,
    median: Option<f64>,
    better: Better,
    floor: f64,
    threshold_pct: f64,
) -> Verdict {
    let Some(median) = median else {
        return Verdict::Missing;
    };
    let Some(baseline) = baseline else {
        return Verdict::New;
    };
    // Positive when worse.
    let worse_by = match better {
        Better::Lower => median - baseline,
        Better::Higher => baseline - median,
        Better::Steady => (median - baseline).abs(),
    };
    let past = |by: f64| by > floor && by > baseline.abs() * threshold_pct / 100.0;
    if past(worse_by) {
        Verdict::Regressed
    } else if past(-worse_by) {
        Verdict::Improved
    } else {
        Verdict::Pass
    }
}

/// `median` against `baseline` in percent (positive is a higher number), or
/// `None` when either is missing or the baseline is zero.
pub fn delta_pct(baseline: Option<f64>, median: Option<f64>) -> Option<f64> {
    match (baseline, median) {
        (Some(b), Some(m)) if b != 0.0 => Some((m - b) / b.abs() * 100.0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lower(baseline: f64, median: f64, floor: f64) -> Verdict {
        judge(
            Some(baseline),
            Some(median),
            Better::Lower,
            floor,
            REGRESSION_PCT,
        )
    }

    #[test]
    fn more_than_ten_percent_worse_regresses() {
        assert_eq!(lower(10.0, 11.01, 0.1), Verdict::Regressed);
    }

    #[test]
    fn exactly_ten_percent_worse_still_passes() {
        assert_eq!(lower(10.0, 11.0, 0.1), Verdict::Pass);
        assert_eq!(lower(10.0, 10.5, 0.1), Verdict::Pass);
    }

    #[test]
    fn a_change_inside_the_floor_passes_whatever_its_percentage() {
        // 0.15 -> 0.2 ms is 33% worse but only 0.05 ms: noise.
        assert_eq!(lower(0.15, 0.2, 0.1), Verdict::Pass);
        // Past the floor and the threshold: a real loss.
        assert_eq!(lower(0.15, 0.3, 0.1), Verdict::Regressed);
    }

    #[test]
    fn a_zero_baseline_is_judged_by_the_floor() {
        assert_eq!(lower(0.0, 0.0, 0.5), Verdict::Pass);
        assert_eq!(lower(0.0, 0.4, 0.5), Verdict::Pass);
        assert_eq!(lower(0.0, 0.6, 0.5), Verdict::Regressed);
    }

    #[test]
    fn better_by_more_than_the_threshold_and_floor_is_an_improvement() {
        assert_eq!(lower(10.0, 8.0, 0.1), Verdict::Improved);
        assert_eq!(lower(10.0, 9.5, 0.1), Verdict::Pass);
    }

    #[test]
    fn higher_is_better_flips_the_direction() {
        let j = |b, m| judge(Some(b), Some(m), Better::Higher, 1.0, REGRESSION_PCT);
        assert_eq!(j(100.0, 80.0), Verdict::Regressed);
        assert_eq!(j(100.0, 120.0), Verdict::Improved);
        assert_eq!(j(100.0, 95.0), Verdict::Pass);
    }

    #[test]
    fn a_steady_metric_regresses_either_way_and_never_improves() {
        let j = |b, m| judge(Some(b), Some(m), Better::Steady, 5.0, REGRESSION_PCT);
        assert_eq!(j(145.0, 100.0), Verdict::Regressed);
        assert_eq!(j(145.0, 190.0), Verdict::Regressed);
        assert_eq!(j(145.0, 150.0), Verdict::Pass);
        assert_eq!(j(145.0, 131.0), Verdict::Pass);
    }

    #[test]
    fn the_threshold_can_be_tightened_for_an_experiment() {
        let v = judge(Some(10.0), Some(10.6), Better::Lower, 0.1, 5.0);
        assert_eq!(v, Verdict::Regressed);
    }

    #[test]
    fn no_baseline_is_new_and_no_median_is_missing() {
        assert_eq!(
            judge(None, Some(1.0), Better::Lower, 0.1, 10.0),
            Verdict::New
        );
        assert_eq!(
            judge(Some(1.0), None, Better::Lower, 0.1, 10.0),
            Verdict::Missing
        );
        assert_eq!(
            judge(None, None, Better::Lower, 0.1, 10.0),
            Verdict::Missing
        );
    }

    #[test]
    fn only_a_regression_or_a_missing_metric_fails() {
        assert!(Verdict::Regressed.fails());
        assert!(Verdict::Missing.fails());
        for v in [
            Verdict::New,
            Verdict::Improved,
            Verdict::Pass,
            Verdict::NotApplicable,
            Verdict::SourceChanged,
        ] {
            assert!(!v.fails());
        }
    }

    #[test]
    fn regressions_sort_first() {
        let mut v = [
            Verdict::Pass,
            Verdict::New,
            Verdict::Regressed,
            Verdict::Missing,
        ];
        v.sort();
        assert_eq!(v[0], Verdict::Regressed);
    }

    #[test]
    fn the_delta_is_signed_percent_of_the_baseline() {
        assert_eq!(delta_pct(Some(10.0), Some(12.0)), Some(20.0));
        assert_eq!(delta_pct(Some(10.0), Some(9.0)), Some(-10.0));
        assert_eq!(delta_pct(Some(0.0), Some(1.0)), None);
        assert_eq!(delta_pct(None, Some(1.0)), None);
    }
}
