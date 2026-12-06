//! The terminal's snapshot-history setting: its name in the state file, its
//! default, and how a stored value reads.

use keitora_term::stream::HISTORY_ROWS_MAX;

/// The history window when nothing is configured: the screen plus this many
/// recent rows arrive with a Snapshot (as chunks when they do not fit it).
pub const SNAPSHOT_HISTORY_ROWS_DEFAULT: u16 = 500;

/// The setting's name, as the state file stores it.
pub const SNAPSHOT_HISTORY_ROWS_KEY: &str = "terminal.snapshot_history_rows";

/// The history window from a stored setting: a number, clamped to
/// `0..=10_000`; the default when nothing usable is stored.
pub fn snapshot_history_rows_from_stored(value: Option<&serde_json::Value>) -> u16 {
    let Some(v) = value else {
        return SNAPSHOT_HISTORY_ROWS_DEFAULT;
    };
    let clamp = |n: f64| n.clamp(0.0, f64::from(HISTORY_ROWS_MAX)) as u16;
    if let Some(n) = v.as_u64() {
        return clamp(n.min(u64::from(u32::MAX)) as f64);
    }
    match v.as_f64() {
        Some(n) if n.is_finite() => clamp(n.trunc()),
        _ => SNAPSHOT_HISTORY_ROWS_DEFAULT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_is_clamped_and_defaults_when_unusable() {
        use serde_json::json;
        let read = |v: serde_json::Value| snapshot_history_rows_from_stored(Some(&v));
        assert_eq!(snapshot_history_rows_from_stored(None), 500);
        assert_eq!(read(json!(2000)), 2000);
        assert_eq!(read(json!(0)), 0);
        assert_eq!(read(json!(10_000)), 10_000);
        assert_eq!(read(json!(10_001)), 10_000);
        assert_eq!(read(json!(u64::MAX)), 10_000);
        assert_eq!(read(json!(-5)), 0);
        assert_eq!(read(json!(250.7)), 250);
        assert_eq!(read(json!("800")), 500);
        assert_eq!(read(json!(null)), 500);
    }
}
