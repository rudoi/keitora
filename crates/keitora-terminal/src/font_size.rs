//! The terminal font size, ported from the earlier TypeScript `fontSize`: the default
//! and bounds, the clamp, the zoom steps the Ctrl+= / Ctrl+- / Ctrl+0
//! shortcuts take, and reading a stored value back.

/// The default size, in px.
pub const TERM_FONT_DEFAULT: f32 = 13.0;
/// The smallest size.
pub const TERM_FONT_MIN: f32 = 8.0;
/// The largest size.
pub const TERM_FONT_MAX: f32 = 32.0;

/// Clamp a size into `[MIN, MAX]`; a non-finite one is the default.
pub fn clamp_font_size(n: f32) -> f32 {
    if !n.is_finite() {
        return TERM_FONT_DEFAULT;
    }
    n.clamp(TERM_FONT_MIN, TERM_FONT_MAX)
}

/// A zoom shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontZoom {
    /// Ctrl+= : one px larger.
    In,
    /// Ctrl+- : one px smaller.
    Out,
    /// Ctrl+0 : back to the default.
    Reset,
}

/// The size after a zoom shortcut, clamped.
pub fn zoom_font_size(current: f32, zoom: FontZoom) -> f32 {
    match zoom {
        FontZoom::In => clamp_font_size(current + 1.0),
        FontZoom::Out => clamp_font_size(current - 1.0),
        FontZoom::Reset => TERM_FONT_DEFAULT,
    }
}

/// A stored size read back: missing or non-numeric is the default, anything
/// else is clamped (as the TS `clampStoredNumber` reads `localStorage`).
pub fn font_size_from_stored(raw: Option<&serde_json::Value>) -> f32 {
    match raw.and_then(serde_json::Value::as_f64) {
        Some(n) if n.is_finite() => clamp_font_size(n as f32),
        _ => TERM_FONT_DEFAULT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_default_lies_inside_the_bounds() {
        assert_eq!(TERM_FONT_DEFAULT, 13.0);
        assert!((TERM_FONT_MIN..=TERM_FONT_MAX).contains(&TERM_FONT_DEFAULT));
        assert_eq!((TERM_FONT_MIN, TERM_FONT_MAX), (8.0, 32.0));
    }

    #[test]
    fn clamp_bounds_both_ends_and_keeps_values_inside() {
        assert_eq!(clamp_font_size(4.0), 8.0);
        assert_eq!(clamp_font_size(99.0), 32.0);
        assert_eq!(clamp_font_size(8.0), 8.0);
        assert_eq!(clamp_font_size(32.0), 32.0);
        assert_eq!(clamp_font_size(14.5), 14.5);
        assert_eq!(clamp_font_size(f32::NAN), TERM_FONT_DEFAULT);
        assert_eq!(clamp_font_size(f32::INFINITY), TERM_FONT_DEFAULT);
    }

    #[test]
    fn zoom_steps_by_one_and_stops_at_the_bounds() {
        assert_eq!(zoom_font_size(13.0, FontZoom::In), 14.0);
        assert_eq!(zoom_font_size(13.0, FontZoom::Out), 12.0);
        assert_eq!(zoom_font_size(32.0, FontZoom::In), 32.0);
        assert_eq!(zoom_font_size(8.0, FontZoom::Out), 8.0);
        assert_eq!(zoom_font_size(31.5, FontZoom::In), 32.0);
    }

    #[test]
    fn reset_returns_to_the_default_from_anywhere() {
        for s in [8.0, 13.0, 32.0, f32::NAN] {
            assert_eq!(zoom_font_size(s, FontZoom::Reset), TERM_FONT_DEFAULT);
        }
    }

    #[test]
    fn a_stored_value_is_read_back_clamped() {
        assert_eq!(font_size_from_stored(None), TERM_FONT_DEFAULT);
        assert_eq!(font_size_from_stored(Some(&json!(null))), TERM_FONT_DEFAULT);
        assert_eq!(font_size_from_stored(Some(&json!("16"))), TERM_FONT_DEFAULT);
        assert_eq!(font_size_from_stored(Some(&json!(16))), 16.0);
        assert_eq!(font_size_from_stored(Some(&json!(2))), 8.0);
        assert_eq!(font_size_from_stored(Some(&json!(1e9))), 32.0);
    }
}
