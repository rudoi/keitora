//! Pure size and fit decisions for a terminal pane, ported from the earlier TypeScript
//! `termFit`: the PTY minimum, which proposals are usable, the size an attach
//! sends, the two-frame stability check before a size is committed, and how
//! wheel deltas and pointer positions map to lines and cells.
//!
//! Measurements are `f64` so a degenerate one (zero, negative, NaN, infinite)
//! can be represented and refused, as the TS code does.

/// The smallest usable PTY: a full-screen program corrupts below this.
pub const MIN_PTY: PtySize = PtySize { rows: 4, cols: 10 };

/// A measured or proposed geometry, possibly degenerate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dims {
    pub rows: f64,
    pub cols: f64,
}

impl Dims {
    pub const fn new(rows: f64, cols: f64) -> Self {
        Self { rows, cols }
    }
}

/// A size sent to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtySize {
    pub rows: u16,
    pub cols: u16,
}

impl PtySize {
    pub const fn new(rows: u16, cols: u16) -> Self {
        Self { rows, cols }
    }
}

impl From<PtySize> for Dims {
    fn from(s: PtySize) -> Self {
        Dims::new(f64::from(s.rows), f64::from(s.cols))
    }
}

/// Clamp measured dims up to the minimum the PTY renders sanely.
pub fn clamp_pty_size(d: Dims) -> Dims {
    Dims {
        rows: d.rows.max(f64::from(MIN_PTY.rows)),
        cols: d.cols.max(f64::from(MIN_PTY.cols)),
    }
}

/// A proposal is usable only if both axes are positive and finite. Guards
/// against a missing proposal (cell metrics not known yet) or a degenerate
/// measurement from a pane that is not laid out.
pub fn dims_are_sane(d: Option<Dims>) -> bool {
    d.is_some_and(|d| d.rows.is_finite() && d.cols.is_finite() && d.rows > 0.0 && d.cols > 0.0)
}

/// Two proposals describe the same geometry (the stability check across frames).
pub fn dims_equal(a: Dims, b: Dims) -> bool {
    a.rows == b.rows && a.cols == b.cols
}

fn to_u16(x: f64) -> u16 {
    if x >= f64::from(u16::MAX) {
        u16::MAX
    } else {
        x.floor() as u16
    }
}

/// The size an attach or create takes the pane over at: the clamped size once a
/// real fit has been committed (`measured`), else `None` ("size unknown", so the
/// pane keeps its own size). A guess would shrink the pane it takes over.
pub fn size_to_send(measured: bool, d: Dims) -> Option<PtySize> {
    if !measured || !dims_are_sane(Some(d)) {
        return None;
    }
    let c = clamp_pty_size(d);
    Some(PtySize::new(to_u16(c.rows), to_u16(c.cols)))
}

/// How many frames the fit waits for two equal proposals before it commits the
/// last usable one anyway.
pub const MAX_FIT_FRAMES: u32 = 8;

/// What one frame of the fit loop decides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FitStep {
    /// Measure again next frame.
    Wait,
    /// Commit this size (`None`: the loop gave up with no usable proposal, so
    /// only a repaint runs).
    Commit(Option<Dims>),
    /// The host is hidden or zero-sized: stop without committing anything.
    Abandon,
    /// The loop already finished; nothing to do.
    Idle,
}

/// The fit loop as a state machine: a size is committed once two frames in a
/// row propose the same usable geometry, or after [`MAX_FIT_FRAMES`] with the
/// last usable one. A hidden host never ships a size.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FitStabilizer {
    frames: u32,
    last_sane: Option<Dims>,
    done: bool,
}

impl FitStabilizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// One frame: `host_visible` is false for a hidden or 0×0 host, `proposed`
    /// is this frame's measurement.
    pub fn tick(&mut self, host_visible: bool, proposed: Option<Dims>) -> FitStep {
        if self.done {
            return FitStep::Idle;
        }
        if !host_visible {
            self.done = true;
            return FitStep::Abandon;
        }
        self.frames += 1;
        if let Some(p) = proposed.filter(|&p| dims_are_sane(Some(p))) {
            if self.last_sane.is_some_and(|last| dims_equal(last, p)) {
                self.done = true;
                return FitStep::Commit(Some(p));
            }
            self.last_sane = Some(p);
        }
        if self.frames >= MAX_FIT_FRAMES {
            self.done = true;
            return FitStep::Commit(self.last_sane);
        }
        FitStep::Wait
    }

    /// Frames measured so far.
    pub fn frames(&self) -> u32 {
        self.frames
    }
}

/// A defensive row height for when the pane has no usable measurement.
pub const FALLBACK_ROW_PX: f64 = 17.0;

/// The upper bound on lines one wheel event can produce.
pub const WHEEL_LINES_CAP: i32 = 100;

/// The unit a wheel delta is in (`WheelEvent.deltaMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelDeltaMode {
    Pixel,
    Line,
    Page,
}

/// Whole lines to scroll now, and the fraction carried to the next event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WheelLines {
    pub lines: i32,
    pub remainder: f64,
}

/// Convert wheel movement to whole lines, carrying the sub-line remainder.
/// Pixel deltas are divided by the row height, line deltas pass through, and
/// page deltas are multiplied by the visible row count. Invalid measurements
/// and inputs are normalised so the result is never NaN or infinite, a change
/// of direction drops the carry, and one event yields at most
/// [`WHEEL_LINES_CAP`] lines either way (dropping the carry when capped).
pub fn accumulate_wheel_lines(
    delta: f64,
    row_height_px: f64,
    prev_remainder: f64,
    mode: WheelDeltaMode,
    rows: f64,
) -> WheelLines {
    let delta = if delta.is_finite() { delta } else { 0.0 };
    let prev_raw = if prev_remainder.is_finite() {
        prev_remainder
    } else {
        0.0
    };
    // Carry from the prior direction never delays a reversal.
    let prev = if prev_raw != 0.0 && delta != 0.0 && prev_raw.signum() != delta.signum() {
        0.0
    } else {
        prev_raw
    };
    let delta_lines = match mode {
        WheelDeltaMode::Line => delta,
        WheelDeltaMode::Page => {
            delta
                * if rows.is_finite() && rows > 0.0 {
                    rows
                } else {
                    1.0
                }
        }
        WheelDeltaMode::Pixel => {
            let row = if row_height_px.is_finite() && row_height_px > 0.0 {
                row_height_px
            } else {
                FALLBACK_ROW_PX
            };
            delta / row
        }
    };
    let acc = prev + delta_lines;
    // `+ 0.0` turns -0 into 0 for a canonical result.
    let whole = acc.trunc() + 0.0;
    if whole.abs() > f64::from(WHEEL_LINES_CAP) {
        return WheelLines {
            lines: whole.signum() as i32 * WHEEL_LINES_CAP,
            remainder: 0.0,
        };
    }
    WheelLines {
        lines: whole as i32,
        remainder: acc - whole,
    }
}

/// [`accumulate_wheel_lines`] for a pixel delta (the default mode).
pub fn accumulate_wheel_pixels(delta: f64, row_height_px: f64, prev_remainder: f64) -> WheelLines {
    accumulate_wheel_lines(
        delta,
        row_height_px,
        prev_remainder,
        WheelDeltaMode::Pixel,
        0.0,
    )
}

/// A 0-based cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub column: usize,
    pub row: usize,
}

/// Clamp a 0-based index to `0..count`; a non-finite index or an empty axis is 0.
fn clamp_axis(index: f64, count: usize) -> usize {
    let max = count.saturating_sub(1);
    if !index.is_finite() || index <= 0.0 {
        return 0;
    }
    (index.floor() as usize).min(max)
}

/// The cell under a pointer offset from the grid's top-left (in pixels),
/// clamped to the grid. A missing cell measurement maps to 0.
pub fn wheel_cell(
    offset_x: f64,
    offset_y: f64,
    cell_w: f64,
    cell_h: f64,
    cols: usize,
    rows: usize,
) -> Cell {
    let axis = |offset: f64, size: f64, count: usize| {
        if size.is_finite() && size > 0.0 {
            clamp_axis(offset / size, count)
        } else {
            0
        }
    };
    Cell {
        column: axis(offset_x, cell_w, cols),
        row: axis(offset_y, cell_h, rows),
    }
}

/// The cursor's cell, clamped to the grid.
pub fn cursor_cell(cursor_x: f64, cursor_y: f64, cols: usize, rows: usize) -> Cell {
    Cell {
        column: clamp_axis(cursor_x, cols),
        row: clamp_axis(cursor_y, rows),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAN: f64 = f64::NAN;
    const INF: f64 = f64::INFINITY;

    fn d(rows: f64, cols: f64) -> Dims {
        Dims::new(rows, cols)
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-5
    }

    fn wl(lines: i32, remainder: f64) -> WheelLines {
        WheelLines { lines, remainder }
    }

    fn line(delta: f64, row: f64, prev: f64, rows: f64) -> WheelLines {
        accumulate_wheel_lines(delta, row, prev, WheelDeltaMode::Line, rows)
    }

    fn page(delta: f64, row: f64, prev: f64, rows: f64) -> WheelLines {
        accumulate_wheel_lines(delta, row, prev, WheelDeltaMode::Page, rows)
    }

    fn cell(column: usize, row: usize) -> Cell {
        Cell { column, row }
    }

    // ---- clamp_pty_size

    #[test]
    fn clamp_floors_rows_below_the_minimum() {
        assert_eq!(clamp_pty_size(d(1.0, 80.0)), d(4.0, 80.0));
    }

    #[test]
    fn clamp_floors_cols_below_the_minimum() {
        assert_eq!(clamp_pty_size(d(24.0, 3.0)), d(24.0, 10.0));
    }

    #[test]
    fn clamp_floors_both_axes_together() {
        assert_eq!(clamp_pty_size(d(0.0, 0.0)), Dims::from(MIN_PTY));
    }

    #[test]
    fn clamp_passes_values_above_the_floor_unchanged() {
        assert_eq!(clamp_pty_size(d(40.0, 120.0)), d(40.0, 120.0));
    }

    // ---- dims_are_sane

    #[test]
    fn sane_rejects_a_missing_proposal() {
        assert!(!dims_are_sane(None));
    }

    #[test]
    fn sane_rejects_a_zero_axis() {
        assert!(!dims_are_sane(Some(d(0.0, 80.0))));
        assert!(!dims_are_sane(Some(d(24.0, 0.0))));
    }

    #[test]
    fn sane_rejects_negatives() {
        assert!(!dims_are_sane(Some(d(-1.0, 80.0))));
    }

    #[test]
    fn sane_rejects_non_finite_measurements() {
        assert!(!dims_are_sane(Some(d(NAN, 80.0))));
        assert!(!dims_are_sane(Some(d(24.0, INF))));
    }

    #[test]
    fn sane_accepts_a_positive_finite_proposal() {
        assert!(dims_are_sane(Some(d(24.0, 80.0))));
    }

    // ---- dims_equal

    #[test]
    fn equal_for_identical_geometry() {
        assert!(dims_equal(d(24.0, 80.0), d(24.0, 80.0)));
    }

    #[test]
    fn not_equal_when_rows_differ() {
        assert!(!dims_equal(d(24.0, 80.0), d(25.0, 80.0)));
    }

    #[test]
    fn not_equal_when_cols_differ() {
        assert!(!dims_equal(d(24.0, 80.0), d(24.0, 81.0)));
    }

    // ---- size_to_send

    #[test]
    fn nothing_is_sent_while_unmeasured_even_at_a_plausible_size() {
        assert_eq!(size_to_send(false, d(24.0, 80.0)), None);
        assert_eq!(size_to_send(false, d(50.0, 200.0)), None);
    }

    #[test]
    fn the_measured_size_is_sent() {
        assert_eq!(
            size_to_send(true, d(50.0, 200.0)),
            Some(PtySize::new(50, 200))
        );
    }

    #[test]
    fn a_measured_size_is_clamped_up_to_the_minimum() {
        assert_eq!(size_to_send(true, d(2.0, 5.0)), Some(MIN_PTY));
    }

    #[test]
    fn a_degenerate_size_is_not_sent_even_when_measured() {
        assert_eq!(size_to_send(true, d(0.0, 80.0)), None);
        assert_eq!(size_to_send(true, d(24.0, NAN)), None);
    }

    // ---- accumulate_wheel_lines

    #[test]
    fn a_sub_line_delta_accumulates_without_a_line() {
        let r = accumulate_wheel_pixels(10.0, 17.0, 0.0);
        assert_eq!(r.lines, 0);
        assert!(close(r.remainder, 10.0 / 17.0));
    }

    #[test]
    fn the_remainder_carries_across_calls() {
        let first = accumulate_wheel_pixels(10.0, 17.0, 0.0);
        let second = accumulate_wheel_pixels(10.0, 17.0, first.remainder);
        assert_eq!(second.lines, 1);
        assert!(close(second.remainder, 20.0 / 17.0 - 1.0));
    }

    #[test]
    fn one_row_of_pixels_is_exactly_one_line() {
        assert_eq!(accumulate_wheel_pixels(17.0, 17.0, 0.0), wl(1, 0.0));
    }

    #[test]
    fn a_large_delta_is_many_lines() {
        assert_eq!(accumulate_wheel_pixels(170.0, 17.0, 0.0).lines, 10);
    }

    #[test]
    fn upward_scrolling_keeps_its_sign() {
        assert_eq!(accumulate_wheel_pixels(-17.0, 17.0, 0.0), wl(-1, 0.0));
        let r = accumulate_wheel_pixels(-10.0, 17.0, 0.0);
        assert_eq!(r.lines, 0);
        assert!(close(r.remainder, -10.0 / 17.0));
    }

    #[test]
    fn a_bad_row_height_never_yields_nan() {
        for bad in [0.0, -5.0, NAN, INF, -INF] {
            let r = accumulate_wheel_pixels(FALLBACK_ROW_PX, bad, 0.0);
            assert!(r.remainder.is_finite());
            assert_eq!(r.lines, 1, "{bad}");
        }
    }

    #[test]
    fn a_non_finite_delta_is_no_movement() {
        assert_eq!(accumulate_wheel_pixels(NAN, 17.0, 0.0), wl(0, 0.0));
        assert_eq!(accumulate_wheel_pixels(INF, 17.0, 0.0), wl(0, 0.0));
    }

    #[test]
    fn a_non_finite_prior_remainder_is_zero() {
        assert_eq!(accumulate_wheel_pixels(17.0, 17.0, NAN).lines, 1);
    }

    #[test]
    fn a_reversal_drops_the_opposite_remainder() {
        let r = accumulate_wheel_pixels(-5.0, 17.0, 0.9);
        assert_eq!(r.lines, 0);
        assert!(r.remainder < 0.0);
        assert!(close(r.remainder, -5.0 / 17.0));
    }

    #[test]
    fn a_same_sign_remainder_is_kept() {
        let r = accumulate_wheel_pixels(5.0, 17.0, 0.5);
        assert!(close(r.remainder, 0.5 + 5.0 / 17.0));
    }

    // ---- delta modes

    #[test]
    fn pixel_mode_is_the_default() {
        assert_eq!(
            accumulate_wheel_pixels(34.0, 17.0, 0.0),
            accumulate_wheel_lines(34.0, 17.0, 0.0, WheelDeltaMode::Pixel, 40.0)
        );
        assert_eq!(accumulate_wheel_pixels(34.0, 17.0, 0.0).lines, 2);
    }

    #[test]
    fn line_deltas_pass_through_whatever_the_row_height() {
        assert_eq!(line(3.0, 17.0, 0.0, 40.0), wl(3, 0.0));
        assert_eq!(line(-3.0, 0.0, 0.0, 40.0), wl(-3, 0.0));
    }

    #[test]
    fn fractional_line_deltas_carry() {
        let first = line(0.5, 17.0, 0.0, 40.0);
        assert_eq!(first.lines, 0);
        let second = line(0.75, 17.0, first.remainder, 40.0);
        assert_eq!(second.lines, 1);
        assert!(close(second.remainder, 0.25));
    }

    #[test]
    fn page_deltas_multiply_by_the_row_count() {
        assert_eq!(page(1.0, 17.0, 0.0, 40.0), wl(40, 0.0));
        assert_eq!(page(-1.0, 17.0, 0.0, 30.0).lines, -30);
    }

    #[test]
    fn a_page_is_one_line_when_the_row_count_is_unusable() {
        for bad in [0.0, -3.0, NAN] {
            assert_eq!(page(1.0, 17.0, 0.0, bad).lines, 1, "{bad}");
        }
    }

    #[test]
    fn line_mode_drops_an_opposite_remainder_too() {
        let r = line(-0.5, 17.0, 0.9, 40.0);
        assert_eq!(r.lines, 0);
        assert!(close(r.remainder, -0.5));
    }

    // ---- extreme deltas

    #[test]
    fn a_huge_pixel_delta_is_capped_and_drops_the_carry() {
        assert_eq!(
            accumulate_wheel_pixels(1e9, 17.0, 0.0),
            wl(WHEEL_LINES_CAP, 0.0)
        );
        assert_eq!(
            accumulate_wheel_pixels(-1e9, 17.0, 0.0),
            wl(-WHEEL_LINES_CAP, 0.0)
        );
    }

    #[test]
    fn line_and_page_modes_are_capped() {
        assert_eq!(line(500.0, 17.0, 0.0, 40.0).lines, WHEEL_LINES_CAP);
        assert_eq!(page(10.0, 17.0, 0.0, 40.0).lines, WHEEL_LINES_CAP);
    }

    #[test]
    fn a_delta_exactly_at_the_cap_is_not_capped() {
        assert_eq!(
            line(f64::from(WHEEL_LINES_CAP), 17.0, 0.0, 40.0),
            wl(WHEEL_LINES_CAP, 0.0)
        );
    }

    // ---- wheel_cell

    #[test]
    fn an_interior_point_maps_to_its_cell() {
        assert_eq!(wheel_cell(25.0, 40.0, 10.0, 20.0, 80, 24), cell(2, 2));
    }

    #[test]
    fn the_top_left_corner_is_0_0() {
        assert_eq!(wheel_cell(0.0, 0.0, 10.0, 20.0, 80, 24), cell(0, 0));
    }

    #[test]
    fn the_last_pixel_is_the_last_cell() {
        assert_eq!(wheel_cell(799.9, 479.9, 10.0, 20.0, 80, 24), cell(79, 23));
    }

    #[test]
    fn points_past_the_right_and_bottom_edge_clamp() {
        assert_eq!(wheel_cell(800.0, 480.0, 10.0, 20.0, 80, 24), cell(79, 23));
        assert_eq!(wheel_cell(5000.0, 5000.0, 10.0, 20.0, 80, 24), cell(79, 23));
    }

    #[test]
    fn points_before_the_left_and_top_edge_clamp() {
        assert_eq!(wheel_cell(-5.0, -1.0, 10.0, 20.0, 80, 24), cell(0, 0));
    }

    #[test]
    fn an_unusable_cell_size_or_grid_maps_to_0() {
        assert_eq!(wheel_cell(25.0, 40.0, 0.0, NAN, 80, 24), cell(0, 0));
        assert_eq!(wheel_cell(25.0, 40.0, 10.0, 20.0, 0, 0), cell(0, 0));
        assert_eq!(wheel_cell(NAN, INF, 10.0, 20.0, 80, 24), cell(0, 0));
    }

    // ---- cursor_cell

    #[test]
    fn an_in_grid_cursor_passes_through() {
        assert_eq!(cursor_cell(12.0, 7.0, 80, 24), cell(12, 7));
    }

    #[test]
    fn a_cursor_past_the_edges_clamps() {
        assert_eq!(cursor_cell(80.0, 24.0, 80, 24), cell(79, 23));
        assert_eq!(cursor_cell(-1.0, -3.0, 80, 24), cell(0, 0));
    }

    #[test]
    fn an_empty_grid_or_non_finite_cursor_maps_to_0() {
        assert_eq!(cursor_cell(5.0, 5.0, 0, 0), cell(0, 0));
        assert_eq!(cursor_cell(NAN, INF, 80, 24), cell(0, 0));
    }

    // ---- the two-frame stability check (new: the TS loop lived in the component)

    #[test]
    fn two_equal_frames_commit() {
        let mut f = FitStabilizer::new();
        assert_eq!(f.tick(true, Some(d(24.0, 80.0))), FitStep::Wait);
        assert_eq!(
            f.tick(true, Some(d(24.0, 80.0))),
            FitStep::Commit(Some(d(24.0, 80.0)))
        );
        assert_eq!(f.tick(true, Some(d(30.0, 90.0))), FitStep::Idle);
    }

    #[test]
    fn a_changing_proposal_keeps_waiting_until_it_settles() {
        let mut f = FitStabilizer::new();
        assert_eq!(f.tick(true, Some(d(24.0, 80.0))), FitStep::Wait);
        assert_eq!(f.tick(true, Some(d(25.0, 80.0))), FitStep::Wait);
        assert_eq!(f.tick(true, Some(d(25.0, 81.0))), FitStep::Wait);
        assert_eq!(
            f.tick(true, Some(d(25.0, 81.0))),
            FitStep::Commit(Some(d(25.0, 81.0)))
        );
        assert_eq!(f.frames(), 4);
    }

    #[test]
    fn unusable_proposals_neither_count_as_stable_nor_reset_the_last_one() {
        let mut f = FitStabilizer::new();
        assert_eq!(f.tick(true, Some(d(24.0, 80.0))), FitStep::Wait);
        assert_eq!(f.tick(true, None), FitStep::Wait);
        assert_eq!(f.tick(true, Some(d(0.0, 80.0))), FitStep::Wait);
        assert_eq!(
            f.tick(true, Some(d(24.0, 80.0))),
            FitStep::Commit(Some(d(24.0, 80.0)))
        );
    }

    #[test]
    fn after_the_frame_budget_the_last_usable_proposal_commits() {
        let mut f = FitStabilizer::new();
        for i in 0..MAX_FIT_FRAMES - 1 {
            let step = f.tick(true, Some(d(20.0 + f64::from(i), 80.0)));
            assert_eq!(step, FitStep::Wait, "frame {i}");
        }
        assert_eq!(
            f.tick(true, Some(d(99.0, 80.0))),
            FitStep::Commit(Some(d(99.0, 80.0)))
        );
    }

    #[test]
    fn a_budget_with_no_usable_proposal_commits_nothing() {
        let mut f = FitStabilizer::new();
        for _ in 0..MAX_FIT_FRAMES - 1 {
            assert_eq!(f.tick(true, None), FitStep::Wait);
        }
        assert_eq!(f.tick(true, None), FitStep::Commit(None));
    }

    #[test]
    fn a_hidden_host_abandons_without_a_size() {
        let mut f = FitStabilizer::new();
        assert_eq!(f.tick(true, Some(d(24.0, 80.0))), FitStep::Wait);
        assert_eq!(f.tick(false, Some(d(24.0, 80.0))), FitStep::Abandon);
        assert_eq!(f.tick(true, Some(d(24.0, 80.0))), FitStep::Idle);
        // A fresh loop starts over.
        let mut g = FitStabilizer::new();
        assert_eq!(g.tick(false, None), FitStep::Abandon);
        assert_eq!(g.frames(), 0);
    }

    #[test]
    fn a_committed_size_is_what_size_to_send_ships() {
        let mut f = FitStabilizer::new();
        f.tick(true, Some(d(2.0, 5.0)));
        let FitStep::Commit(Some(c)) = f.tick(true, Some(d(2.0, 5.0))) else {
            panic!("no commit");
        };
        assert_eq!(size_to_send(true, c), Some(MIN_PTY));
        assert_eq!(
            size_to_send(true, d(1e9, 80.0)),
            Some(PtySize::new(u16::MAX, 80))
        );
    }
}
