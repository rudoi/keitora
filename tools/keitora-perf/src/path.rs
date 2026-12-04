//! Metric paths into a run's JSON report: dot-separated keys, where a segment
//! `name[k=v]` picks the first element of the array `name` whose field `k` equals
//! `v` (a number, a string or a boolean, so `repeat=0` matches the number 0).

use serde_json::Value;

/// What is at a metric's path: a number, an explicit `null` (the run measured nothing
/// there, as a metric unsupported on its OS reports), or nothing usable (a missing step or
/// a value that is not a number).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lookup {
    Number(f64),
    Null,
    Missing,
}

impl Lookup {
    /// The number, if it is one.
    pub fn number(self) -> Option<f64> {
        match self {
            Lookup::Number(v) => Some(v),
            Lookup::Null | Lookup::Missing => None,
        }
    }
}

/// What is at `path` in `report`, telling a number, an explicit `null` and a missing or
/// non-numeric value apart.
pub fn lookup_value(report: &Value, path: &str) -> Lookup {
    match value_at(report, path) {
        Some(Value::Null) => Lookup::Null,
        Some(v) => v.as_f64().map_or(Lookup::Missing, Lookup::Number),
        None => Lookup::Missing,
    }
}

/// The number at `path` in `report`, or `None` when any step is missing or the
/// value there is not a number (an explicit `null` included).
pub fn lookup(report: &Value, path: &str) -> Option<f64> {
    lookup_value(report, path).number()
}

/// The value at `path` in `report`, whatever it is.
pub fn value_at<'a>(report: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return None;
    }
    let mut at = report;
    for segment in path.split('.') {
        at = step(at, segment)?;
    }
    Some(at)
}

/// One segment: `key`, or `key[field=value]`.
fn step<'a>(at: &'a Value, segment: &str) -> Option<&'a Value> {
    let Some((key, filter)) = segment.split_once('[') else {
        return at.get(segment);
    };
    let (field, want) = filter.strip_suffix(']')?.split_once('=')?;
    at.get(key)?.as_array()?.iter().find(|item| {
        item.get(field).is_some_and(|v| match v {
            Value::String(s) => s == want,
            Value::Number(n) => want.parse::<f64>().is_ok_and(|w| n.as_f64() == Some(w)),
            Value::Bool(b) => want == if *b { "true" } else { "false" },
            _ => false,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dotted_keys_walk_objects() {
        let v = json!({"tick_cost": {"draw": {"p50_ms": 1.25}}});
        assert_eq!(lookup(&v, "tick_cost.draw.p50_ms"), Some(1.25));
    }

    #[test]
    fn a_filter_picks_the_array_element_whose_field_matches() {
        let v = json!({"runs": [
            {"repeat": 1, "hops": {"h": {"p50": 7.0}}},
            {"repeat": 0, "hops": {"h": {"p50": 6.5}}}
        ]});
        assert_eq!(lookup(&v, "runs[repeat=0].hops.h.p50"), Some(6.5));
        assert_eq!(lookup(&v, "runs[repeat=1].hops.h.p50"), Some(7.0));
    }

    #[test]
    fn a_filter_matches_strings_too() {
        let v = json!({"lanes": [{"name": "a", "x": 1}, {"name": "b", "x": 2}]});
        assert_eq!(lookup(&v, "lanes[name=b].x"), Some(2.0));
    }

    #[test]
    fn keys_with_dots_inside_a_hop_name_are_not_supported_but_never_panic() {
        let v = json!({"hops": {"stdin_to_cursor_frame.wrap": {"p50": 1.0}}});
        assert_eq!(lookup(&v, "hops.stdin_to_cursor_frame.wrap.p50"), None);
    }

    #[test]
    fn value_at_returns_non_numbers_too() {
        let v = json!({"smoke": {"steps_ok": true}});
        assert_eq!(value_at(&v, "smoke.steps_ok"), Some(&json!(true)));
    }

    #[test]
    fn lookup_tells_number_null_and_missing_apart() {
        let v = json!({"m": {"memory_mib": 12.5, "off": null, "text": "unsupported"}});
        assert_eq!(lookup_value(&v, "m.memory_mib"), Lookup::Number(12.5));
        assert_eq!(lookup_value(&v, "m.off"), Lookup::Null);
        assert_eq!(lookup_value(&v, "m.gone"), Lookup::Missing);
        assert_eq!(lookup_value(&v, "m.text"), Lookup::Missing);
        // A step through a null parent is missing, not null.
        assert_eq!(lookup_value(&v, "m.off.x"), Lookup::Missing);
        // The numeric entry point sees only numbers.
        assert_eq!(lookup(&v, "m.memory_mib"), Some(12.5));
        assert_eq!(lookup(&v, "m.off"), None);
    }

    #[test]
    fn anything_missing_or_not_a_number_is_none() {
        let v = json!({"a": {"b": "text"}, "runs": [{"repeat": 1}]});
        assert_eq!(lookup(&v, "a.b"), None);
        assert_eq!(lookup(&v, "a.c"), None);
        assert_eq!(lookup(&v, "runs[repeat=0].x"), None);
        assert_eq!(lookup(&v, "a[repeat=0]"), None);
        assert_eq!(lookup(&v, "runs[broken"), None);
        assert_eq!(lookup(&v, ""), None);
    }
}
