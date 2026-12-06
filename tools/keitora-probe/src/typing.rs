//! The typing workload's pure logic, ported from the spike's runner: seeded
//! keys, the state machine that matches each typed key to its echo on screen
//! and times it hop by hop, and the statistics and results file shape (the
//! same JSON the spike wrote, so runs compare directly). Nothing here touches
//! herdr or a clock: every input carries its own time.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{duration_ms, round_ms};
use keitora_term::model::TermModel;

/// The bare prompt a Scratch pane's cmd shows (`CMD_SWITCH` sets `prompt ^>`).
pub const PROMPT: &str = ">";

// ---- seeded input -----------------------------------------------------------

/// xorshift64*: small, fast, and the same sequence on every machine.
#[derive(Debug, Clone)]
pub struct XorShift(u64);

impl XorShift {
    /// A zero seed would stick at zero, so it is replaced with a fixed one.
    pub fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A value in `0..n` (`n > 0`).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    /// One byte of `set`.
    pub fn pick(&mut self, set: &[u8]) -> u8 {
        set[self.below(set.len() as u64) as usize]
    }
}

/// What typed keys are drawn from: no Enter, no shell metacharacters.
pub const KEY_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// `n` keys drawn from [`KEY_ALPHABET`].
pub fn typing_keys(seed: u64, n: usize) -> Vec<char> {
    let mut rng = XorShift::new(seed);
    (0..n).map(|_| rng.pick(KEY_ALPHABET) as char).collect()
}

/// Where typing starts: the cursor, when it sits right after a bare [`PROMPT`]
/// on its own row (the shell is idle at the prompt).
pub fn prompt_start(model: &TermModel, prompt: &str) -> Option<GridPos> {
    let (row, col) = model.cursor();
    (col == prompt.chars().count() && model.row_text(row) == prompt).then_some(GridPos { row, col })
}

// ---- typing -----------------------------------------------------------------

/// A cell position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridPos {
    pub row: usize,
    pub col: usize,
}

/// Each key's timing points.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyRecord {
    pub ch: char,
    /// After encoding (Keitora's `t0`).
    pub injected: Option<Instant>,
    pub stdin: Option<Instant>,
    /// The first output read (a pump that changed the model) after the stdin
    /// write, whatever it held.
    pub first_frame: Option<Instant>,
    /// When the output that showed the echo was read.
    pub echo_frame: Option<Instant>,
    /// When the first output with the cursor past the echoed glyph was read.
    pub cursor_frame: Option<Instant>,
    /// The column the echo landed in.
    pub col: Option<usize>,
    /// The echo sits at a line wrap (the last column, or the first column of a
    /// continued row), where the cursor jumps rows.
    pub wrap: bool,
    /// Where `injected` fell within the 15.625 ms tick, `[0, 1)`.
    pub inject_phase: Option<f64>,
    /// Where `stdin` fell within the tick.
    pub stdin_phase: Option<f64>,
    /// How late the injector woke against its schedule, in ms.
    pub inject_late_ms: Option<f64>,
    /// When the model that showed the echo was applied.
    pub applied: Option<Instant>,
    /// The model version that first showed the echo.
    pub applied_version: Option<u64>,
    /// The first paint of a model version at or after `applied_version`.
    pub painted: Option<Instant>,
    /// Not echoed within the timeout.
    pub dropped: bool,
}

impl KeyRecord {
    fn new(ch: char) -> Self {
        Self {
            ch,
            injected: None,
            stdin: None,
            first_frame: None,
            echo_frame: None,
            cursor_frame: None,
            col: None,
            wrap: false,
            inject_phase: None,
            stdin_phase: None,
            inject_late_ms: None,
            applied: None,
            applied_version: None,
            painted: None,
            dropped: false,
        }
    }
}

/// Matches each typed key to its echo on screen and records its timing.
///
/// Echoes are matched relative to the cursor when typing started, wrapping at
/// the grid width and allowing for the screen scrolling up as the line grows.
/// A key not echoed within the timeout counts as dropped, and later echoes are
/// then matched past it. Dropped is final: if the key's echo shows up after
/// all, it is not counted as echoed and gets no timings, so every key is
/// echoed, dropped or pending, and `echoed + dropped <= keys` always holds.
#[derive(Debug, Clone)]
pub struct TypingRun {
    keys: Vec<KeyRecord>,
    start: GridPos,
    timeout: Duration,
    last_frame_read: Option<Instant>,
    /// The first key neither echoed nor dropped. Keys are injected in order
    /// and echoes match in order, so every key before it is settled.
    pending: usize,
    matched: Matched,
}

/// The last match, kept so a new model only walks the keys not matched yet.
#[derive(Debug, Clone, Default)]
struct Matched {
    /// Each key's cell (`row * cols + col`) under `origin`.
    cells: Vec<Option<usize>>,
    /// The scroll origin that explained the most keys; `None` until a key
    /// matched.
    origin: Option<usize>,
    /// The grid width the cells were computed at.
    cols: usize,
    /// Where the walk stopped: the first unmatched key and its cell.
    next_key: usize,
    next_cell: usize,
    /// Full rescans so far (a resumed match costs only its tail).
    rescans: usize,
}

/// How many of the last matched keys are re-checked before a match resumes.
/// A scroll or a repaint moves them, which forces a full rescan.
const MATCH_TAIL: usize = 8;

/// Walk cells from `cell` and keys from `from`, in order: a matching cell
/// matches the key (`on_match(key, cell)`), a dropped key is skipped, anything
/// else stops. Returns where it stopped (key index, cell).
fn walk_keys(
    keys: &[KeyRecord],
    model: &TermModel,
    cols: usize,
    from: usize,
    mut cell: usize,
    mut on_match: impl FnMut(usize, usize),
) -> (usize, usize) {
    for (i, k) in keys.iter().enumerate().skip(from) {
        if model.char_at(cell / cols, cell % cols) == Some(k.ch) {
            on_match(i, cell);
            cell += 1;
        } else if !k.dropped {
            return (i, cell);
        }
    }
    (keys.len(), cell)
}

/// Nothing is drawn at `cell` yet (blank, or past the grid): a walk that
/// stopped there is only waiting for the next echo.
fn cell_is_blank(model: &TermModel, cols: usize, cell: usize) -> bool {
    model
        .char_at(cell / cols, cell % cols)
        .is_none_or(|c| c == ' ')
}

/// The drop timeout.
pub const DROP_TIMEOUT: Duration = Duration::from_secs(2);

impl TypingRun {
    pub fn new(keys: &[char], start: GridPos, timeout: Duration) -> Self {
        Self {
            keys: keys.iter().map(|&c| KeyRecord::new(c)).collect(),
            start,
            timeout,
            last_frame_read: None,
            pending: 0,
            matched: Matched {
                cells: vec![None; keys.len()],
                ..Matched::default()
            },
        }
    }

    pub fn key_injected(&mut self, i: usize, t: Instant) {
        if let Some(k) = self.keys.get_mut(i) {
            k.injected.get_or_insert(t);
        }
    }

    pub fn stdin_written(&mut self, i: usize, t: Instant) {
        if let Some(k) = self.keys.get_mut(i) {
            k.stdin.get_or_insert(t);
        }
    }

    /// Key `i`'s tick phase at injection, and how late the injector was.
    pub fn inject_phase(&mut self, i: usize, phase: f64, late_ms: Option<f64>) {
        if let Some(k) = self.keys.get_mut(i) {
            k.inject_phase.get_or_insert(phase);
            if k.inject_late_ms.is_none() {
                k.inject_late_ms = late_ms;
            }
        }
    }

    /// Key `i`'s tick phase at the stdin write.
    pub fn stdin_phase(&mut self, i: usize, phase: f64) {
        if let Some(k) = self.keys.get_mut(i) {
            k.stdin_phase.get_or_insert(phase);
        }
    }

    /// Output was read from the pane's stream at `t` (a pump that changed the
    /// model). It is the first output for every key already written to stdin
    /// by then (output read earlier but handled later in the same batch does
    /// not count for a later key).
    pub fn frame_read(&mut self, t: Instant) {
        self.last_frame_read = Some(t);
        for k in &mut self.keys {
            if k.stdin.is_some_and(|s| s <= t) && k.first_frame.is_none() {
                k.first_frame = Some(t);
            }
        }
    }

    /// The model applied the last output read at `t`, becoming `version`, so a
    /// later paint can tell which echoes it showed.
    pub fn model_applied(&mut self, model: &TermModel, t: Instant, version: u64) {
        self.tick(t);
        self.rematch(model);
        let frame = self.last_frame_read;
        let cols = usize::from(model.size().0).max(1);
        let (crow, ccol) = model.cursor();
        let cursor = crow * cols + ccol;
        for (k, &cell) in self.keys.iter_mut().zip(&self.matched.cells) {
            let Some(cell) = cell else { continue };
            // A late echo of a dropped key stays dropped and is not counted as
            // echoed (it still aligns the match), so echoed + dropped <= keys.
            if k.applied.is_none() && !k.dropped {
                k.applied = Some(t);
                k.applied_version = Some(version);
                k.echo_frame = frame;
                let col = cell % cols;
                k.col = Some(col);
                k.wrap = col + 1 == cols || col == 0;
            }
            // The cursor has moved past the glyph: strictly after its cell, so
            // a cursor still held on the glyph's cell (or left there pending a
            // wrap) does not count.
            if k.applied.is_some() && k.cursor_frame.is_none() && cursor > cell {
                k.cursor_frame = frame;
            }
        }
        self.settle();
    }

    /// Model `version` was painted at `t`: it shows every echo applied at that
    /// version or before.
    pub fn painted(&mut self, version: u64, t: Instant) {
        for k in &mut self.keys {
            if k.applied_version.is_some_and(|v| v <= version) && k.painted.is_none() {
                k.painted = Some(t);
            }
        }
    }

    /// Mark keys injected more than the timeout ago and still not echoed.
    /// Amortised O(1): keys are injected in order, so only the oldest
    /// unsettled key can be the next to time out.
    pub fn tick(&mut self, now: Instant) {
        self.settle();
        while let Some(k) = self.keys.get_mut(self.pending) {
            match k.injected {
                Some(t0) if now.saturating_duration_since(t0) >= self.timeout => {
                    k.dropped = true;
                    self.settle();
                }
                _ => break,
            }
        }
    }

    /// Move `pending` past every key already echoed or dropped.
    fn settle(&mut self) {
        while self
            .keys
            .get(self.pending)
            .is_some_and(|k| k.applied.is_some() || k.dropped)
        {
            self.pending += 1;
        }
    }

    /// Every key echoed or dropped.
    pub fn is_done(&self) -> bool {
        self.pending >= self.keys.len()
    }

    /// Every echoed key has been painted.
    pub fn all_painted(&self) -> bool {
        self.keys
            .iter()
            .all(|k| k.applied.is_none() || k.painted.is_some())
    }

    pub fn records(&self) -> &[KeyRecord] {
        &self.keys
    }

    /// Keys whose echo was applied (never a dropped one).
    pub fn echoed(&self) -> usize {
        self.keys.iter().filter(|k| k.applied.is_some()).count()
    }

    pub fn dropped(&self) -> usize {
        self.keys.iter().filter(|k| k.dropped).count()
    }

    /// Update which keys `model` shows (each one's cell in `matched`).
    ///
    /// Resumes from the last winning scroll origin at the first unmatched
    /// key, once the last few matched keys are confirmed still in their
    /// cells. If they moved (a scroll, a repaint), or the walk stops on a cell
    /// holding some other glyph (such as a late echo of a dropped key), it
    /// falls back to [`Self::rescan`].
    fn rematch(&mut self, model: &TermModel) {
        let cols = usize::from(model.size().0).max(1);
        let keys = &self.keys;
        let m = &mut self.matched;
        if m.origin.is_some() && m.cols == cols {
            let tail_holds = m.cells[..m.next_key]
                .iter()
                .enumerate()
                .rev()
                .filter_map(|(i, c)| c.map(|c| (i, c)))
                .take(MATCH_TAIL)
                .all(|(i, c)| model.char_at(c / cols, c % cols) == Some(keys[i].ch));
            if tail_holds {
                let cells = &mut m.cells;
                let (key, cell) = walk_keys(keys, model, cols, m.next_key, m.next_cell, |i, c| {
                    cells[i] = Some(c);
                });
                if key == keys.len() || cell_is_blank(model, cols, cell) {
                    (m.next_key, m.next_cell) = (key, cell);
                    return;
                }
            }
        }
        self.rescan(model, cols);
    }

    /// Try every upward scroll of the start row and keep the one that
    /// explains the most keys (the smallest scroll, on a tie). Counts first,
    /// then fills the one cell buffer for the winner.
    fn rescan(&mut self, model: &TermModel, cols: usize) {
        let mut best: Option<(usize, usize)> = None;
        for scroll in 0..=self.start.row {
            let origin = (self.start.row - scroll) * cols + self.start.col;
            let mut count = 0;
            walk_keys(&self.keys, model, cols, 0, origin, |_, _| count += 1);
            if count > best.map_or(0, |(n, _)| n) {
                best = Some((count, origin));
            }
        }
        let m = &mut self.matched;
        m.rescans += 1;
        m.cells.fill(None);
        m.cols = cols;
        m.origin = best.map(|(_, o)| o);
        let Some(origin) = m.origin else {
            (m.next_key, m.next_cell) = (0, 0);
            return;
        };
        let cells = &mut m.cells;
        (m.next_key, m.next_cell) = walk_keys(&self.keys, model, cols, 0, origin, |i, c| {
            cells[i] = Some(c)
        });
    }

    /// Per-hop samples in milliseconds, named after Keitora's probe hops where
    /// one exists. Dropped keys are left out.
    ///
    /// The three server round-trip hops (`stdin_to_first_frame`,
    /// `stdin_to_echo_frame`, `stdin_to_cursor_frame`) leave wrap keys out;
    /// those go to `<hop>.wrap`. Non-wrap keys are also binned by the tick
    /// phase of their stdin write, as `<hop>.tick_q1` to `<hop>.tick_q4`. The
    /// phases themselves are `inject_tick_phase` and `stdin_tick_phase`
    /// (unitless), and the injector's lateness is `injector_late`.
    pub fn hops(&self) -> BTreeMap<String, Vec<f64>> {
        let ms = ms_between;
        let mut out: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for k in self.keys.iter().filter(|k| !k.dropped) {
            let pairs = [
                ("t0_to_stdin", ms(k.injected, k.stdin)),
                ("t0_to_frame_received", ms(k.injected, k.first_frame)),
                ("t0_to_echo_frame", ms(k.injected, k.echo_frame)),
                ("t0_to_write_done", ms(k.injected, k.applied)),
                ("t0_to_painted", ms(k.injected, k.painted)),
                ("frame_read_to_painted", ms(k.echo_frame, k.painted)),
            ];
            for (name, v) in pairs {
                if let Some(v) = v {
                    out.entry(name.to_string()).or_default().push(v);
                }
            }
            let round_trip = [
                ("stdin_to_first_frame", ms(k.stdin, k.first_frame)),
                ("stdin_to_echo_frame", ms(k.stdin, k.echo_frame)),
                ("stdin_to_cursor_frame", ms(k.stdin, k.cursor_frame)),
            ];
            for (name, v) in round_trip {
                if let Some(v) = v {
                    push_round_trip(&mut out, name, v, k.wrap, k.stdin_phase);
                }
            }
            let extras = [
                ("inject_tick_phase", k.inject_phase),
                ("stdin_tick_phase", k.stdin_phase),
                ("injector_late", k.inject_late_ms),
            ];
            for (name, v) in extras {
                if let Some(v) = v {
                    out.entry(name.to_string()).or_default().push(v);
                }
            }
        }
        out
    }

    /// Keys tagged as wrap keys (dropped keys left out).
    pub fn wraps(&self) -> usize {
        self.keys.iter().filter(|k| k.wrap && !k.dropped).count()
    }
}

// ---- statistics -------------------------------------------------------------

/// From `a` to `b` in milliseconds (0 when `b` is earlier), if both are known.
pub fn ms_between(a: Option<Instant>, b: Option<Instant>) -> Option<f64> {
    Some(duration_ms(b?.saturating_duration_since(a?)))
}

/// Add one round-trip sample `v` for hop `name`: a wrap key's goes to
/// `<name>.wrap` only; any other key's goes to `name` and, when its tick phase
/// is known, also to `<name>.tick_q1` … `<name>.tick_q4`.
pub fn push_round_trip(
    out: &mut BTreeMap<String, Vec<f64>>,
    name: &str,
    v: f64,
    wrap: bool,
    phase: Option<f64>,
) {
    if wrap {
        out.entry(format!("{name}.wrap")).or_default().push(v);
        return;
    }
    out.entry(name.to_string()).or_default().push(v);
    if let Some(p) = phase {
        let bin = super::inject::bin_name(super::inject::phase_bin(p, super::inject::PHASE_BINS));
        out.entry(format!("{name}.{bin}")).or_default().push(v);
    }
}

/// Nearest-rank percentile of sorted samples (milliseconds, durations, ...), as
/// Keitora's latency probe and every harness report compute it. The default (`0.0`,
/// zero) for no samples.
pub fn percentile<T: Copy + Default>(sorted: &[T], p: f64) -> T {
    if sorted.is_empty() {
        return T::default();
    }
    let rank = (p / 100.0 * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

/// A summary of samples (milliseconds, or whatever unit they came in).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct Stats {
    pub n: usize,
    pub min: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
    /// The nearest-rank median (the same as `p50`).
    pub median: f64,
    /// `max - min`.
    pub spread: f64,
    /// Hitches: samples strictly greater than 16.7 ms (a missed 60 Hz frame). The
    /// thresholds assume the samples are milliseconds. Absent from older reports (zero).
    #[serde(default)]
    pub over_16_7: u32,
    /// Samples strictly greater than 33 ms (two missed 60 Hz frames).
    #[serde(default)]
    pub over_33: u32,
    /// Samples strictly greater than 100 ms (a visible stall).
    #[serde(default)]
    pub over_100: u32,
}

impl Stats {
    pub fn of(samples: &[f64]) -> Self {
        let mut s = samples.to_vec();
        s.sort_by(f64::total_cmp);
        let (min, max) = match (s.first(), s.last()) {
            (Some(&a), Some(&b)) => (a, b),
            _ => (0.0, 0.0),
        };
        let p50 = round3(percentile(&s, 50.0));
        let over = |limit: f64| s.iter().filter(|&&v| v > limit).count() as u32;
        Self {
            n: s.len(),
            min: round3(min),
            p50,
            p95: round3(percentile(&s, 95.0)),
            p99: round3(percentile(&s, 99.0)),
            max: round3(max),
            median: p50,
            spread: round3(max - min),
            over_16_7: over(16.7),
            over_33: over(33.0),
            over_100: over(100.0),
        }
    }
}

/// Three decimals: microseconds when the unit is milliseconds, which is all
/// the clock is good for, and the results stay readable.
fn round3(x: f64) -> f64 {
    round_ms(x, 3)
}

// ---- results ----------------------------------------------------------------

/// One workload run (one repeat).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct RunResult {
    /// `typing`, `typing_under_load`, `burst_all`, `switch`, …
    pub workload: String,
    pub repeat: u32,
    /// Why the run is flagged rather than averaged (drops, a timeout).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flagged: Option<String>,
    /// Per-hop statistics.
    #[serde(default)]
    pub hops: BTreeMap<String, Stats>,
    /// Single values (totals, counts).
    #[serde(default)]
    pub values: BTreeMap<String, f64>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// A results file. Written only through [`super::scrub::write_public_json`],
/// which scrubs it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Results {
    /// `spike` or `reference`.
    pub app: String,
    pub host: String,
    /// Absolute while running; becomes a placeholder once scrubbed.
    pub run_root: String,
    /// The spike's own process names only.
    #[serde(default)]
    pub processes: Vec<String>,
    /// OS build, GPU, herdr and gpui-kit versions, build profile, and so on.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub runs: Vec<RunResult>,
}

/// One repeat of a latency workload as a [`RunResult`]: per-hop statistics of
/// `samples`, flagged when keys dropped or the run timed out.
pub fn latency_result(
    workload: &str,
    repeat: u32,
    samples: &BTreeMap<String, Vec<f64>>,
    flagged: Option<String>,
) -> RunResult {
    RunResult {
        workload: workload.to_string(),
        repeat,
        flagged,
        hops: samples
            .iter()
            .map(|(k, v)| (k.clone(), Stats::of(v)))
            .collect(),
        ..RunResult::default()
    }
}

/// The summary row of a latency workload (`repeat` 0): every hop's samples
/// pooled over the repeats that were **not** flagged. Flagged repeats are
/// counted, never averaged in.
pub fn pooled(workload: &str, repeats: &[(bool, BTreeMap<String, Vec<f64>>)]) -> RunResult {
    let mut all: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut used = 0;
    for (flagged, samples) in repeats {
        if *flagged {
            continue;
        }
        used += 1;
        for (k, v) in samples {
            all.entry(k.clone()).or_default().extend_from_slice(v);
        }
    }
    let mut r = latency_result(workload, 0, &all, None);
    r.values.insert("repeats_pooled".into(), used as f64);
    r.values
        .insert("repeats_flagged".into(), (repeats.len() - used) as f64);
    r.notes
        .push("repeat 0 pools the samples of every unflagged repeat".into());
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_term::stream::Screen;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    #[test]
    fn generator_is_deterministic() {
        let a: Vec<u64> = {
            let mut r = XorShift::new(42);
            (0..5).map(|_| r.next_u64()).collect()
        };
        let b: Vec<u64> = {
            let mut r = XorShift::new(42);
            (0..5).map(|_| r.next_u64()).collect()
        };
        assert_eq!(a, b);
        assert_ne!(a, {
            let mut r = XorShift::new(43);
            (0..5).map(|_| r.next_u64()).collect::<Vec<_>>()
        });
        assert_ne!(XorShift::new(0).next_u64(), 0, "zero seed still moves");
        assert_eq!(typing_keys(7, 500), typing_keys(7, 500));
        assert_ne!(typing_keys(7, 50), typing_keys(8, 50));
    }

    #[test]
    fn typing_keys_stay_in_the_alphabet() {
        let keys = typing_keys(1, 2000);
        assert_eq!(keys.len(), 2000);
        assert!(keys
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
        // Both halves of the alphabet show up.
        assert!(keys.iter().any(char::is_ascii_digit));
        assert!(keys.iter().any(char::is_ascii_lowercase));
    }

    /// A model at `cols`×`rows` with the cursor at `start`.
    fn model_at(cols: u16, rows: u16, start: GridPos) -> TermModel {
        let mut m = TermModel::new(cols, rows);
        let pos = format!("\x1b[{};{}H", start.row + 1, start.col + 1);
        m.feed(pos.as_bytes());
        m
    }

    #[test]
    fn typing_matches_echoes_and_wraps() {
        let base = Instant::now();
        let keys: Vec<char> = "abcdefgh".chars().collect();
        let start = GridPos { row: 1, col: 6 };
        let mut m = model_at(8, 4, start);
        m.feed(b"\x1b[2;1H>     ");
        let mut run = TypingRun::new(&keys, start, DROP_TIMEOUT);
        for (i, &c) in keys.iter().enumerate() {
            let t = i as u64 * 50;
            run.key_injected(i, at(base, t));
            run.stdin_written(i, at(base, t + 1));
            run.frame_read(at(base, t + 5));
            m.feed(c.to_string().as_bytes());
            run.model_applied(&m, at(base, t + 6), i as u64 + 1);
            run.painted(i as u64 + 1, at(base, t + 10));
        }
        // 2 keys on row 1, then 6 wrapped onto row 2.
        assert_eq!(m.row_text(1), ">     ab");
        assert_eq!(m.row_text(2), "cdefgh");
        assert!(run.is_done());
        assert_eq!(run.echoed(), 8);
        assert_eq!(run.dropped(), 0);
        let r = &run.records()[5];
        assert_eq!(r.stdin, Some(at(base, 251)));
        assert_eq!(r.first_frame, Some(at(base, 255)));
        assert_eq!(r.echo_frame, Some(at(base, 255)));
        assert_eq!(r.applied, Some(at(base, 256)));
        assert_eq!(r.painted, Some(at(base, 260)));
        let hops = run.hops();
        assert_eq!(hops["t0_to_stdin"], vec![1.0; 8]);
        // 'b' (last column) and 'c' (first column of the continued row) are
        // the wrap keys, reported on their own.
        assert_eq!(hops["stdin_to_first_frame"], vec![4.0; 6]);
        assert_eq!(hops["stdin_to_first_frame.wrap"], vec![4.0; 2]);
        assert_eq!(run.wraps(), 2);
        let wraps: Vec<char> = run
            .records()
            .iter()
            .filter(|k| k.wrap)
            .map(|k| k.ch)
            .collect();
        assert_eq!(wraps, vec!['b', 'c']);
        assert_eq!(run.records()[1].col, Some(7));
        assert_eq!(run.records()[2].col, Some(0));
        // The echo Frame is the key's own; the cursor leaves the last column
        // only with the next key's Frame (the cursor waits there to wrap).
        assert_eq!(hops["stdin_to_echo_frame"], vec![4.0; 6]);
        assert_eq!(hops["stdin_to_cursor_frame"], vec![4.0; 6]);
        assert_eq!(run.records()[1].cursor_frame, Some(at(base, 105)));
        assert_eq!(hops["stdin_to_cursor_frame.wrap"], vec![54.0, 4.0]);
        assert_eq!(hops["t0_to_write_done"], vec![6.0; 8]);
        assert_eq!(hops["t0_to_painted"], vec![10.0; 8]);
        assert_eq!(hops["frame_read_to_painted"], vec![5.0; 8]);
    }

    #[test]
    fn a_held_cursor_delays_the_cursor_frame_not_the_echo_frame() {
        let base = Instant::now();
        let mut m = TermModel::new(20, 3);
        m.feed(b">");
        let start = prompt_start(&m, PROMPT).unwrap();
        let mut run = TypingRun::new(&['a', 'b'], start, DROP_TIMEOUT);
        run.key_injected(0, at(base, 0));
        run.stdin_written(0, at(base, 1));
        // Frame 1 shows the glyph but holds the cursor on its cell.
        run.frame_read(at(base, 20));
        m.feed(b"a\x1b[1;2H");
        run.model_applied(&m, at(base, 21), 1);
        let a = &run.records()[0];
        assert_eq!(a.echo_frame, Some(at(base, 20)));
        assert_eq!(a.cursor_frame, None, "cursor still on the glyph");
        // An unrelated Frame that still holds the cursor changes nothing.
        run.frame_read(at(base, 30));
        m.feed(b"\x1b[1;2H");
        run.model_applied(&m, at(base, 31), 2);
        assert_eq!(run.records()[0].cursor_frame, None);
        // Frame 3 moves the cursor past it.
        run.frame_read(at(base, 41));
        m.feed(b"\x1b[1;3H");
        run.model_applied(&m, at(base, 42), 3);
        let a = &run.records()[0];
        assert_eq!(a.cursor_frame, Some(at(base, 41)));
        assert!(!a.wrap);
        let hops = run.hops();
        assert_eq!(hops["stdin_to_first_frame"], vec![19.0]);
        assert_eq!(hops["stdin_to_echo_frame"], vec![19.0]);
        assert_eq!(hops["stdin_to_cursor_frame"], vec![40.0]);
        // 'b' never came: no samples, and not yet dropped.
        assert_eq!(run.records()[1].echo_frame, None);
    }

    #[test]
    fn round_trips_are_binned_by_the_stdin_tick_phase() {
        let base = Instant::now();
        let keys: Vec<char> = "abcdef".chars().collect();
        let mut m = TermModel::new(40, 3);
        m.feed(b">");
        let start = prompt_start(&m, PROMPT).unwrap();
        let mut run = TypingRun::new(&keys, start, DROP_TIMEOUT);
        let phases = [0.0, 0.1, 0.3, 0.6, 0.9, 0.95];
        for (i, &c) in keys.iter().enumerate() {
            let t = i as u64 * 50;
            run.key_injected(i, at(base, t));
            run.inject_phase(i, phases[i] / 2.0, Some(0.25));
            run.stdin_written(i, at(base, t + 1));
            run.stdin_phase(i, phases[i]);
            run.frame_read(at(base, t + 1 + 10 * (i as u64 + 1)));
            m.feed(c.to_string().as_bytes());
            run.model_applied(&m, at(base, t + 50), i as u64 + 1);
        }
        let hops = run.hops();
        assert_eq!(hops["stdin_to_echo_frame.tick_q1"], vec![10.0, 20.0]);
        assert_eq!(hops["stdin_to_echo_frame.tick_q2"], vec![30.0]);
        assert_eq!(hops["stdin_to_echo_frame.tick_q3"], vec![40.0]);
        assert_eq!(hops["stdin_to_echo_frame.tick_q4"], vec![50.0, 60.0]);
        assert_eq!(hops["stdin_to_first_frame.tick_q4"], vec![50.0, 60.0]);
        assert_eq!(hops["stdin_to_cursor_frame.tick_q2"], vec![30.0]);
        assert_eq!(hops["stdin_tick_phase"], phases.to_vec());
        assert_eq!(hops["inject_tick_phase"][3], 0.3);
        assert_eq!(hops["injector_late"], vec![0.25; 6]);
        // The first value sticks.
        run.stdin_phase(0, 0.99);
        assert_eq!(run.records()[0].stdin_phase, Some(0.0));
        // Without phases there are no bins.
        let mut plain = TypingRun::new(&['a'], start, DROP_TIMEOUT);
        plain.stdin_written(0, at(base, 0));
        plain.frame_read(at(base, 5));
        let mut m = TermModel::new(40, 3);
        m.feed(b">a");
        plain.model_applied(&m, at(base, 6), 1);
        assert!(plain.hops().keys().all(|k| !k.contains("tick_q")));
    }

    #[test]
    fn typing_follows_a_scroll_at_the_bottom() {
        let base = Instant::now();
        let keys: Vec<char> = "abcdefghij".chars().collect();
        // Start on the last row of a 4×3 grid: the line scrolls the screen up.
        let start = GridPos { row: 2, col: 2 };
        let mut m = model_at(4, 3, start);
        let mut run = TypingRun::new(&keys, start, DROP_TIMEOUT);
        for (i, &c) in keys.iter().enumerate() {
            run.key_injected(i, at(base, i as u64));
            run.frame_read(at(base, i as u64));
            m.feed(c.to_string().as_bytes());
            run.model_applied(&m, at(base, i as u64 + 1), 0);
        }
        // Scrolled twice: the start row is now row 0.
        assert_eq!(m.row_text(0), "  ab");
        assert_eq!(m.row_text(1), "cdef");
        assert_eq!(m.row_text(2), "ghij");
        assert!(run.is_done());
        assert_eq!(run.echoed(), 10);
    }

    #[test]
    fn typing_counts_drops_after_the_timeout_and_matches_past_them() {
        let base = Instant::now();
        let keys: Vec<char> = "abcd".chars().collect();
        let start = GridPos { row: 0, col: 0 };
        let mut m = TermModel::new(20, 2);
        let mut run = TypingRun::new(&keys, start, DROP_TIMEOUT);
        for i in 0..4 {
            run.key_injected(i, at(base, i as u64 * 10));
        }
        // 'b' never arrives; the rest do.
        m.feed(b"a");
        run.model_applied(&m, at(base, 50), 1);
        assert_eq!(run.echoed(), 1);
        m.feed(b"cd");
        run.model_applied(&m, at(base, 60), 2);
        assert_eq!(run.echoed(), 1, "c and d wait behind b");
        // Just under the timeout for b (injected at 10 ms): not yet dropped.
        run.tick(at(base, 2009));
        assert_eq!(run.dropped(), 0);
        assert!(!run.is_done());
        run.tick(at(base, 2010));
        assert_eq!(run.dropped(), 1);
        assert!(run.records()[1].dropped);
        // c and d (injected at 20/30 ms) are not yet past 2 s; the next
        // snapshot matches them past the dropped b.
        run.model_applied(&m, at(base, 2010), 2);
        assert_eq!(run.echoed(), 3);
        assert!(run.is_done());
        assert!(!run.hops()["t0_to_write_done"].is_empty());
        assert_eq!(run.hops()["t0_to_write_done"].len(), 3);
    }

    #[test]
    fn percentiles_use_nearest_rank() {
        let v: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&v, 50.0), 50.0);
        assert_eq!(percentile(&v, 95.0), 95.0);
        assert_eq!(percentile(&v, 99.0), 99.0);
        assert_eq!(percentile(&v, 100.0), 100.0);
        assert_eq!(percentile(&v, 0.0), 1.0);
        assert_eq!(percentile::<f64>(&[], 50.0), 0.0);
        assert_eq!(percentile(&[7.0], 99.0), 7.0);
        let s = Stats::of(&[5.0, 1.0, 3.0, 2.0, 4.0]);
        assert_eq!((s.n, s.min, s.p50, s.p95, s.max), (5, 1.0, 3.0, 5.0, 5.0));
        assert_eq!((s.median, s.spread), (3.0, 4.0));
        // An even count takes the lower middle, as nearest rank does.
        assert_eq!(Stats::of(&[4.0, 1.0, 3.0, 2.0]).median, 2.0);
        assert_eq!(Stats::of(&[]), Stats::default());
        let r = Stats::of(&[4.569_400_000_000_001, 9.311_399_999]);
        assert_eq!((r.min, r.max, r.spread), (4.569, 9.311, 4.742));
    }

    #[test]
    fn stats_of_counts_hitches_strictly_above_thresholds() {
        let s = Stats::of(&[1.0, 16.7, 16.71, 33.0, 33.5, 100.0, 100.01, 250.0]);
        // Equal to a threshold is not over it.
        assert_eq!((s.over_16_7, s.over_33, s.over_100), (6, 4, 2));
        let calm = Stats::of(&[0.5, 2.0, 16.7]);
        assert_eq!((calm.over_16_7, calm.over_33, calm.over_100), (0, 0, 0));
        assert_eq!(Stats::of(&[]).over_16_7, 0);
        // Every hop in a report now carries them.
        let v = serde_json::to_value(Stats::of(&[40.0])).unwrap();
        assert_eq!(
            (&v["over_16_7"], &v["over_33"], &v["over_100"]),
            (
                &serde_json::json!(1),
                &serde_json::json!(1),
                &serde_json::json!(0)
            )
        );
    }

    #[test]
    fn stats_old_json_without_hitch_fields_deserializes() {
        let old = r#"{"n":2,"min":1.0,"p50":1.0,"p95":2.0,"p99":2.0,"max":2.0,"median":1.0,"spread":1.0}"#;
        let s: Stats = serde_json::from_str(old).unwrap();
        assert_eq!((s.n, s.max), (2, 2.0));
        assert_eq!((s.over_16_7, s.over_33, s.over_100), (0, 0, 0));
    }

    #[test]
    fn results_are_scrubbed_everywhere_when_written() {
        let root = r"C:\Users\Alice\AppData\Local\Temp\spike-run";
        let mut hops = BTreeMap::new();
        hops.insert("t0_to_stdin".to_string(), Stats::of(&[1.0]));
        let mut values = BTreeMap::new();
        values.insert(format!(r"{root}\burst.txt bytes"), 1.0);
        let r = Results {
            app: "spike".into(),
            host: "BOX-7".into(),
            run_root: root.into(),
            processes: vec!["gpui-term.exe".into()],
            env: BTreeMap::from([("gpu".to_string(), "on BOX-7".to_string())]),
            runs: vec![RunResult {
                workload: "burst_all".into(),
                repeat: 1,
                flagged: Some(r"timeout in C:/Users/Alice/AppData/Local/Temp/spike-run/p2".into()),
                hops,
                values,
                notes: vec![
                    format!(r"file {root}\burst.txt on box-7"),
                    r"home c:\users\alice\x".into(),
                ],
            }],
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.json");
        let scrubber =
            super::super::scrub::Scrubber::new(std::path::Path::new(root), "alice", "box-7");
        super::super::scrub::write_public_json(&path, &r, &scrubber).unwrap();
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(!json.to_lowercase().contains("alice"), "{json}");
        assert!(!json.to_lowercase().contains("box-7"), "{json}");
        // The written file still reads back as Results.
        let r: Results = serde_json::from_str(&json).unwrap();
        assert_eq!(r.host, "host");
        assert_eq!(r.run_root, "<run-root>");
        let run = &r.runs[0];
        assert_eq!(run.notes[0], r"file <run-root>\burst.txt on host");
        assert_eq!(run.notes[1], r"home c:\users\x\x");
        assert_eq!(run.flagged.as_deref(), Some("timeout in <run-root>/p2"));
        assert!(run.values.contains_key(r"<run-root>\burst.txt bytes"));
        assert_eq!(run.hops["t0_to_stdin"].n, 1);
        assert_eq!(r.processes, vec!["gpui-term.exe"]);
        assert_eq!(r.env["gpu"], "on host");
    }

    #[test]
    fn prompt_start_needs_the_cursor_right_after_a_bare_prompt() {
        let mut m = TermModel::new(20, 5);
        m.feed(b"RDY_1\r\n\r\n>");
        assert_eq!(prompt_start(&m, PROMPT), Some(GridPos { row: 2, col: 1 }));
        // Typed text after the prompt: not idle at the prompt any more.
        m.feed(b"a");
        assert_eq!(prompt_start(&m, PROMPT), None);
        // A path prompt does not count.
        let mut m = TermModel::new(20, 5);
        m.feed(b"C:\\x>");
        assert_eq!(prompt_start(&m, PROMPT), None);
    }

    #[test]
    fn typing_after_the_bare_prompt_matches_every_key() {
        let base = Instant::now();
        let mut m = TermModel::new(10, 4);
        m.feed(b"RDY_2\r\n>");
        let start = prompt_start(&m, PROMPT).unwrap();
        let keys: Vec<char> = "abcdefghijklmnop".chars().collect();
        let mut run = TypingRun::new(&keys, start, DROP_TIMEOUT);
        for (i, &c) in keys.iter().enumerate() {
            run.key_injected(i, at(base, i as u64));
            run.stdin_written(i, at(base, i as u64));
            run.frame_read(at(base, i as u64 + 1));
            m.feed(c.to_string().as_bytes());
            run.model_applied(&m, at(base, i as u64 + 2), i as u64 + 1);
        }
        assert_eq!(m.row_text(1), ">abcdefghi");
        assert_eq!(m.row_text(2), "jklmnop");
        assert_eq!((run.echoed(), run.dropped()), (16, 0));
    }

    #[test]
    fn paints_only_stamp_the_versions_they_drew() {
        let base = Instant::now();
        let keys: Vec<char> = "ab".chars().collect();
        let mut m = TermModel::new(10, 2);
        let mut run = TypingRun::new(&keys, GridPos { row: 0, col: 0 }, DROP_TIMEOUT);
        run.key_injected(0, base);
        run.key_injected(1, base);
        m.feed(b"a");
        run.model_applied(&m, at(base, 1), 1);
        m.feed(b"b");
        run.model_applied(&m, at(base, 2), 2);
        // The stamp for version 1 arrives after version 2 was applied.
        run.painted(1, at(base, 5));
        assert_eq!(run.records()[0].painted, Some(at(base, 5)));
        assert_eq!(run.records()[1].painted, None);
        run.painted(2, at(base, 9));
        assert_eq!(run.records()[1].painted, Some(at(base, 9)));
        assert_eq!(
            run.records()[0].painted,
            Some(at(base, 5)),
            "first paint kept"
        );
    }

    #[test]
    fn a_frame_read_before_the_write_is_not_the_keys_first_frame() {
        let base = Instant::now();
        let mut run = TypingRun::new(&['a'], GridPos { row: 0, col: 0 }, DROP_TIMEOUT);
        run.key_injected(0, at(base, 10));
        run.stdin_written(0, at(base, 11));
        // Read by the reader thread before the write, handled after it.
        run.frame_read(at(base, 9));
        assert_eq!(run.records()[0].first_frame, None);
        run.frame_read(at(base, 14));
        assert_eq!(run.records()[0].first_frame, Some(at(base, 14)));
    }

    #[test]
    fn pooled_skips_flagged_repeats() {
        let one = |v: f64| BTreeMap::from([("t0_to_painted".to_string(), vec![v, v])]);
        let r = pooled(
            "typing",
            &[(false, one(1.0)), (true, one(100.0)), (false, one(3.0))],
        );
        assert_eq!(r.repeat, 0);
        let s = r.hops["t0_to_painted"];
        assert_eq!((s.n, s.min, s.max), (4, 1.0, 3.0));
        assert_eq!(r.values["repeats_pooled"], 2.0);
        assert_eq!(r.values["repeats_flagged"], 1.0);
        let single = latency_result("typing", 2, &one(5.0), Some("1 dropped".into()));
        assert_eq!(single.flagged.as_deref(), Some("1 dropped"));
        assert_eq!(single.hops["t0_to_painted"].p50, 5.0);
    }

    #[test]
    fn a_late_echo_after_a_drop_stays_dropped() {
        let base = Instant::now();
        let keys: Vec<char> = "ab".chars().collect();
        let mut m = TermModel::new(20, 2);
        let mut run = TypingRun::new(&keys, GridPos { row: 0, col: 0 }, DROP_TIMEOUT);
        run.key_injected(0, at(base, 0));
        run.key_injected(1, at(base, 10));
        m.feed(b"a");
        run.model_applied(&m, at(base, 20), 1);
        // 'b' times out, then its echo arrives late.
        run.tick(at(base, 2010));
        assert_eq!(run.dropped(), 1);
        m.feed(b"b");
        run.model_applied(&m, at(base, 2500), 2);
        assert_eq!((run.echoed(), run.dropped()), (1, 1));
        assert!(run.echoed() + run.dropped() <= keys.len());
        let b = &run.records()[1];
        assert!(b.dropped && b.applied.is_none() && b.applied_version.is_none());
        assert!(run.is_done());
        assert_eq!(run.hops()["t0_to_write_done"].len(), 1);
    }

    /// The old matcher, kept as the reference: every scroll, from scratch.
    fn reference_cells(run: &TypingRun, model: &TermModel) -> Vec<Option<usize>> {
        let cols = usize::from(model.size().0).max(1);
        let mut best = vec![None; run.keys.len()];
        let mut best_count = 0;
        for scroll in 0..=run.start.row {
            let origin = (run.start.row - scroll) * cols + run.start.col;
            let mut matched = vec![None; run.keys.len()];
            let mut count = 0;
            walk_keys(&run.keys, model, cols, 0, origin, |i, c| {
                matched[i] = Some(c);
                count += 1;
            });
            if count > best_count {
                best_count = count;
                best = matched;
            }
        }
        best
    }

    #[test]
    fn resumed_matching_agrees_with_a_full_rescan_and_rarely_rescans() {
        let base = Instant::now();
        let keys = typing_keys(7, 60);
        // A 10x8 grid with the prompt on row 5: 61 cells take 7 rows, so the
        // screen scrolls 4 times while the start row stays on screen.
        let mut m = TermModel::new(10, 8);
        m.feed(b"[6;1H>");
        let start = prompt_start(&m, PROMPT).unwrap();
        let mut run = TypingRun::new(&keys, start, DROP_TIMEOUT);
        for (i, &c) in keys.iter().enumerate() {
            run.key_injected(i, at(base, i as u64));
            m.feed(c.to_string().as_bytes());
            run.model_applied(&m, at(base, i as u64 + 1), i as u64 + 1);
            assert_eq!(run.matched.cells, reference_cells(&run, &m), "key {i}");
        }
        assert_eq!((run.echoed(), run.dropped()), (60, 0));
        assert!(run.is_done());
        // One rescan for the first key, then one per scroll, never one per
        // key.
        assert!(run.matched.rescans <= 6, "{} rescans", run.matched.rescans);
    }

    #[test]
    fn a_late_echo_behind_a_drop_forces_a_rescan_and_stays_dropped() {
        let base = Instant::now();
        let keys: Vec<char> = "abc".chars().collect();
        let mut m = TermModel::new(20, 2);
        let mut run = TypingRun::new(&keys, GridPos { row: 0, col: 0 }, DROP_TIMEOUT);
        for i in 0..3 {
            run.key_injected(i, at(base, i as u64));
        }
        m.feed(b"a");
        run.model_applied(&m, at(base, 10), 1);
        // 'b' times out; 'c' waits at the blank cell 1.
        run.tick(at(base, 2001));
        assert!(run.records()[1].dropped);
        // The next model walks past the dropped 'b' and waits for 'c' at
        // cell 1.
        run.model_applied(&m, at(base, 2001), 1);
        assert_eq!(run.matched.next_key, 2);
        // Then 'b' shows up late, and 'c' after it: the resumed walk would
        // see 'b' where it expects 'c', so it rescans and lines them up.
        m.feed(b"bc");
        let before = run.matched.rescans;
        run.model_applied(&m, at(base, 2001), 2);
        assert_eq!(run.matched.rescans, before + 1);
        assert_eq!(run.matched.cells, reference_cells(&run, &m));
        assert_eq!(run.matched.cells, vec![Some(0), Some(1), Some(2)]);
        assert_eq!((run.echoed(), run.dropped()), (2, 1));
        assert!(run.records()[1].applied.is_none());
        assert!(run.is_done());
    }

    #[test]
    fn tick_drops_only_the_oldest_unsettled_keys_in_order() {
        let base = Instant::now();
        let mut run = TypingRun::new(
            &['a', 'b', 'c', 'd'],
            GridPos { row: 0, col: 0 },
            DROP_TIMEOUT,
        );
        // 'd' is not injected yet; 'a'..'c' are, 100 ms apart.
        for i in 0..3 {
            run.key_injected(i, at(base, i as u64 * 100));
        }
        run.tick(at(base, 2150));
        assert_eq!(run.dropped(), 2, "a and b timed out, c not yet");
        run.tick(at(base, 9000));
        assert_eq!(run.dropped(), 3, "an uninjected key never drops");
        assert!(!run.is_done());
        run.key_injected(3, at(base, 9000));
        run.tick(at(base, 11_000));
        assert_eq!(run.dropped(), 4);
        assert!(run.is_done());
        assert!(run.all_painted(), "nothing echoed, nothing to paint");
    }

    #[test]
    fn all_painted_waits_for_every_echoed_key() {
        let base = Instant::now();
        let mut m = TermModel::new(10, 2);
        let mut run = TypingRun::new(&['a', 'b'], GridPos { row: 0, col: 0 }, DROP_TIMEOUT);
        run.key_injected(0, base);
        run.key_injected(1, base);
        m.feed(b"a");
        run.model_applied(&m, at(base, 1), 1);
        assert!(!run.all_painted());
        run.painted(1, at(base, 2));
        assert!(run.all_painted(), "b is not echoed yet");
        m.feed(b"b");
        run.model_applied(&m, at(base, 3), 2);
        assert!(!run.all_painted());
        run.painted(2, at(base, 4));
        assert!(run.all_painted());
    }
}
