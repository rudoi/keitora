//! What the GPUI platform says about its frames, for the perf reports.
//!
//! The patched Windows platform (`vendor/gpui-pre-windows`, patches)
//! reports, under `App::debug_state()["platform"]`, the patches it carries, its vsync
//! mode (`demand` or `always`) and running counts of `WM_PAINT`s and presents. Every
//! perf report records the patches and the mode under `env`, so a stale build or the
//! kill switch can't silently measure upstream; the live report turns the counts into
//! per-second rates. An unpatched platform (off Windows) reports nothing: both `env`
//! fields are then `null` and the rates are absent. GPUI's patched core
//! (`vendor/gpui-pre`) is compiled in on every platform, so its patches are always
//! recorded, as `gpui_core_patches`.

use std::sync::OnceLock;
use std::time::Duration;

use gpui_kit::App;
use serde_json::{json, Map, Value};

/// The platform's part of `App::debug_state`.
pub fn platform_state(cx: &App) -> Value {
    cx.debug_state()
        .get("platform")
        .cloned()
        .unwrap_or(Value::Null)
}

/// The report `env` fields for a platform state: the patch list and the vsync mode, or
/// `null` each when the platform doesn't say.
pub fn env_fields(platform: &Value) -> Map<String, Value> {
    let field = |k: &str| platform.get(k).cloned().unwrap_or(Value::Null);
    let mut m = Map::new();
    m.insert("gpui_patches".into(), field("keitora_patches"));
    // The core crate's patches are compiled in, whatever the platform.
    m.insert("gpui_core_patches".into(), json!(gpui_kit::KEITORA_PATCHES));
    m.insert("vsync".into(), field("vsync"));
    m
}

static ENV: OnceLock<Map<String, Value>> = OnceLock::new();

/// Record the platform's identity for every report this process writes. The patches
/// and the mode don't change while it runs.
pub fn record(cx: &App) {
    let _ = ENV.set(env_fields(&platform_state(cx)));
}

/// Merge the recorded identity into `report`'s `env` object (made when missing). An
/// unrecorded identity records `null`s, so the fields are always there.
pub fn add_env(report: &mut Value) {
    let fields = ENV
        .get()
        .cloned()
        .unwrap_or_else(|| env_fields(&Value::Null));
    merge_env(report, fields);
}

fn merge_env(report: &mut Value, fields: Map<String, Value>) {
    let Some(obj) = report.as_object_mut() else {
        return;
    };
    let env = obj
        .entry("env")
        .or_insert_with(|| Value::Object(Map::new()));
    if !env.is_object() {
        *env = Value::Object(Map::new());
    }
    if let Some(env) = env.as_object_mut() {
        env.extend(fields);
    }
}

/// `(paints, presents)` from a platform state, when it counts them.
pub fn counts(platform: &Value) -> Option<(u64, u64)> {
    Some((
        platform.get("paints")?.as_u64()?,
        platform.get("presents")?.as_u64()?,
    ))
}

/// The `live` report's `paints_per_s` and `presents_per_s` between two counts taken
/// `wall` apart; empty when either count is missing.
pub fn rates_json(
    from: Option<(u64, u64)>,
    to: Option<(u64, u64)>,
    wall: Duration,
) -> Map<String, Value> {
    let mut m = Map::new();
    if let (Some(a), Some(b)) = (from, to) {
        let secs = wall.as_secs_f64().max(1e-9);
        let rate = |n: u64| json!((n as f64 / secs * 100.0).round() / 100.0);
        m.insert("paints_per_s".into(), rate(b.0.saturating_sub(a.0)));
        m.insert("presents_per_s".into(), rate(b.1.saturating_sub(a.1)));
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patched() -> Value {
        json!({
            "keitora_patches": ["0001-demand-driven-vsync"],
            "vsync": "demand",
            "paints": 120,
            "presents": 30,
        })
    }

    #[test]
    fn env_fields_name_the_patches_and_the_mode() {
        let f = env_fields(&patched());
        assert_eq!(f["gpui_patches"], json!(["0001-demand-driven-vsync"]));
        assert_eq!(
            f["gpui_core_patches"],
            json!([
                "gpui-pre/0001-timed-glyph-animation",
                "gpui-pre/0002-a11y-cached-view-replay"
            ])
        );
        assert_eq!(f["vsync"], json!("demand"));
    }

    #[test]
    fn an_unpatched_platform_records_nulls() {
        let f = env_fields(&Value::Null);
        assert_eq!(f["gpui_patches"], Value::Null);
        assert_eq!(f["vsync"], Value::Null);
        assert_eq!(counts(&Value::Null), None);
    }

    #[test]
    fn the_env_merges_into_an_existing_env_or_makes_one() {
        let mut r = json!({ "env": { "present": "eager" }, "x": 1 });
        merge_env(&mut r, env_fields(&patched()));
        assert_eq!(r["env"]["present"], json!("eager"));
        assert_eq!(r["env"]["vsync"], json!("demand"));
        let mut bare = json!({ "x": 1 });
        merge_env(&mut bare, env_fields(&patched()));
        assert_eq!(
            bare["env"]["gpui_patches"][0],
            json!("0001-demand-driven-vsync")
        );
        let mut not_an_object = json!([1]);
        merge_env(&mut not_an_object, env_fields(&patched()));
        assert_eq!(not_an_object, json!([1]));
    }

    #[test]
    fn rates_divide_the_count_deltas_by_the_wall_time() {
        assert_eq!(counts(&patched()), Some((120, 30)));
        let r = rates_json(Some((120, 30)), Some((420, 180)), Duration::from_secs(10));
        assert_eq!(r["paints_per_s"], json!(30.0));
        assert_eq!(r["presents_per_s"], json!(15.0));
        assert!(rates_json(None, Some((1, 1)), Duration::from_secs(1)).is_empty());
    }
}
