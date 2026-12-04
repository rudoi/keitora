//! Cell metrics and hit-testing for the terminal pane.
//!
//! A cell is `cell_w` × `line_h` pixels. The width is the mono font's advance at the
//! current size, measured through the text system, or a fixed ratio of the size where
//! nothing can be measured (headless tests run on a text system that measures nothing,
//! so they inject the ratio). A zero or broken advance never reaches a division: it falls
//! back to the ratio.

use gpui_kit::{Pixels, Point};
use keitora_terminal::render::grid_size;

/// Line height as a multiple of the font size (13 px gives xterm's 17 px rows).
pub const LINE_HEIGHT: f32 = 1.3;

/// The advance-to-size ratio used when the advance can't be measured (JetBrains Mono's
/// is 0.6).
pub const FALLBACK_ADVANCE: f32 = 0.6;

/// One cell's size, in pixels; both are always finite and positive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub cell_w: f32,
    pub line_h: f32,
}

impl Metrics {
    /// The metrics at `font_size` with the advance `advance` (when one was measured).
    /// Rows are a whole number of pixels, like xterm's; a missing, zero or non-finite
    /// advance falls back to [`FALLBACK_ADVANCE`].
    pub fn for_font(font_size: f32, advance: Option<f32>) -> Metrics {
        let size = if font_size.is_finite() && font_size > 0.0 {
            font_size
        } else {
            keitora_terminal::font_size::TERM_FONT_DEFAULT
        };
        let cell_w = advance
            .filter(|a| a.is_finite() && *a > 0.0)
            .unwrap_or(size * FALLBACK_ADVANCE);
        Metrics {
            cell_w,
            line_h: (size * LINE_HEIGHT).round().max(1.0),
        }
    }

    /// The grid that fits `width` × `height` pixels (at least 1×1).
    pub fn grid(&self, width: f32, height: f32) -> (u16, u16) {
        grid_size(width, height, self.cell_w, self.line_h)
    }
}

/// Where cell metrics come from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MetricsSource {
    /// The font's measured advance.
    Measured,
    /// `font_size × ratio`, whatever the text system says (headless tests).
    #[cfg(test)]
    Fixed { advance_ratio: f32 },
}

impl MetricsSource {
    /// The metrics at `font_size`; `measure` is only asked when this source measures.
    pub fn metrics(&self, font_size: f32, measure: impl FnOnce() -> Option<f32>) -> Metrics {
        match *self {
            MetricsSource::Measured => Metrics::for_font(font_size, measure()),
            #[cfg(test)]
            MetricsSource::Fixed { advance_ratio } => {
                Metrics::for_font(font_size, Some(font_size * advance_ratio))
            }
        }
    }
}

/// The cell under `point` in a `cols` × `rows` grid drawn from `origin`, as
/// `(column, row)`; `None` outside the grid. The mouse paths (wheel, selection, links)
/// hit-test with it.
pub fn cell_at(
    point: Point<Pixels>,
    origin: Point<Pixels>,
    m: Metrics,
    cols: u16,
    rows: u16,
) -> Option<(u16, u16)> {
    let x = f32::from(point.x) - f32::from(origin.x);
    let y = f32::from(point.y) - f32::from(origin.y);
    if !(x.is_finite() && y.is_finite()) || x < 0.0 || y < 0.0 {
        return None;
    }
    // `Metrics` keeps both sizes positive, so neither division is by zero.
    let col = (x / m.cell_w).floor();
    let row = (y / m.line_h).floor();
    (col < f32::from(cols) && row < f32::from(rows)).then_some((col as u16, row as u16))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px};

    #[test]
    fn rows_are_whole_pixels_and_the_width_is_the_advance() {
        let m = Metrics::for_font(13.0, Some(7.8));
        assert_eq!(
            m,
            Metrics {
                cell_w: 7.8,
                line_h: 17.0
            }
        );
        assert_eq!(Metrics::for_font(20.0, Some(12.0)).line_h, 26.0);
    }

    #[test]
    fn a_zero_or_broken_advance_falls_back_to_the_ratio() {
        for bad in [
            None,
            Some(0.0),
            Some(-3.0),
            Some(f32::NAN),
            Some(f32::INFINITY),
        ] {
            let m = Metrics::for_font(10.0, bad);
            assert_eq!(m.cell_w, 6.0, "{bad:?}");
        }
        // A broken size is the default size.
        assert_eq!(Metrics::for_font(f32::NAN, None).line_h, 17.0);
        assert_eq!(Metrics::for_font(0.0, None).cell_w, 13.0 * FALLBACK_ADVANCE);
    }

    #[test]
    fn a_fixed_source_never_measures() {
        let fixed = MetricsSource::Fixed { advance_ratio: 0.5 };
        let m = fixed.metrics(16.0, || panic!("measured"));
        assert_eq!(m.cell_w, 8.0);
        let m = MetricsSource::Measured.metrics(16.0, || Some(9.0));
        assert_eq!(m.cell_w, 9.0);
        let m = MetricsSource::Measured.metrics(16.0, || Some(0.0));
        assert_eq!(m.cell_w, 16.0 * FALLBACK_ADVANCE);
    }

    #[test]
    fn the_grid_fits_whole_cells() {
        let m = Metrics {
            cell_w: 8.0,
            line_h: 17.0,
        };
        assert_eq!(m.grid(800.0, 340.0), (100, 20));
        assert_eq!(m.grid(805.0, 350.0), (100, 20));
        assert_eq!(m.grid(0.0, 0.0), (1, 1));
    }

    #[test]
    fn cell_at_maps_points_to_cells_inside_the_grid() {
        let m = Metrics {
            cell_w: 8.0,
            line_h: 16.0,
        };
        let o = point(px(10.), px(20.));
        assert_eq!(cell_at(point(px(10.), px(20.)), o, m, 80, 24), Some((0, 0)));
        assert_eq!(
            cell_at(point(px(17.9), px(35.9)), o, m, 80, 24),
            Some((0, 0))
        );
        assert_eq!(cell_at(point(px(18.), px(36.)), o, m, 80, 24), Some((1, 1)));
        assert_eq!(
            cell_at(point(px(10. + 8. * 79.5), px(20.)), o, m, 80, 24),
            Some((79, 0))
        );
        // Outside: left of or above the origin, past the last column or row.
        assert_eq!(cell_at(point(px(9.), px(20.)), o, m, 80, 24), None);
        assert_eq!(cell_at(point(px(10.), px(19.)), o, m, 80, 24), None);
        assert_eq!(
            cell_at(point(px(10. + 8. * 80.), px(20.)), o, m, 80, 24),
            None
        );
        assert_eq!(
            cell_at(point(px(10.), px(20. + 16. * 24.)), o, m, 80, 24),
            None
        );
    }

    #[test]
    fn cell_at_survives_a_zero_advance() {
        // The metrics guard turns a zero advance into the fallback, so the hit test
        // never divides by zero.
        let m = Metrics::for_font(10.0, Some(0.0));
        let o = point(px(0.), px(0.));
        assert_eq!(cell_at(point(px(13.), px(0.)), o, m, 10, 2), Some((2, 0)));
        assert_eq!(cell_at(point(px(f32::NAN), px(0.)), o, m, 10, 2), None);
    }
}
