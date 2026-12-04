//! Medians over a suite's runs.

/// The median of `values`, or `None` when there are none. An even count takes the
/// mean of the middle two. NaNs are ignored.
///
/// This is deliberately not the app's `p50` (a nearest-rank percentile, always one
/// of the samples). The app's p50 summarises hundreds of frames inside one run, where
/// the rank rule is exact enough. This median is over a handful of runs (5, or 10
/// when seeding): with an even count, picking the lower middle run would bias every
/// baseline low, and a low baseline turns the next unchanged run into a regression.
pub fn median(values: &[f64]) -> Option<f64> {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| !x.is_nan()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let mid = v.len() / 2;
    Some(if v.len() % 2 == 1 {
        v[mid]
    } else {
        (v[mid - 1] + v[mid]) / 2.0
    })
}

/// How far apart the runs are: `(max - min) / median * 100`, or `None` without runs. A
/// zero median gives 0 (nothing to be a share of). NaNs are ignored.
pub fn spread_pct(values: &[f64]) -> Option<f64> {
    let med = median(values)?;
    let v = values.iter().copied().filter(|x| !x.is_nan());
    let (lo, hi) = v.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
        (lo.min(x), hi.max(x))
    });
    if med == 0.0 {
        return Some(0.0);
    }
    Some((hi - lo) / med.abs() * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_odd_count_takes_the_middle_value() {
        assert_eq!(median(&[5.0, 1.0, 3.0]), Some(3.0));
    }

    #[test]
    fn an_even_count_takes_the_mean_of_the_middle_two() {
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), Some(2.5));
    }

    #[test]
    fn one_cold_outlier_does_not_move_it() {
        assert_eq!(median(&[1544.0, 380.0, 377.0, 379.0, 381.0]), Some(380.0));
    }

    #[test]
    fn nothing_and_nans_give_none() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[f64::NAN]), None);
        assert_eq!(median(&[f64::NAN, 2.0]), Some(2.0));
    }
}
