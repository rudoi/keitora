//! The reports' shared number helpers: durations in rounded milliseconds and the few
//! summaries the runs take over plain `f64` samples.

use std::time::Duration;

use keitora_probe::typing::percentile;
use keitora_probe::{duration_ms, round_ms};

/// `d` in milliseconds, to the microsecond.
pub fn ms_f64(d: Duration) -> f64 {
    round_ms(duration_ms(d), 3)
}

/// A millisecond value `x`, to the microsecond.
pub fn round3(x: f64) -> f64 {
    round_ms(x, 3)
}

/// `d` in milliseconds, to two places.
pub fn ms(d: Duration) -> f64 {
    round_ms(duration_ms(d), 2)
}

/// The median (the mean of the middle two for an even count); `None` for none.
pub fn p50(values: &[f64]) -> Option<f64> {
    let v = sorted(values);
    let n = v.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(v[n / 2]),
        _ => Some((v[n / 2 - 1] + v[n / 2]) / 2.0),
    }
}

/// The p95 by nearest rank; `None` for none.
pub fn p95(values: &[f64]) -> Option<f64> {
    let v = sorted(values);
    (!v.is_empty()).then(|| percentile(&v, 95.0))
}

/// The largest value; `None` for none.
pub fn max(values: &[f64]) -> Option<f64> {
    values.iter().copied().reduce(f64::max)
}

/// The smallest value; `None` for none.
pub fn min(values: &[f64]) -> Option<f64> {
    values.iter().copied().reduce(f64::min)
}

fn sorted(values: &[f64]) -> Vec<f64> {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn milliseconds_round_to_their_places() {
        assert_eq!(ms_f64(Duration::from_micros(1_234)), 1.234);
        assert_eq!(ms(Duration::from_micros(1_236)), 1.24);
        assert_eq!(round3(1.23456), 1.235);
    }

    #[test]
    fn the_median_averages_the_middle_two_of_an_even_count() {
        assert_eq!(p50(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(p50(&[4.0, 1.0, 3.0, 2.0]), Some(2.5));
        assert_eq!(p50(&[]), None);
    }

    #[test]
    fn p95_is_the_nearest_rank() {
        // Over twenty values it is the nineteenth.
        let v: Vec<f64> = (1..=20).rev().map(f64::from).collect();
        assert_eq!(p95(&v), Some(19.0));
        assert_eq!(p95(&[7.0]), Some(7.0));
        assert_eq!(p95(&[]), None);
    }

    #[test]
    fn max_and_min_of_none_are_none() {
        assert_eq!(max(&[1.0, 3.0, 2.0]), Some(3.0));
        assert_eq!(min(&[1.0, 3.0, 2.0]), Some(1.0));
        assert_eq!(max(&[]), None);
        assert_eq!(min(&[]), None);
    }
}
