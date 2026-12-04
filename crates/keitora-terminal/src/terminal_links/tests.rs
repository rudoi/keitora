//! The TS `terminalLinks` suite, case for case (65 expanded cases), plus a few
//! new ones for the Rust-only pieces. Ranges in assertions are written 1-based
//! as in the TS (through [`rng`]) and compared 0-based.
//!
//! Adapted: the TS tests that install the xterm link handler check DOM wiring
//! (listeners, the tooltip element, disposal). Here the same decisions run
//! through [`should_activate`] and [`DragTracker`], and opening through a
//! [`RecordingOpener`]; the tooltip and disposal have no pure counterpart and
//! belong to the pane.

use super::*;
use crate::opener::{Opened, RecordingOpener};
use crate::rows::{CellView, FixtureRows};

/// A terminal of `rows`; with `wrapped`, every row after the first is marked
/// soft-wrapped. "界" is wide; combining marks join their cell.
fn fixture(rows: &[&str], cols: usize, wrapped: bool) -> FixtureRows {
    let cells: Vec<Vec<CellView>> = rows
        .iter()
        .map(|row| {
            let mut cells: Vec<CellView> = Vec::new();
            for c in row.chars() {
                if ('\u{300}'..='\u{36f}').contains(&c) {
                    if let Some(last) = cells.last_mut() {
                        last.chars.push(c);
                        continue;
                    }
                }
                if c == '界' {
                    cells.push(CellView::new("界", 2));
                    cells.push(CellView::new("", 0));
                } else {
                    cells.push(CellView::new(&c.to_string(), 1));
                }
            }
            while cells.len() < cols {
                cells.push(CellView::new("", 1));
            }
            cells
        })
        .collect();
    let wraps = (0..rows.len()).map(|i| wrapped && i > 0).collect();
    FixtureRows::with_wraps(cells, wraps)
}

/// The links on 1-based row `row`, as the TS provider is asked for them.
fn links_at(buf: &FixtureRows, cols: usize, row: usize) -> Vec<RowLink> {
    links_at_row(buf, cols, row - 1)
}

/// A link range from the TS's 1-based cells.
fn rng(sx: usize, sy: usize, ex: usize, ey: usize) -> LinkRange {
    LinkRange {
        start: CellPos {
            x: sx - 1,
            y: sy - 1,
        },
        end: CellPos {
            x: ex - 1,
            y: ey - 1,
        },
    }
}

fn file(path: &str, line: Option<u64>, column: Option<u64>) -> Option<TerminalDestination> {
    Some(TerminalDestination::File {
        path: path.into(),
        line,
        column,
    })
}

fn click(link: &RowLink, opener: &RecordingOpener) -> Result<(), String> {
    activate_terminal_link(&link.text, link.delimited, &link.fallbacks, opener)
}

fn files(o: &RecordingOpener) -> Vec<String> {
    o.calls()
        .into_iter()
        .filter_map(|c| match c {
            Opened::File(p) => Some(p),
            Opened::Url(_) => None,
        })
        .collect()
}

fn unavailable(detail: &str) -> OpenError {
    OpenError::Unavailable(detail.into())
}

// ---- terminal destination classification

#[test]
fn parses_file_links_with_locations() {
    let cases: [(&str, &str, Option<u64>, Option<u64>); 10] = [
        ("D:/repo/file.ts:42:3", "D:/repo/file.ts", Some(42), Some(3)),
        ("/D:/repo/file.ts:42", "D:/repo/file.ts", Some(42), None),
        ("D:\\repo\\file.ts:2", "D:\\repo\\file.ts", Some(2), None),
        ("src/file.ts:9", "src/file.ts", Some(9), None),
        ("file.ts:7", "file.ts", Some(7), None),
        ("/repo/file.ts", "/repo/file.ts", None, None),
        (
            "file:///D:/My%20Project/a%2520b.ts#L42C3",
            "D:/My Project/a%20b.ts",
            Some(42),
            Some(3),
        ),
        (
            "file://localhost/repo/file.ts:5",
            "/repo/file.ts",
            Some(5),
            None,
        ),
        ("src/a%20b.ts", "src/a%20b.ts", None, None),
        ("README.md", "README.md", None, None),
    ];
    for (input, path, line, column) in cases {
        assert_eq!(
            classify_terminal_link(input, false),
            file(path, line, column),
            "{input}"
        );
    }
}

#[test]
fn rejects_unsafe_or_unsupported_links() {
    let cases: [&str; 19] = [
        "javascript:alert(1)",
        "data:text/html,test",
        "mailto:a@b.com",
        "https:example.com",
        "https://",
        "https://exa mple.com",
        "https://example.com\\evil",
        "file://server/share/a.ts",
        "file:///x/%ZZ.ts",
        "file:///x/a.ts?query",
        "file:///x/a.ts#unexpected",
        "file:////server/a.ts",
        "\\\\server\\a.ts",
        "\\\\?\\D:\\a.ts",
        "D:relative.ts",
        "D:/x/a.ts:stream",
        "src/a.ts:0",
        "src/a.ts\n",
        "file:///x/a%00.ts",
    ];
    for input in cases {
        assert_eq!(classify_terminal_link(input, false), None, "{input:?}");
    }
}

#[test]
fn accepts_only_explicit_web_urls() {
    assert_eq!(
        classify_terminal_link("HTTPS://Example.com/a?q=1#part", false),
        Some(TerminalDestination::Web {
            url: "https://example.com/a?q=1#part".into()
        })
    );
}

#[test]
fn requires_delimiter_context_for_root_level_filenames_with_spaces() {
    assert_eq!(classify_terminal_link("hello world.txt", false), None);
    assert_eq!(
        classify_terminal_link("hello world.txt", true),
        file("hello world.txt", None, None)
    );
    assert_eq!(classify_terminal_link("ordinary prose", true), None);
    assert_eq!(
        classify_terminal_link("javascript:hello world.txt", true),
        None
    );
}

// ---- printed file references

#[test]
fn recognizes_delimited_spaces_and_excludes_web_destinations() {
    let text = "See `src/My File.ts:4`, \"D:/My Project/a.ts:5\" and [file](</D:/My Project/b.ts:6>). https://example.com/src/no.ts src/yes.ts:7.";
    let matches = find_file_references(text);
    let texts: Vec<&str> = matches.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "src/My File.ts:4",
            "D:/My Project/a.ts:5",
            "/D:/My Project/b.ts:6",
            "src/yes.ts:7"
        ]
    );
    for m in &matches {
        assert_eq!(&text[m.index..m.index + m.text.len()], m.text);
    }
}

#[test]
fn does_not_turn_url_substrings_into_file_links() {
    assert!(find_file_references("https://example.com/src/a.ts javascript:src/a.ts").is_empty());
}

#[test]
fn accepts_filenames_in_markdown_and_backticks() {
    let texts: Vec<String> = find_file_references("[README](README.md) `README.md`")
        .into_iter()
        .map(|m| m.text)
        .collect();
    assert_eq!(texts, ["README.md", "README.md"]);
}

// ---- native activation

#[test]
fn strips_locations_before_opening_a_file() {
    // The TS also checks the pane's project and worktree are passed; here a
    // relative path resolves against the pane's cwd inside the opener.
    let o = RecordingOpener::new();
    assert_eq!(
        activate_terminal_link("src/a.ts:42:3", false, &[], &o),
        Ok(())
    );
    assert_eq!(o.calls(), [Opened::File("src/a.ts".into())]);
}

#[test]
fn opens_web_links_locally() {
    let o = RecordingOpener::new();
    activate_terminal_link("https://example.com", false, &[], &o).unwrap();
    assert_eq!(o.calls(), [Opened::Url("https://example.com/".into())]);
}

#[test]
fn reports_unsupported_links_and_native_errors() {
    let o = RecordingOpener::new();
    assert_eq!(
        activate_terminal_link("javascript:alert(1)", false, &[], &o),
        Err("Could not open link: Unsupported or invalid terminal link.".into())
    );
    assert!(o.calls().is_empty());
    o.fail_next_url(OpenError::Refused("browser unavailable".into()));
    assert_eq!(
        activate_terminal_link("https://example.com", false, &[], &o),
        Err("Could not open link: browser unavailable".into())
    );
    o.fail_next_file(OpenError::Refused("Missing file".into()));
    assert_eq!(
        activate_terminal_link("src/missing.ts", false, &[], &o),
        Err("Could not open link: Missing file".into())
    );
}

#[test]
fn tries_fallbacks_in_order_only_while_the_file_is_unavailable() {
    let o = RecordingOpener::new();
    o.fail_next_file(unavailable("not found"));
    o.fail_next_file(OpenError::Refused(
        "Executable files cannot be opened from terminal links".into(),
    ));
    let fallbacks = [
        LinkReading {
            text: "src/a.ts".into(),
            delimited: false,
        },
        LinkReading {
            text: "b.ts".into(),
            delimited: false,
        },
    ];
    let result = activate_terminal_link("src/ab.ts", false, &fallbacks, &o);
    assert_eq!(files(&o), ["src/ab.ts", "src/a.ts"]);
    assert_eq!(
        result,
        Err("Could not open link: File is unavailable: not found".into())
    );
}

#[test]
fn ignores_hidden_panes() {
    // The TS returns early when the pane is not active; the pane asks first.
    assert!(!should_activate(false, true, false, false));
    assert!(should_activate(true, true, false, false));
}

// ---- the provider

#[test]
fn maps_wrapped_file_references_after_wide_and_combining_cells() {
    let buf = fixture(&["界e\u{301} src/long", "file.ts:42"], 12, true);
    for row in [1, 2] {
        let l = &links_at(&buf, 12, row)[0];
        assert_eq!(l.text, "src/longfile.ts:42");
        assert_eq!(l.range, rng(5, 1, 10, 2));
    }
}

#[test]
fn opens_the_full_delimited_filename() {
    let cases: [&str; 5] = [
        "\"hello world.txt\"",
        "'hello world.txt'",
        "`hello world.txt`",
        "[file](<hello world.txt>)",
        "[file](hello world.txt)",
    ];
    for reference in cases {
        let cols = reference.len();
        let buf = fixture(&[reference], cols, true);
        let links = links_at(&buf, cols, 1);
        assert_eq!(links.len(), 1, "{reference}");
        let link = &links[0];
        assert_eq!(link.text, "hello world.txt");
        let at = reference.find("hello world.txt").unwrap();
        assert_eq!(
            link.range,
            rng(at + 1, 1, at + "hello world.txt".len(), 1),
            "{reference}"
        );
        let o = RecordingOpener::new();
        assert_eq!(click(link, &o), Ok(()));
        assert_eq!(o.calls(), [Opened::File("hello world.txt".into())]);
    }
}

#[test]
fn wires_web_links_and_osc_targets_through_the_activation_guards() {
    let buf = fixture(&["https://exam", "ple.com/a."], 12, true);
    let web = &links_at(&buf, 12, 1)[0];
    assert_eq!(web.text, "https://example.com/a");
    let o = RecordingOpener::new();
    click(web, &o).unwrap();
    assert_eq!(o.calls(), [Opened::Url("https://example.com/a".into())]);
    // An OSC 8 target goes through the same classifier.
    activate_terminal_link("file:///D:/repo/a.ts#L7", false, &[], &o).unwrap();
    assert_eq!(o.calls()[1], Opened::File("D:/repo/a.ts".into()));
    // A right click, a selection, or a drag over 4 px does not open.
    assert!(!should_activate(true, false, false, false));
    assert!(!should_activate(true, true, false, true));
    let mut drag = DragTracker::default();
    drag.mouse_down(10.0, 10.0);
    drag.mouse_move(30.0, 10.0, true);
    assert!(!should_activate(true, true, drag.dragged(), false));
    // A new press starts over.
    drag.mouse_down(10.0, 10.0);
    assert!(should_activate(true, true, drag.dragged(), false));
}

// ---- links across repainted rows (a repainted screen never marks rows wrapped)

fn repainted(rows: &[&str], cols: usize) -> FixtureRows {
    fixture(rows, cols, false)
}

#[test]
fn joins_a_url_across_a_filled_row_and_drops_the_gutter_indent() {
    let buf = repainted(&["see https://example.", "  com/docs/page then"], 20);
    for row in [1, 2] {
        let links = links_at(&buf, 20, row);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].text, "https://example.com/docs/page");
        assert_eq!(links[0].range, rng(5, 1, 15, 2));
    }
    let o = RecordingOpener::new();
    click(&links_at(&buf, 20, 2)[0], &o).unwrap();
    assert_eq!(
        o.calls(),
        [Opened::Url("https://example.com/docs/page".into())]
    );
}

#[test]
fn joins_a_file_path_across_a_filled_row() {
    let buf = repainted(&["edit src/compone", "  nts/main.rs:12"], 16);
    for row in [1, 2] {
        let l = &links_at(&buf, 16, row)[0];
        assert_eq!(l.text, "src/components/main.rs:12");
        assert_eq!(l.range, rng(6, 1, 16, 2));
    }
    let o = RecordingOpener::new();
    click(&links_at(&buf, 16, 1)[0], &o).unwrap();
    assert_eq!(files(&o), ["src/components/main.rs"]);
}

#[test]
fn falls_back_to_the_first_rows_part_when_a_path_absorbed_the_next_rows_prose() {
    let buf = repainted(&["open src/main.rs", "  then run it"], 16);
    let link = links_at(&buf, 16, 1).remove(0);
    assert_eq!(link.text, "src/main.rsthen");
    assert_eq!(link.range, rng(6, 1, 6, 2));
    let o = RecordingOpener::new();
    o.fail_next_file(unavailable("not found"));
    assert_eq!(click(&link, &o), Ok(()));
    assert_eq!(files(&o), ["src/main.rsthen", "src/main.rs"]);

    let o = RecordingOpener::new();
    o.fail_next_file(unavailable("not found"));
    o.fail_next_file(unavailable("also missing"));
    assert_eq!(
        click(&link, &o),
        Err("Could not open link: File is unavailable: not found".into())
    );
    assert_eq!(files(&o).len(), 2);
}

#[test]
fn keeps_a_rows_file_link_with_a_location_when_the_next_rows_word_glues_onto_it() {
    let buf = repainted(&["open src/main.rs:12", "  then run it"], 19);
    let links = links_at(&buf, 19, 1);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].text, "src/main.rs:12");
    assert_eq!(links[0].range, rng(6, 1, 19, 1));
    assert!(links_at(&buf, 19, 2).is_empty());
    let o = RecordingOpener::new();
    click(&links[0], &o).unwrap();
    assert_eq!(files(&o), ["src/main.rs"]);
}

#[test]
fn falls_back_to_the_rows_own_path_when_it_absorbed_the_last_word_of_the_row_above() {
    let buf = repainted(&["see the file", "  src/a.ts:3 ok"], 12);
    let link = links_at(&buf, 12, 2).remove(0);
    assert_eq!(link.text, "filesrc/a.ts:3");
    assert_eq!(link.range, rng(9, 1, 12, 2));
    let o = RecordingOpener::new();
    o.fail_next_file(unavailable("not found"));
    assert_eq!(click(&link, &o), Ok(()));
    assert_eq!(files(&o).len(), 2);
    assert_eq!(files(&o)[1], "src/a.ts");
}

#[test]
fn does_not_fall_back_when_the_open_was_refused_rather_than_missing() {
    let buf = repainted(&["see the file", "  src/a.ts:3 ok"], 12);
    let o = RecordingOpener::new();
    o.fail_next_file(OpenError::Refused(
        "Only existing regular files can be opened".into(),
    ));
    assert_eq!(
        click(&links_at(&buf, 12, 2)[0], &o),
        Err("Could not open link: Only existing regular files can be opened".into())
    );
    assert_eq!(files(&o).len(), 1);
}

#[test]
fn falls_back_to_a_delimited_path_with_the_dropped_indent_kept_as_a_real_space() {
    let buf = repainted(&["see \"src/my", " file.ts\" ok"], 11);
    let link = links_at(&buf, 11, 1).remove(0);
    assert_eq!(link.text, "src/myfile.ts");
    let o = RecordingOpener::new();
    o.fail_next_file(unavailable("not found"));
    assert_eq!(click(&link, &o), Ok(()));
    assert_eq!(files(&o), ["src/myfile.ts", "src/my file.ts"]);
}

#[test]
fn drops_a_no_break_space_indent_on_a_filled_row_join() {
    let buf = repainted(&["edit src/compone", "\u{a0}\u{a0}nts/main.rs:12"], 16);
    let l = &links_at(&buf, 16, 2)[0];
    assert_eq!(l.text, "src/components/main.rs:12");
    assert_eq!(l.range, rng(6, 1, 16, 2));
}

#[test]
fn does_not_let_a_url_at_the_right_edge_absorb_the_next_rows_word() {
    let buf = repainted(&["see https://example.com/docs", "  and more"], 28);
    let links = links_at(&buf, 28, 1);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].text, "https://example.com/docs");
    assert_eq!(links[0].range, rng(5, 1, 28, 1));
    assert!(links_at(&buf, 28, 2).is_empty());
}

#[test]
fn does_not_join_a_row_that_stops_short_of_the_last_cell() {
    let buf = repainted(&["see https://example", "  .com/docs"], 20);
    let links = links_at(&buf, 20, 1);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].text, "https://example");
    assert_eq!(links[0].range, rng(5, 1, 19, 1));
}

#[test]
fn does_not_join_a_filled_row_onto_a_blank_row() {
    let buf = repainted(&["src/a.ts:1", "      "], 10);
    let links = links_at(&buf, 10, 1);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].text, "src/a.ts:1");
    assert_eq!(links[0].range, rng(1, 1, 10, 1));
}

#[test]
fn does_not_join_a_row_ending_in_a_box_drawing_border() {
    let buf = repainted(&["│ https://exam │", "│ ple.com      │"], 16);
    let links = links_at(&buf, 16, 1);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].text, "https://exam");
    assert_eq!(links[0].range, rng(3, 1, 14, 1));
}

#[test]
fn joins_at_a_wide_glyph_filling_the_last_two_cells() {
    let buf = repainted(&["see src/界", "  a.ts:3"], 10);
    for row in [1, 2] {
        let l = &links_at(&buf, 10, row)[0];
        assert_eq!(l.text, "src/界a.ts:3");
        assert_eq!(l.range, rng(5, 1, 8, 2));
    }
}

#[test]
fn joins_past_the_padding_cell_a_wrapped_wide_glyph_leaves() {
    let buf = repainted(&["see src/a", "界.ts:3"], 10);
    for row in [1, 2] {
        let l = &links_at(&buf, 10, row)[0];
        assert_eq!(l.text, "src/a界.ts:3");
        assert_eq!(l.range, rng(5, 1, 7, 2));
    }
}

// ---- Rust-only: what one scan costs

/// A reader that counts the cell reads of each row made through it.
struct Counting<'a> {
    inner: &'a FixtureRows,
    reads: std::cell::RefCell<std::collections::BTreeMap<usize, usize>>,
}

impl RowReader for Counting<'_> {
    fn rows(&self) -> usize {
        self.inner.rows()
    }

    fn cells(&self, row: usize) -> Option<Vec<CellView>> {
        *self.reads.borrow_mut().entry(row).or_default() += 1;
        self.inner.cells(row)
    }

    fn wrapped(&self, row: usize) -> bool {
        self.inner.wrapped(row)
    }
}

#[test]
fn a_scan_reads_each_rows_cells_at_most_twice() {
    let buf = repainted(&["see https://exa", "mple.com/docs a", "  b", "c"], 15);
    let counting = Counting {
        inner: &buf,
        reads: Default::default(),
    };
    let line = logical_line_at(&BufferLinkRows::new(&counting, 15), 1, 100);
    assert!(
        line.text.starts_with("see https://example.com/docs ab"),
        "{:?}",
        line.text
    );
    // A row's blank and filled checks share one read; its text takes one more.
    let reads = counting.reads.borrow();
    assert!(reads.values().all(|&n| n <= 2), "{reads:?}");
}

#[test]
fn a_parsed_url_classifies_as_its_text_does() {
    for text in [
        "https://example.com/docs",
        "HTTPS://Example.com/a?q=1#part",
        "http://",
        "https://example.com/a b",
        "file:///a.ts",
        " https://example.com",
    ] {
        let Ok(url) = url::Url::parse(text) else {
            continue;
        };
        let want = match classify_terminal_link(text, false) {
            Some(web @ TerminalDestination::Web { .. }) => Some(web),
            _ => None,
        };
        assert_eq!(classify_web_link(text, &url), want, "{text:?}");
    }
}

// ---- logical lines

fn reader(buf: &FixtureRows, cols: usize) -> BufferLinkRows<'_> {
    BufferLinkRows::new(buf, cols)
}

#[test]
fn builds_the_same_line_from_any_of_its_rows_with_the_indent_left_out_of_the_maps() {
    let buf = repainted(&["abcd", "  e", "gh"], 4);
    let r = reader(&buf, 4);
    for row in [0, 1] {
        assert_eq!(
            logical_line_at(&r, row, 100),
            LogicalLine {
                text: "abcde ".into(),
                xs: vec![0, 1, 2, 3, 2, 3],
                ys: vec![0, 0, 0, 0, 1, 1],
                breaks: vec![4],
                indents: vec!["  ".into()],
            }
        );
    }
    // "  e" stops short of the last cell, so the third row starts a line of its own.
    assert_eq!(logical_line_at(&r, 2, 100).text, "gh  ");
}

#[test]
fn caps_the_rows_a_line_spans() {
    let buf = repainted(&["abcd", "efgh", "ijkl", "mnop"], 4);
    let r = reader(&buf, 4);
    assert_eq!(logical_line_at(&r, 1, 1).text, "abcdefgh");
    assert_eq!(joins_next(&r, 3), None);
}

#[test]
fn joins_soft_wrapped_rows_verbatim() {
    let buf = fixture(&["ab  ", "  cd"], 4, true);
    let r = reader(&buf, 4);
    assert_eq!(joins_next(&r, 0), Some(RowJoin::Wrap));
    let line = logical_line_at(&r, 1, 100);
    assert_eq!(line.text, "ab    cd");
    assert!(line.breaks.is_empty());
}

#[test]
fn keeps_a_url_joined_while_the_text_past_the_join_is_more_than_letters() {
    let links = find_line_links("https://example.com/do/csand", &[22, 25], &[]);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].text, "https://example.com/do/cs");
    assert_eq!(links[0].index, 0);
}

#[test]
fn prefers_a_web_link_over_a_file_reading_of_the_same_text() {
    assert_eq!(
        find_line_links("see https://example.com/src/a.ts:3 now", &[], &[]),
        vec![LineLink::new("https://example.com/src/a.ts:3", 4, false)]
    );
}

// ---- new: the Rust-only pieces

#[test]
fn offsets_are_bytes_and_ranges_still_land_on_cells() {
    // "é" is two bytes before the link; the link still maps to its cells.
    let buf = repainted(&["é src/a.ts:1"], 12);
    let links = links_at(&buf, 12, 1);
    assert_eq!(links[0].range, rng(3, 1, 12, 1));
    let refs = find_file_references("é src/a.ts:1");
    assert_eq!(refs[0].index, 3);
}

#[test]
fn link_at_cell_finds_the_link_under_any_of_its_cells() {
    let buf = repainted(&["see https://example.", "  com/docs/page then"], 20);
    let links = links_at(&buf, 20, 1);
    let hit = |x, y| link_at_cell(&links, CellPos { x, y }).map(|l| l.text.as_str());
    assert_eq!(hit(4, 0), Some("https://example.com/docs/page"));
    assert_eq!(hit(19, 0), Some("https://example.com/docs/page"));
    assert_eq!(hit(14, 1), Some("https://example.com/docs/page"));
    assert_eq!(hit(3, 0), None);
    assert_eq!(hit(15, 1), None);
}

#[test]
fn the_drag_tracker_needs_a_held_button_and_more_than_four_pixels() {
    let mut d = DragTracker::default();
    d.mouse_move(100.0, 100.0, true);
    assert!(!d.dragged(), "no press yet");
    d.mouse_down(0.0, 0.0);
    d.mouse_move(2.0, 3.0, true);
    assert!(!d.dragged(), "3.6 px is under the slop");
    d.mouse_move(10.0, 10.0, false);
    assert!(!d.dragged(), "a hover with no button held");
    d.mouse_move(3.0, 3.0, true);
    assert!(d.dragged(), "4.24 px is over it");
}

#[test]
fn locations_past_a_safe_integer_or_zero_are_refused() {
    assert_eq!(
        classify_terminal_link("a.ts:9007199254740991", false),
        file("a.ts", Some(9_007_199_254_740_991), None)
    );
    assert_eq!(classify_terminal_link("a.ts:9007199254740992", false), None);
    assert_eq!(classify_terminal_link("a.ts:1:0", false), None);
    assert_eq!(classify_terminal_link("file:///a.ts#L0", false), None);
    assert_eq!(
        classify_terminal_link("a.ts:99999999999999999999999", false),
        None
    );
}
