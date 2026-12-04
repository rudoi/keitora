//! Pure transforms from a file's hunks to the flat row lists the diff body virtualises,
//! and from a line's highlight spans to styled chunks. Ported from `src/lib/diffRows.ts`
//! (`inlineRows`, `sideBySideRows`, `splitBySpans`) with its tests.
//!
//! Rows refer to lines by `(hunk, line)` index into the [`FileDiff`] they came from, so
//! building them never clones a line.

use std::ops::Range;

use keitora_surfaces::diff::{DiffLine, DiffLineKind, FileDiff, Span, TOKEN_CLASSES};

/// A line's position in a [`FileDiff`]: hunk index, then line index within it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineRef {
    pub hunk: usize,
    pub line: usize,
}

impl LineRef {
    pub fn get(self, diff: &FileDiff) -> &DiffLine {
        &diff.hunks[self.hunk].lines[self.line]
    }
}

/// One row of the inline (unified) view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineRow {
    /// A hunk's header row (the hunk's index).
    Hunk(usize),
    Line(LineRef),
}

/// One row of the side-by-side view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SbsRow {
    Hunk(usize),
    /// An aligned old/new pair; a side is `None` where an uneven run leaves it empty.
    Pair {
        left: Option<LineRef>,
        right: Option<LineRef>,
    },
}

/// The inline view: each hunk's header row, then one row per line.
pub fn inline_rows(diff: &FileDiff) -> Vec<InlineRow> {
    let mut rows = Vec::with_capacity(diff.hunks.iter().map(|h| h.lines.len() + 1).sum());
    for (h, hunk) in diff.hunks.iter().enumerate() {
        rows.push(InlineRow::Hunk(h));
        rows.extend((0..hunk.lines.len()).map(|line| InlineRow::Line(LineRef { hunk: h, line })));
    }
    rows
}

/// The side-by-side view. A context line pairs with itself; a run of deletions followed by a
/// run of additions is zipped index-wise (a modified line shows old left, new right), and the
/// shorter run leaves its side empty.
pub fn side_by_side_rows(diff: &FileDiff) -> Vec<SbsRow> {
    let mut rows = Vec::new();
    for (h, hunk) in diff.hunks.iter().enumerate() {
        rows.push(SbsRow::Hunk(h));
        let lines = &hunk.lines;
        let at = |line| LineRef { hunk: h, line };
        let mut i = 0;
        while i < lines.len() {
            if lines[i].kind == DiffLineKind::Context {
                rows.push(SbsRow::Pair {
                    left: Some(at(i)),
                    right: Some(at(i)),
                });
                i += 1;
                continue;
            }
            let dels = i;
            while i < lines.len() && lines[i].kind == DiffLineKind::Del {
                i += 1;
            }
            let adds = i;
            while i < lines.len() && lines[i].kind == DiffLineKind::Add {
                i += 1;
            }
            let (nd, na) = (adds - dels, i - adds);
            for j in 0..nd.max(na) {
                rows.push(SbsRow::Pair {
                    left: (j < nd).then(|| at(dels + j)),
                    right: (j < na).then(|| at(adds + j)),
                });
            }
        }
    }
    rows
}

/// One styled chunk of a line: a byte range of its text and its token class id, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub range: Range<usize>,
    pub cls: Option<u8>,
}

impl Chunk {
    /// The class's name (`TOKEN_CLASSES`), or `None` for plain text.
    #[cfg(test)]
    pub fn class_name(&self) -> Option<&'static str> {
        self.cls.map(|c| TOKEN_CLASSES[c as usize])
    }
}

/// Split a line's text into styled chunks by its spans. Span lengths count **code points**,
/// so multi-byte characters line up with the engine's spans; the chunks are byte ranges.
/// No spans gives one plain chunk; an uncovered remainder is appended plain; a class id
/// outside [`TOKEN_CLASSES`] reads as plain.
pub fn split_by_spans(text: &str, spans: Option<&[Span]>) -> Vec<Chunk> {
    let spans = spans.unwrap_or_default();
    if spans.is_empty() {
        return vec![Chunk {
            range: 0..text.len(),
            cls: None,
        }];
    }
    let mut out = Vec::with_capacity(spans.len() + 1);
    let mut chars = text.char_indices();
    let mut start = 0;
    for s in spans {
        if start >= text.len() {
            break;
        }
        if s.len == 0 {
            continue;
        }
        let end = chars
            .by_ref()
            .nth(s.len - 1)
            .map_or(text.len(), |(i, c)| i + c.len_utf8());
        let cls = s.cls.filter(|&c| (c as usize) < TOKEN_CLASSES.len());
        out.push(Chunk {
            range: start..end,
            cls,
        });
        start = end;
    }
    if start < text.len() {
        out.push(Chunk {
            range: start..text.len(),
            cls: None,
        });
    }
    out
}

/// The sign column's glyph for a line kind (React uses a minus sign, not a hyphen).
pub fn sign(kind: DiffLineKind) -> &'static str {
    match kind {
        DiffLineKind::Add => "+",
        DiffLineKind::Del => "\u{2212}",
        DiffLineKind::Context => " ",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::diff::DiffHunk;

    fn ctx(o: u32, n: u32, text: &str) -> DiffLine {
        DiffLine {
            kind: DiffLineKind::Context,
            old_no: Some(o),
            new_no: Some(n),
            text: text.into(),
            spans: None,
        }
    }
    fn del(o: u32, text: &str) -> DiffLine {
        DiffLine {
            kind: DiffLineKind::Del,
            old_no: Some(o),
            new_no: None,
            text: text.into(),
            spans: None,
        }
    }
    fn add(n: u32, text: &str) -> DiffLine {
        DiffLine {
            kind: DiffLineKind::Add,
            old_no: None,
            new_no: Some(n),
            text: text.into(),
            spans: None,
        }
    }
    fn diff(lines: Vec<DiffLine>) -> FileDiff {
        FileDiff {
            binary: false,
            truncated: false,
            hunks: vec![DiffHunk {
                old_start: 1,
                old_lines: 1,
                new_start: 1,
                new_lines: 1,
                header: "@@ -1 +1 @@".into(),
                lines,
            }],
        }
    }

    /// The pairs of a side-by-side row list, resolved to line texts.
    fn pairs(d: &FileDiff) -> Vec<(Option<&str>, Option<&str>)> {
        side_by_side_rows(d)
            .into_iter()
            .filter_map(|r| match r {
                SbsRow::Pair { left, right } => Some((
                    left.map(|l| l.get(d).text.as_str()),
                    right.map(|r| r.get(d).text.as_str()),
                )),
                SbsRow::Hunk(_) => None,
            })
            .collect()
    }

    #[test]
    fn inline_emits_a_header_row_then_one_row_per_line() {
        let d = diff(vec![ctx(1, 1, "a"), del(2, "b"), add(2, "c")]);
        let rows = inline_rows(&d);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], InlineRow::Hunk(0));
        assert!(rows[1..].iter().all(|r| matches!(r, InlineRow::Line(_))));
        let InlineRow::Line(l) = rows[3] else {
            panic!("a line row")
        };
        assert_eq!(l.get(&d).text, "c");
    }

    #[test]
    fn sbs_pairs_context_on_both_sides() {
        let d = diff(vec![ctx(1, 1, "a")]);
        let rows = side_by_side_rows(&d);
        let at = LineRef { hunk: 0, line: 0 };
        assert_eq!(
            rows[1],
            SbsRow::Pair {
                left: Some(at),
                right: Some(at)
            }
        );
    }

    #[test]
    fn sbs_zips_a_del_run_against_an_add_run() {
        let d = diff(vec![
            del(1, "old1"),
            del(2, "old2"),
            add(1, "new1"),
            add(2, "new2"),
        ]);
        assert_eq!(
            pairs(&d),
            [(Some("old1"), Some("new1")), (Some("old2"), Some("new2"))]
        );
    }

    #[test]
    fn sbs_leaves_the_shorter_side_empty_on_uneven_runs() {
        let d = diff(vec![del(1, "only old"), add(1, "new1"), add(2, "new2")]);
        assert_eq!(
            pairs(&d),
            [(Some("only old"), Some("new1")), (None, Some("new2"))]
        );
    }

    #[test]
    fn sbs_a_pure_addition_has_only_a_right_side() {
        let d = diff(vec![ctx(1, 1, "a"), add(2, "added")]);
        assert_eq!(pairs(&d), [(Some("a"), Some("a")), (None, Some("added"))]);
    }

    #[test]
    fn sbs_handles_a_lone_add_after_dels_and_several_hunks() {
        let mut d = diff(vec![del(1, "x")]);
        d.hunks.push(d.hunks[0].clone());
        d.hunks[1].lines = vec![add(5, "y"), ctx(6, 6, "z")];
        let rows = side_by_side_rows(&d);
        assert_eq!(
            rows.iter().filter(|r| matches!(r, SbsRow::Hunk(_))).count(),
            2
        );
        assert_eq!(
            pairs(&d),
            [(Some("x"), None), (None, Some("y")), (Some("z"), Some("z"))]
        );
    }

    fn texts<'a>(text: &'a str, chunks: &[Chunk]) -> Vec<(&'a str, Option<&'static str>)> {
        chunks
            .iter()
            .map(|c| (&text[c.range.clone()], c.class_name()))
            .collect()
    }

    fn sp(len: usize, cls: Option<u8>) -> Span {
        Span { len, cls }
    }

    #[test]
    fn no_spans_give_a_single_plain_chunk() {
        assert_eq!(
            texts("hello", &split_by_spans("hello", None)),
            [("hello", None)]
        );
        assert_eq!(
            texts("hello", &split_by_spans("hello", Some(&[]))),
            [("hello", None)]
        );
    }

    #[test]
    fn maps_class_ids_to_names_and_slices_in_order() {
        let t = "fn x";
        let chunks = split_by_spans(t, Some(&[sp(2, Some(0)), sp(1, None), sp(1, Some(10))]));
        assert_eq!(
            texts(t, &chunks),
            [
                ("fn", Some("keyword")),
                (" ", None),
                ("x", Some("variable"))
            ]
        );
    }

    #[test]
    fn slices_by_code_points_not_bytes() {
        // The emoji is one code point but four bytes; a span of 1 takes all of it.
        let t = "😀x";
        let chunks = split_by_spans(t, Some(&[sp(1, Some(1)), sp(1, Some(10))]));
        assert_eq!(
            texts(t, &chunks),
            [("😀", Some("string")), ("x", Some("variable"))]
        );
        let t = "café π";
        let chunks = split_by_spans(t, Some(&[sp(4, Some(1)), sp(2, None)]));
        assert_eq!(texts(t, &chunks), [("café", Some("string")), (" π", None)]);
    }

    #[test]
    fn appends_an_uncovered_remainder_as_plain_text() {
        let t = "abcd";
        assert_eq!(
            texts(t, &split_by_spans(t, Some(&[sp(2, Some(0))]))),
            [("ab", Some("keyword")), ("cd", None)]
        );
    }

    #[test]
    fn overlong_spans_stop_at_the_end_and_bad_classes_are_plain() {
        let t = "ab";
        assert_eq!(
            texts(
                t,
                &split_by_spans(t, Some(&[sp(5, Some(99)), sp(1, Some(0))]))
            ),
            [("ab", None)]
        );
        // A zero-length span adds nothing.
        assert_eq!(
            texts(
                t,
                &split_by_spans(t, Some(&[sp(0, Some(0)), sp(2, Some(2))]))
            ),
            [("ab", Some("comment"))]
        );
    }

    #[test]
    fn signs_match_the_react_glyphs() {
        assert_eq!(sign(DiffLineKind::Add), "+");
        assert_eq!(sign(DiffLineKind::Del), "−");
        assert_eq!(sign(DiffLineKind::Context), " ");
    }
}
