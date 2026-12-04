//! The perf runs' measurement core, shared by the app's typing probe, the harness's runners
//! and the perf runner: the typing latency run's state machine with per-hop statistics and
//! the high-resolution key injector (ported from the spike so the focus view's numbers
//! compare with its baseline), the scrubbed results writer, and the folder the perf runs'
//! private homes live in.

pub mod inject;
pub mod scrub;
pub mod typing;

use std::time::Duration;

/// The folder under `%TEMP%` every isolated home lives in, one `<run>` each.
pub const PERF_DIR: &str = "keitora-perf";

/// The folder under `%LOCALAPPDATA%` the keitora-herdr fork's stream build is built into
/// (with its `conpty\` folder copied beside the binary): the default private server of the
/// harness's isolated runs (the pane's byte stream needs the fork's stream mode) and of the
/// perf runner's `--live scale-home`.
pub const FORK_BUILD_DIR: &str = r"keitora-gpui-poc\herdr-build\target-stream\release";

/// The fork's server image.
pub use keitora_live::server::isolation::FORK_IMAGE;

/// `d` in milliseconds.
pub fn duration_ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// `ms` rounded to `decimals` places, for a report.
pub fn round_ms(ms: f64, decimals: u32) -> f64 {
    let scale = 10f64.powi(i32::try_from(decimals).unwrap_or(9).min(9));
    (ms * scale).round() / scale
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn milliseconds_and_their_rounding() {
        assert_eq!(duration_ms(Duration::from_micros(1500)), 1.5);
        assert_eq!(round_ms(1.23456, 2), 1.23);
        assert_eq!(round_ms(1.23456, 3), 1.235);
        assert_eq!(round_ms(7.5, 0), 8.0);
        assert_eq!(
            round_ms(duration_ms(Duration::from_nanos(1_234_567)), 3),
            1.235
        );
    }
}
