//! Removing a CLI agent's prompt box (and its scrolled-up hint) from copied
//! terminal text, ported from the earlier TypeScript `promptChrome`.
//!
//! The agent CLIs draw their input as a box at the bottom of the screen:
//!
//! - Claude Code: a horizontal rule, the prompt line(s) starting with "❯",
//!   another rule, then a status footer.
//! - Codex: the prompt line(s) starting with "›", then indented status lines
//!   (model and folder, shortcuts), with no rules.
//!
//! While scrolled up, each also overlays a "back to the bottom" hint on its
//! transcript. A selection that reaches the live screen takes the box along,
//! and because the box is redrawn in place, history can hold stale copies of it
//! between the real output. None of that is text anyone means to copy, so it is
//! cut out; a selection of nothing but a box is left as it is.

use std::sync::LazyLock;

use regex::Regex;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid built-in pattern")
}

/// A full-width horizontal rule: a Claude Code box's top or bottom edge.
static RULE: LazyLock<Regex> = LazyLock::new(|| re(r"^[─━]{10,}$"));
/// Claude Code's first prompt line: the prompt glyph, then whatever is typed.
static CLAUDE_PROMPT: LazyLock<Regex> = LazyLock::new(|| re(r"^[❯>](\s|$)"));
/// Codex's first prompt line. Its past messages start the same way, in the transcript.
static CODEX_PROMPT: LazyLock<Regex> = LazyLock::new(|| re(r"^›(\s|$)"));
/// Status footer lines under a box (mode, shortcuts, background agents, warnings).
static FOOTER: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)⏵|shift\+tab|for shortcuts|\? shortcuts|esc to|enter/esc|ctrl\+|f2 to view|←\s*\d+\s+agent|\bmode on\b",
    )
});
/// The hints shown while scrolled up, possibly drawn over a transcript line.
static HINTS: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    [
        re(r"\s*Jump to bottom \(ctrl\+End\) ↓\s*"),
        re(r"\s*↓ Back to bottom · esc\s*"),
    ]
});
const HINT_TEXT: [&str; 2] = ["Jump to bottom (ctrl+End)", "Back to bottom · esc"];

/// Most lines a typed prompt spans before the box is not taken for one.
const MAX_PROMPT_LINES: usize = 8;
/// Most footer lines taken with a box.
const MAX_FOOTER_LINES: usize = 3;

fn trimmed<S: AsRef<str>>(lines: &[S], k: usize) -> &str {
    lines.get(k).map(|l| l.as_ref().trim()).unwrap_or_default()
}

fn starts_with_space(line: &str) -> bool {
    line.chars().next().is_some_and(char::is_whitespace)
}

/// End (exclusive) of the footer lines from `j`.
fn footer_end<S: AsRef<str>>(lines: &[S], j: usize) -> usize {
    let mut end = j;
    for _ in 0..MAX_FOOTER_LINES {
        if end >= lines.len() || !FOOTER.is_match(trimmed(lines, end)) {
            break;
        }
        end += 1;
    }
    end
}

/// A Claude Code box: rule, prompt line(s), rule, footer.
fn claude_box_end<S: AsRef<str>>(lines: &[S], i: usize) -> Option<usize> {
    if !RULE.is_match(trimmed(lines, i)) || !CLAUDE_PROMPT.is_match(trimmed(lines, i + 1)) {
        return None;
    }
    let mut j = i + 2;
    while j < lines.len() && j <= i + MAX_PROMPT_LINES && !RULE.is_match(trimmed(lines, j)) {
        j += 1;
    }
    if !RULE.is_match(trimmed(lines, j)) {
        return None;
    }
    Some(footer_end(lines, j + 1))
}

/// A Codex box: prompt line, then only blank or indented lines up to its footer.
/// A past message in the transcript also starts with "›", but its reply follows
/// at the left margin ("• …") before any footer could, so it never matches.
fn codex_box_end<S: AsRef<str>>(lines: &[S], i: usize) -> Option<usize> {
    let first = lines.get(i).map(|l| l.as_ref()).unwrap_or_default();
    if starts_with_space(first) || !CODEX_PROMPT.is_match(first) {
        return None;
    }
    let last = (i + MAX_PROMPT_LINES + MAX_FOOTER_LINES).min(lines.len().saturating_sub(1));
    for j in i + 1..=last {
        let line = lines[j].as_ref();
        if !line.trim().is_empty() && !starts_with_space(line) {
            return None;
        }
        if FOOTER.is_match(line) {
            return Some(footer_end(lines, j));
        }
    }
    None
}

/// The end (exclusive) of a prompt box starting at `i`, or `None` when `i` does
/// not start one. The box takes its footer lines with it.
fn box_end<S: AsRef<str>>(lines: &[S], i: usize) -> Option<usize> {
    claude_box_end(lines, i).or_else(|| codex_box_end(lines, i))
}

/// Whether `line` carries a scrolled-up hint.
fn has_hint(line: &str) -> bool {
    HINT_TEXT.iter().any(|h| line.contains(h))
}

/// `line` without any scrolled-up hint; `None` when the hint was all it held.
fn without_hint(line: &str) -> Option<String> {
    if !has_hint(line) {
        return Some(line.to_string());
    }
    let mut rest = line.to_string();
    for hint in HINTS.iter() {
        rest = hint.replace_all(&rest, " ").into_owned();
    }
    let rest = rest.trim_end_matches(' ');
    (!rest.trim().is_empty()).then(|| rest.to_string())
}

/// `text` (lines joined by `eol`) without any prompt boxes or scrolled-up hints,
/// trimmed of the blank lines left.
pub fn strip_prompt_chrome(text: &str, eol: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut removed = false;
    for line in text.split(eol) {
        let rest = without_hint(line);
        if rest.as_deref() != Some(line) {
            removed = true;
        }
        lines.extend(rest);
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        match box_end(&lines, i) {
            None => {
                kept.push(&lines[i]);
                i += 1;
            }
            Some(end) => {
                removed = true;
                i = end;
            }
        }
    }
    if !removed {
        return text.to_string();
    }
    let first = kept.iter().position(|l| !l.trim().is_empty());
    let last = kept.iter().rposition(|l| !l.trim().is_empty());
    match first.zip(last) {
        // Nothing but the box was selected: that is what was meant.
        None => text.to_string(),
        Some((a, b)) => kept[a..=b].join(eol),
    }
}

/// Where the CLI's fixed chrome starts on a screen of rows: the prompt box, or a
/// scrolled-up hint just above it. `rows.len()` when the screen shows no box. The
/// chrome stays put while the transcript above it scrolls, so it must not be
/// lined up or kept as scrolled text.
pub fn chrome_start<S: AsRef<str>>(rows: &[S]) -> usize {
    for i in (0..rows.len()).rev() {
        if box_end(rows, i).is_none() {
            continue;
        }
        for k in (i.saturating_sub(2)..i).rev() {
            if has_hint(rows[k].as_ref()) {
                return k;
            }
        }
        return i;
    }
    rows.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_term::model::TermModel;
    use keitora_term::selection::{Pointer, SelectionMode, SelectionModel};
    use keitora_term::stream::Screen;

    const COLS: usize = 20;
    const ROWS: usize = 5;

    /// `rows` painted onto a fresh screen by cursor moves (no clear: a clear
    /// would push the blank screen into the model's history).
    fn repaint(rows: &[&str]) -> Vec<u8> {
        let mut out = String::from("\x1b[0m\x1b[H");
        for (i, row) in rows.iter().enumerate() {
            out.push_str(&format!("\x1b[{};1H{row}", i + 1));
        }
        out.into_bytes()
    }

    fn screen(cols: usize, rows: &[&str], height: usize) -> TermModel {
        let mut m = TermModel::new(cols as u16, height as u16);
        m.feed(&repaint(rows));
        m
    }

    fn rule() -> String {
        "─".repeat(40)
    }

    fn join(lines: &[&str]) -> String {
        lines.join("\n")
    }

    fn strip(text: &str) -> String {
        strip_prompt_chrome(text, "\n")
    }

    // ---- stripPromptChrome

    #[test]
    fn cuts_the_prompt_box_and_its_footer_off_the_end_of_a_copy() {
        let r = rule();
        let text = join(&[
            "● Done. Tests pass.",
            "",
            &r,
            "❯",
            &r,
            "  ⏵⏵ auto mode on (shift+tab to cycle) · ← 1 agent",
        ]);
        assert_eq!(strip(&text), "● Done. Tests pass.");
    }

    #[test]
    fn cuts_a_stale_box_out_of_the_middle_of_history() {
        let r = rule();
        let text = join(&[
            "first answer",
            &r,
            "❯ fix the bug",
            &r,
            "  ? for shortcuts",
            "second",
        ]);
        assert_eq!(strip(&text), join(&["first answer", "second"]));
    }

    #[test]
    fn takes_a_prompt_typed_over_several_lines() {
        let r = rule();
        let text = join(&["out", &r, "❯ line one", "  line two", &r, "after"]);
        assert_eq!(strip(&text), join(&["out", "after"]));
    }

    #[test]
    fn keeps_lines_after_the_box_that_are_not_its_footer() {
        let r = rule();
        let text = join(&["out", &r, "❯", &r, "  ⎿  Read 3 files"]);
        assert_eq!(strip(&text), join(&["out", "  ⎿  Read 3 files"]));
    }

    #[test]
    fn leaves_a_rule_that_does_not_frame_a_prompt_alone() {
        let r = rule();
        let text = join(&["Heading", &r, "body text", &r]);
        assert_eq!(strip(&text), text);
    }

    #[test]
    fn leaves_a_selection_of_nothing_but_the_box_as_it_is() {
        let r = rule();
        let text = join(&[&r, "❯ my prompt", &r]);
        assert_eq!(strip(&text), text);
    }

    #[test]
    fn works_with_crlf_line_ends() {
        let r = rule();
        let text = ["out", &r, "❯", &r].join("\r\n");
        assert_eq!(strip_prompt_chrome(&text, "\r\n"), "out");
    }

    // ---- jump-to-bottom hint

    #[test]
    fn drops_a_line_that_held_only_the_hint() {
        let hint = format!("{}Jump to bottom (ctrl+End) ↓", " ".repeat(60));
        let text = join(&["before", &hint, "after"]);
        assert_eq!(strip(&text), join(&["before", "after"]));
    }

    #[test]
    fn cuts_the_hint_out_of_a_line_it_was_drawn_over() {
        let text = "the assets ma Jump to bottom (ctrl+End) ↓ ou know";
        assert_eq!(strip(text), "the assets ma ou know");
    }

    // ---- chromeStart

    #[test]
    fn chrome_start_finds_the_top_rule_of_the_prompt_box() {
        let r = rule();
        let rows = [
            "● answer",
            "",
            &r,
            "❯",
            &r,
            "  ⏵⏵ auto mode on (shift+tab to cycle)",
        ];
        assert_eq!(chrome_start(&rows), 2);
    }

    #[test]
    fn chrome_start_takes_the_lowest_box_when_history_shows_an_older_one_too() {
        let r = rule();
        let rows = ["a", &r, "❯ old", &r, "b", &r, "❯", &r];
        assert_eq!(chrome_start(&rows), 5);
    }

    #[test]
    fn chrome_start_is_the_screens_height_when_there_is_no_box() {
        let r = rule();
        assert_eq!(chrome_start(&["a", "b", &r, "c"]), 4);
    }

    // ---- Codex prompt box

    const BOX: [&str; 4] = [
        "› Ask Codex to do anything",
        "",
        "  model-x default · D:/repos/proj",
        "  enter/esc latest · ? shortcuts          ⚠ 2 warnings · f2 to view",
    ];

    #[test]
    fn codex_box_is_cut_out_wherever_it_appears() {
        let mut lines = vec!["• first part", ""];
        lines.extend(BOX);
        lines.push("");
        lines.extend(BOX);
        lines.push("  ## next part");
        assert_eq!(
            strip(&join(&lines)),
            join(&["• first part", "", "", "  ## next part"])
        );
    }

    #[test]
    fn codex_keeps_a_past_message_and_its_reply() {
        let mut lines = vec!["› what is a combiner?", "", "• A local reduce.", ""];
        lines.extend(BOX);
        assert_eq!(
            strip(&join(&lines)),
            join(&["› what is a combiner?", "", "• A local reduce."])
        );
    }

    #[test]
    fn codex_back_to_bottom_hint_is_dropped_on_its_own_line_or_after_text() {
        let own = format!("{}↓ Back to bottom · esc", " ".repeat(50));
        let text = join(&[
            "  it only works when the operation is associative,          ↓ Back to bottom · esc",
            &own,
            "end",
        ]);
        assert_eq!(
            strip(&text),
            join(&["  it only works when the operation is associative,", "end"])
        );
    }

    #[test]
    fn codex_fixed_chrome_starts_at_a_hint_just_above_the_box() {
        let hint = format!("{}↓ Back to bottom · esc", " ".repeat(40));
        let mut rows = vec!["• text", &hint, ""];
        rows.extend(BOX);
        assert_eq!(chrome_start(&rows), 1);
    }

    // ---- new: edges of the port

    #[test]
    fn an_unchanged_copy_comes_back_as_is_and_empty_text_survives() {
        assert_eq!(strip("  a  \n\n b"), "  a  \n\n b");
        assert_eq!(strip(""), "");
        assert_eq!(chrome_start::<&str>(&[]), 0);
    }

    #[test]
    fn copy_strips_the_prompt_chrome_a_selection_takes_along() {
        let rule = "─".repeat(COLS);
        let buf = screen(COLS, &["answer", &rule, "❯ typed", &rule], ROWS);
        let mut m = SelectionModel::new(COLS, ROWS);
        m.press(&buf, Pointer::at(0, 0, COLS), SelectionMode::Char);
        m.drag(&buf, Pointer::at(COLS, 3, COLS));
        m.release();
        assert_eq!(
            m.copy_text_with(&buf, false, |t, eol| strip_prompt_chrome(&t, eol))
                .unwrap_or_default(),
            "answer"
        );
    }

    #[test]
    fn a_rectangle_copy_keeps_the_prompt_chrome() {
        let rule = "─".repeat(COLS);
        let buf = screen(COLS, &["answer", &rule, "❯ typed", &rule], ROWS);
        let mut m = SelectionModel::new(COLS, ROWS);
        m.press(&buf, Pointer::at(0, 0, COLS), SelectionMode::Rect);
        m.drag(&buf, Pointer::at(COLS, 3, COLS));
        m.release();
        // The rectangle path skips the filter, so the rules and the prompt stay.
        let copied = m
            .copy_text_with(&buf, false, |t, eol| strip_prompt_chrome(&t, eol))
            .unwrap_or_default();
        assert!(copied.contains(&rule), "{copied:?}");
        assert!(copied.contains("❯ typed"), "{copied:?}");
    }
}
