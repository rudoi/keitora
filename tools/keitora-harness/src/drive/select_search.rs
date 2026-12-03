//! The smoke's selection, search and link steps on a real pane, with the frame
//! times they cost:
//!
//! - **Select and copy:** a drag over printed rows through the pane's pointer path,
//!   timed move by move to its paint; the copy text is checked through the same
//!   function Ctrl+C uses, without writing the system clipboard.
//! - **Search:** two markers printed apart, searched for; the jump must land in
//!   history (the view's offset above 0) with the hit selected, timed to the highlight;
//!   then older and newer; closing returns to the live tail.
//! - **Modes:** whether `?1049h` and `?1000h` written by a program reach the model,
//!   and whether an OSC 8 hyperlink survives herdr's re-rendered Frames.
//! - **Links:** a printed URL is hovered (never clicked).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{
    point, px, AnyWindowHandle, AppContext, AsyncApp, Entity, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
};
use keitora_probe::typing::percentile;
use keitora_probe::{duration_ms, round_ms};
use serde_json::{json, Value};

use keitora_app::harness::focus::pane::{PaneObserver, TerminalPane};
use keitora_app::harness::focus::probe::{shows, wait_for, Wake};

/// How many moves the timed drag makes.
const DRAG_MOVES: usize = 60;
/// How long a move may take to reach the screen.
const MOVE_PAINT_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a search jump may take to land and highlight.
const JUMP_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the pane must go without output before a drag.
const QUIET: Duration = Duration::from_millis(400);
/// How long a command's output may take.
const OUTPUT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a PowerShell one-liner may take to start and print.
const PWSH_TIMEOUT: Duration = Duration::from_secs(15);
/// What the search looks for (the markers' output; the echoed commands spell it
/// with a caret, so they never match).
const FIND: &str = "SMOKE_FIND_";
/// The URL the link step prints and hovers.
const SMOKE_URL: &str = "https://example.com/docs/smoke";

/// Every paint of the pane, in order, and when Frames came in.
#[derive(Default)]
struct Paints(RefCell<Vec<Instant>>, RefCell<Vec<Instant>>);

impl PaneObserver for Paints {
    fn stamps_paints(&self) -> bool {
        true
    }
    fn painted(&self, _: u64, t: Instant) {
        self.0.borrow_mut().push(t);
    }
    fn frame_read(&self, read_at: Instant) {
        self.1.borrow_mut().push(read_at);
    }
}

impl Paints {
    fn frames(&self) -> usize {
        self.1.borrow().len()
    }
    fn last_frame(&self) -> Option<Instant> {
        self.1.borrow().last().copied()
    }
    fn count(&self) -> usize {
        self.0.borrow().len()
    }
    fn since(&self, from: usize) -> Vec<Instant> {
        self.0.borrow()[from..].to_vec()
    }
}

fn round(d: Duration) -> f64 {
    round_ms(duration_ms(d), 2)
}

/// `{n, p50, p95, max}` of `samples`, in ms (nearest-rank percentiles).
fn stats(samples: &[Duration]) -> Value {
    if samples.is_empty() {
        return json!({ "n": 0 });
    }
    let mut v = samples.to_vec();
    v.sort();
    json!({
        "n": v.len(),
        "p50": round(percentile(&v, 50.0)),
        "p95": round(percentile(&v, 95.0)),
        "max": round(*v.last().unwrap_or(&Duration::ZERO)),
    })
}

/// The gaps between consecutive paints.
fn gaps(paints: &[Instant]) -> Vec<Duration> {
    paints.windows(2).map(|w| w[1] - w[0]).collect()
}

fn type_line(pane: &Entity<TerminalPane>, cx: &mut AsyncApp, line: &str) {
    pane.update(cx, |p, cx| p.send_text(&format!("{line}\r"), cx));
}

/// A PowerShell one-liner writing `esc_seq` (with `ESC` for the escape byte) to the
/// console, then echoing `done` so the caller knows it ran.
fn pwsh_write(esc_seq: &str, done: &str) -> String {
    let parts: Vec<String> = esc_seq.split("ESC").map(|p| format!("'{p}'")).collect();
    let expr = parts.join("+[char]27+");
    format!(
        "powershell -NoProfile -NonInteractive -Command \"[Console]::WriteLine({expr}); Write-Output {done}\""
    )
}

fn press(at: Point<Pixels>) -> MouseDownEvent {
    MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    }
}

fn moved(at: Point<Pixels>, held: bool) -> MouseMoveEvent {
    MouseMoveEvent {
        position: at,
        pressed_button: held.then_some(MouseButton::Left),
        modifiers: Modifiers::default(),
    }
}

/// The row whose text starts with `prefix`.
fn row_starting(pane: &Entity<TerminalPane>, cx: &mut AsyncApp, prefix: &str) -> Option<usize> {
    pane.read_with(cx, |p, _| {
        let m = p.model();
        (0..usize::from(m.size().1)).find(|&r| m.row_text(r).starts_with(prefix))
    })
}

/// The left edge of cell `(col, row)`.
fn edge(
    pane: &Entity<TerminalPane>,
    cx: &mut AsyncApp,
    col: usize,
    row: usize,
) -> Option<Point<Pixels>> {
    pane.read_with(cx, |p, _| p.cell_center(col, row))
        .map(|c| point(c.x - px(3.0), c.y))
}

/// How far the pane's view sits above its live tail.
async fn offset(pane: &Entity<TerminalPane>, cx: &mut AsyncApp) -> Option<u32> {
    let rows = pane.read_with(cx, |p, _| p.model().display_offset());
    u32::try_from(rows).ok()
}

/// Wait until no output has come in for [`QUIET`] (bounded by [`OUTPUT_TIMEOUT`]):
/// the drag waits for the shell's trailing output (its prompt) to land first,
/// so its timed moves paint nothing but the selection.
async fn quiet(paints: &Paints, cx: &mut AsyncApp) -> bool {
    let end = Instant::now() + OUTPUT_TIMEOUT;
    while Instant::now() < end {
        if paints.last_frame().is_none_or(|t| t.elapsed() >= QUIET) {
            return true;
        }
        cx.background_executor().timer(QUIET / 4).await;
    }
    false
}

/// Drag over the printed rows, a paint per move; the copy text is checked.
async fn drag_select(
    pane: &Entity<TerminalPane>,
    paints: &Paints,
    wake: &Wake,
    cx: &mut AsyncApp,
) -> Value {
    let (Some(top), Some(bottom)) = (
        row_starting(pane, cx, "sel 1"),
        row_starting(pane, cx, "sel 20"),
    ) else {
        return json!({ "ok": false, "why": "the rows to select never showed" });
    };
    let Some(from) = edge(pane, cx, 0, top) else {
        return json!({ "ok": false, "why": "not laid out" });
    };
    let was_quiet = quiet(paints, cx).await;
    let frames_before = paints.frames();
    pane.update(cx, |p, cx| p.pointer_down(&press(from), cx));
    let mut latency = Vec::new();
    let mut missed = 0;
    let first_paint = paints.count();
    let started = Instant::now();
    for i in 0..DRAG_MOVES {
        // Sweep down and back over the rows, a cell further each time.
        let span = bottom - top;
        let k = i % (2 * span);
        let row = top + if k <= span { k } else { 2 * span - k };
        let col = 3 + i % 6;
        let Some(at) = edge(pane, cx, col, row) else {
            break;
        };
        let before = paints.count();
        let t0 = Instant::now();
        pane.update(cx, |p, cx| p.pointer_move(&moved(at, true), true, cx));
        let painted = wait_for(cx, wake, MOVE_PAINT_TIMEOUT, |_| paints.count() > before).await;
        match paints.since(before).first() {
            Some(&t) if painted => latency.push(t.saturating_duration_since(t0)),
            _ => missed += 1,
        }
    }
    let total = started.elapsed();
    let Some(end) = edge(pane, cx, 6, bottom) else {
        return json!({ "ok": false, "why": "not laid out" });
    };
    // End on a known spot: from "sel 1" to the end of "sel 20".
    pane.update(cx, |p, cx| {
        p.pointer_move(&moved(end, true), true, cx);
        p.pointer_up(
            &MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                modifiers: Modifiers::default(),
                click_count: 1,
            },
            true,
            cx,
        );
    });
    let text = pane.read_with(cx, |p, _| p.selection_text());
    let eol = if cfg!(windows) { "\r\n" } else { "\n" };
    let want = (1..=20)
        .map(|i| format!("sel {i}"))
        .collect::<Vec<_>>()
        .join(eol);
    let copied = text.as_deref() == Some(want.as_str());
    pane.update(cx, |p, cx| {
        p.pointer_down(&press(end), cx);
        p.pointer_up(
            &MouseUpEvent {
                button: MouseButton::Left,
                position: end,
                modifiers: Modifiers::default(),
                click_count: 1,
            },
            true,
            cx,
        );
    });
    json!({
        "ok": copied && missed == 0,
        "copy_text_matches": copied,
        "copy_lines": text.as_deref().map(|t| t.split(eol).count()),
        "clipboard": "not written (checked through the copy path's text)",
        "moves": DRAG_MOVES,
        "moves_unpainted": missed,
        "quiet_before_drag": was_quiet,
        "frames_during_drag": paints.frames() - frames_before,
        "move_to_paint_ms": stats(&latency),
        "paint_gap_ms": stats(&gaps(&paints.since(first_paint))),
        "drag_ms": round(total),
    })
}

/// One step: `delta` older or newer; timed until the counter reads `want` and its
/// hit is the selection.
async fn timed_jump(
    pane: &Entity<TerminalPane>,
    paints: &Paints,
    wake: &Wake,
    cx: &mut AsyncApp,
    delta: i64,
    want: &str,
) -> Value {
    let first = paints.count();
    let t0 = Instant::now();
    pane.update(cx, |p, cx| p.search_step(delta, cx));
    let landed = wait_for(cx, wake, JUMP_TIMEOUT, |cx| {
        pane.read_with(cx, |p, _| {
            p.search_highlight_shown() && p.search_counter().as_deref() == Some(want)
        })
    })
    .await;
    let took = t0.elapsed();
    let selected = pane.read_with(cx, |p, _| p.selection_text());
    let counter = pane.read_with(cx, |p, _| p.search_counter());
    let off = offset(pane, cx).await;
    json!({
        "landed": landed,
        "jump_to_highlight_ms": round(took),
        "paint_gap_ms": stats(&gaps(&paints.since(first))),
        "paints": paints.count() - first,
        "first_paint_ms": paints.since(first).first().map(|t| round(t.saturating_duration_since(t0))),
        "selected": selected,
        "counter": counter,
        "offset": off,
    })
}

async fn search(
    handle: AnyWindowHandle,
    pane: &Entity<TerminalPane>,
    paints: &Paints,
    wake: &Wake,
    cx: &mut AsyncApp,
) -> Value {
    let first = {
        let mut go = None;
        let _ = cx.update_window(handle, |_, window, cx| {
            let t0 = Instant::now();
            pane.update(cx, |p, cx| p.search_for(FIND, window, cx));
            go = Some(t0);
        });
        let landed = wait_for(cx, wake, JUMP_TIMEOUT, |cx| {
            pane.read_with(cx, |p, _| p.search_highlight_shown())
        })
        .await;
        let took = go.map(|t| round(t.elapsed()));
        let selected = pane.read_with(cx, |p, _| p.selection_text());
        let counter = pane.read_with(cx, |p, _| p.search_counter());
        let off = offset(pane, cx).await;
        json!({
            "landed": landed,
            "debounce_plus_jump_ms": took,
            "selected": selected,
            "counter": counter,
            "offset": off,
        })
    };
    let older = timed_jump(pane, paints, wake, cx, -1, "2 / 2").await;
    let newer = timed_jump(pane, paints, wake, cx, 1, "1 / 2").await;
    let _ = cx.update_window(handle, |_, window, cx| {
        pane.update(cx, |p, cx| p.close_search(window, cx))
    });
    let mut back = false;
    for _ in 0..30 {
        if offset(pane, cx).await == Some(0) {
            back = true;
            break;
        }
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
    }
    let jumped = |v: &Value| {
        v["landed"] == json!(true)
            && v["selected"] == json!(FIND)
            && v["offset"].as_u64().is_some_and(|o| o > 0)
    };
    let ok = jumped(&first) && jumped(&older) && jumped(&newer) && back;
    json!({
        "ok": ok,
        "first": first,
        "older": older,
        "newer": newer,
        "closed_back_to_live": back,
    })
}

/// Run a one-liner that writes `seq`, wait for its `done` marker, and report what
/// the model then says.
async fn mode_step(
    pane: &Entity<TerminalPane>,
    wake: &Wake,
    cx: &mut AsyncApp,
    seq: &str,
    done: &str,
) -> (bool, bool, bool) {
    type_line(pane, cx, &pwsh_write(seq, done));
    let ran = wait_for(cx, wake, PWSH_TIMEOUT, |cx| shows(pane, cx, done)).await;
    let (alt, owns) = pane.read_with(cx, |p, _| {
        (p.model().alt_screen(), p.model().app_owns_scroll())
    });
    (ran, alt, owns)
}

async fn modes(pane: &Entity<TerminalPane>, wake: &Wake, cx: &mut AsyncApp) -> Value {
    let (ran_alt, alt_on, _) = mode_step(pane, wake, cx, "ESC[?1049h", "SMOKE_ALT_ON").await;
    let (ran_alt_off, alt_still, _) =
        mode_step(pane, wake, cx, "ESC[?1049l", "SMOKE_ALT_OFF").await;
    let (ran_mouse, mouse_alt, mouse_owns) =
        mode_step(pane, wake, cx, "ESC[?1000h", "SMOKE_MOUSE_ON").await;
    let (ran_mouse_off, _, mouse_still) =
        mode_step(pane, wake, cx, "ESC[?1000l", "SMOKE_MOUSE_OFF").await;
    // An OSC 8 hyperlink: does the cell carry its URI after herdr's re-render?
    let osc = mode_step(
        pane,
        wake,
        cx,
        "ESC]8;;https://example.com/osc8ESC\\osc8-linkESC]8;;ESC\\",
        "SMOKE_OSC_DONE",
    )
    .await;
    let osc8 = pane.read_with(cx, |p, _| {
        let m = p.model();
        (0..usize::from(m.size().1)).find_map(|r| {
            let text = m.row_text(r);
            // The echoed command line spells the text too.
            if text.contains("Console") {
                return None;
            }
            let col = text.find("osc8-link")?;
            Some(m.hyperlink_at(r, col).map(|(uri, _, _)| uri))
        })
    });
    json!({
        "alt_screen": {
            "ran": ran_alt && ran_alt_off,
            "reached_model": alt_on,
            "left_again": !alt_still,
        },
        "mouse_1000": {
            "ran": ran_mouse && ran_mouse_off,
            "reached_model": mouse_owns && !mouse_alt,
            "left_again": !mouse_still,
        },
        "osc8": {
            "ran": osc.0,
            "text_shown": osc8.is_some(),
            "uri_on_cell": osc8.flatten(),
        },
    })
}

/// Print a URL and hover it (never click).
async fn hover_link(pane: &Entity<TerminalPane>, wake: &Wake, cx: &mut AsyncApp) -> Value {
    type_line(pane, cx, &format!("echo link {SMOKE_URL}"));
    let shown = wait_for(cx, wake, OUTPUT_TIMEOUT, |cx| {
        row_starting(pane, cx, "link https").is_some()
    })
    .await;
    let Some(row) = row_starting(pane, cx, "link https") else {
        return json!({ "printed": shown, "hovered": false });
    };
    let Some(at) = pane.read_with(cx, |p, _| p.cell_center(12, row)) else {
        return json!({ "printed": shown, "hovered": false });
    };
    pane.update(cx, |p, cx| p.pointer_move(&moved(at, false), true, cx));
    let hovered = wait_for(cx, wake, Duration::from_secs(2), |cx| {
        pane.read_with(cx, |p, _| p.hovered_link().is_some())
    })
    .await;
    let text = pane.read_with(cx, |p, _| p.hovered_link().map(|l| l.text.clone()));
    // Leave the pane: the hover goes.
    pane.update(cx, |p, cx| {
        p.pointer_move(&moved(point(px(0.), px(0.)), false), false, cx)
    });
    json!({
        "printed": shown,
        "hovered": hovered,
        "tooltip": text,
        "ok": text.as_deref() == Some(SMOKE_URL),
        "clicked": false,
    })
}

/// The steps, on the shown pane at a bare prompt. The mode checks need a real
/// shell (`real`); the mock has no PowerShell.
pub async fn run(
    handle: AnyWindowHandle,
    real: bool,
    pane: &Entity<TerminalPane>,
    wake: &Wake,
    cx: &mut AsyncApp,
) -> Value {
    let paints = Rc::new(Paints::default());
    let observer: Rc<dyn PaneObserver> = paints.clone();
    pane.update(cx, |p, _| p.observe(observer.clone()));

    type_line(pane, cx, "cls & for /l %i in (1,1,20) do @echo sel %i");
    let printed = wait_for(cx, wake, OUTPUT_TIMEOUT, |cx| shows(pane, cx, "sel 20")).await;
    quiet(&paints, cx).await;
    let select = drag_select(pane, &paints, wake, cx).await;

    type_line(
        pane,
        cx,
        "echo SMOKE_^FIND_1 & for /l %i in (1,1,60) do @echo filler a%i",
    );
    let a = wait_for(cx, wake, OUTPUT_TIMEOUT, |cx| shows(pane, cx, "filler a60")).await;
    type_line(
        pane,
        cx,
        "echo SMOKE_^FIND_2 & for /l %i in (1,1,60) do @echo filler b%i",
    );
    let b = wait_for(cx, wake, OUTPUT_TIMEOUT, |cx| shows(pane, cx, "filler b60")).await;
    let found = if a && b {
        search(handle, pane, &paints, wake, cx).await
    } else {
        json!({ "ok": false, "why": "the markers never printed" })
    };
    let modes = if real {
        modes(pane, wake, cx).await
    } else {
        json!("skipped on the mock")
    };
    let link = hover_link(pane, wake, cx).await;
    pane.update(cx, |p, _| p.unobserve(&observer));
    let ok = printed
        && select["ok"] == json!(true)
        && found["ok"] == json!(true)
        && link["ok"] == json!(true);
    json!({
        "ok": ok,
        "select_copy": select,
        "search": found,
        "modes": modes,
        "link_hover": link,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_one_liner_writes_the_escape_byte_and_echoes_its_marker() {
        let c = pwsh_write("ESC[?1049h", "DONE_1");
        assert_eq!(
            c,
            "powershell -NoProfile -NonInteractive -Command \"[Console]::WriteLine(''+[char]27+'[?1049h'); Write-Output DONE_1\""
        );
        let osc = pwsh_write("ESC]8;;uESC\\tESC]8;;ESC\\", "D");
        assert_eq!(osc.matches("[char]27").count(), 4);
    }

    #[test]
    fn stats_take_percentiles_in_ms() {
        let d: Vec<Duration> = (1..=100).map(Duration::from_millis).collect();
        let s = stats(&d);
        assert_eq!(s["n"], json!(100));
        assert_eq!(s["max"], json!(100.0));
        // Nearest rank, as every harness report and the typing probe take them.
        assert_eq!(s["p50"], json!(50.0));
        assert_eq!(s["p95"], json!(95.0));
        assert_eq!(stats(&[])["n"], json!(0));
        let t = Instant::now();
        assert_eq!(
            gaps(&[
                t,
                t + Duration::from_millis(5),
                t + Duration::from_millis(12)
            ]),
            vec![Duration::from_millis(5), Duration::from_millis(7)]
        );
    }
}
