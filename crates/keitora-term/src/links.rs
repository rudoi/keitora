//! Web and file links in terminal output, ported from the earlier TypeScript
//! `terminalLinks` over [`RowReader`].
//!
//! Adaptations from the TS:
//! - Offsets into a line's text are UTF-8 bytes (the TS uses UTF-16 units), so
//!   a link's `index` and the [`LogicalLine`] maps are per byte. Cells and rows
//!   are 0-based (xterm's link ranges are 1-based), and a [`LinkRange`]'s end is
//!   the link's last cell, inclusive, as xterm's is.
//! - The patterns run on the `regex` crate with ASCII `[0-9]` and `[A-Za-z]`
//!   where the TS has `\d` and `/[a-z]/i` (JS reads those as ASCII; `regex` as
//!   Unicode). None of them needs lookaround.
//! - URLs parse with the `url` crate, which implements the same WHATWG parser
//!   as the browser's `URL`.
//! - The DOM wiring (`installTerminalLinks`: listeners, the tooltip element,
//!   disposal) is the pane's job; its decisions are here as
//!   [`should_activate`] and [`DragTracker`], and opening goes through an
//!   [`Opener`] with typed errors: the fallbacks key off
//!   [`OpenError::Unavailable`] instead of a message prefix.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::buffer_text::{buffer_row_cells, is_blank, is_filled_cells, RowCells};
use crate::rows::RowReader;

mod opener;
pub use opener::{OpenError, Opened, Opener, RecordingOpener};

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid built-in pattern")
}

/// Where a link goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalDestination {
    /// A web page: the normalised http(s) URL.
    Web { url: String },
    /// A file, with an optional 1-based line and column.
    File {
        path: String,
        line: Option<u64>,
        column: Option<u64>,
    },
}

/// The largest integer a JS number holds exactly; larger locations are refused.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

fn has_control_characters(text: &str) -> bool {
    text.chars().any(|c| (c as u32) < 32 || c as u32 == 127)
}

/// JS `String.prototype.trim`: Unicode white space, line ends and the BOM.
fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// `decodeURIComponent`: `%XX` escapes to bytes, which must then be UTF-8.
fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3)?;
            let hex = std::str::from_utf8(hex).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

static HTTP_START: LazyLock<Regex> = LazyLock::new(|| re(r"^(?i-u:https?)://"));
static SPACE_OR_BACKSLASH: LazyLock<Regex> = LazyLock::new(|| re(r"\s|\\"));
static FILE_START: LazyLock<Regex> = LazyLock::new(|| re(r"^(?i-u:file):"));
static FILE_URI: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?i-u:file)://([^/]*)(/[^?#]*)(#[^?]*)?$"));
static FRAGMENT: LazyLock<Regex> = LazyLock::new(|| re(r"^#L?([0-9]+)(?:(?::|C)([0-9]+))?$"));
static SCHEME: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z][A-Za-z0-9+.-]*:"));
static DRIVE_PATH: LazyLock<Regex> = LazyLock::new(|| re(r"^/?[A-Za-z]:[\\/]"));
static HOST_PORT: LazyLock<Regex> = LazyLock::new(|| re(r"^[^\s:]+\.[^\s:]+:[0-9]+(?::[0-9]+)?$"));
static SLASH_DRIVE: LazyLock<Regex> = LazyLock::new(|| re(r"^/[A-Za-z]:[\\/]"));
static LOCATION: LazyLock<Regex> = LazyLock::new(|| re(r":([0-9]+)(?::([0-9]+))?$"));
static UNC_START: LazyLock<Regex> = LazyLock::new(|| re(r"^[\\/]{2}"));
static DRIVE_RELATIVE: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z]:[^\\/]"));
static DRIVE: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z]:"));
static DOTTED_DELIMITED: LazyLock<Regex> = LazyLock::new(|| re(r"^[^.]+(?:\.[^.]+)+$"));
static DOTTED_BARE: LazyLock<Regex> = LazyLock::new(|| re(r"^[^\s.]+(?:\.[^\s.]+)+$"));

fn parse_location(digits: Option<regex::Match<'_>>) -> Result<Option<u64>, ()> {
    match digits {
        None => Ok(None),
        Some(m) => match m.as_str().parse::<u64>() {
            Ok(n) if (1..=MAX_SAFE_INTEGER).contains(&n) => Ok(Some(n)),
            _ => Err(()),
        },
    }
}

/// What a link's text points at, or `None` when it is not a link this pane
/// opens. `delimited` (the text came from quotes, backticks or a Markdown link)
/// lets a root-level file name hold spaces.
pub fn classify_terminal_link(text: &str, delimited: bool) -> Option<TerminalDestination> {
    if text.is_empty() || text != js_trim(text) || has_control_characters(text) {
        return None;
    }
    if HTTP_START.is_match(text) {
        if SPACE_OR_BACKSLASH.is_match(text) {
            return None;
        }
        return web_destination(&url::Url::parse(text).ok()?);
    }
    let mut path = text.to_string();
    let mut fragment = String::new();
    let is_file_uri = FILE_START.is_match(text);
    if is_file_uri {
        // Validate before URL normalization can erase a remote authority or traversal.
        let uri = FILE_URI.captures(text)?;
        let authority = uri.get(1).map(|m| m.as_str()).unwrap_or_default();
        if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
            return None;
        }
        path = decode_uri_component(uri.get(2)?.as_str())?;
        fragment = uri
            .get(3)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        if !fragment.is_empty() && !FRAGMENT.is_match(&fragment) {
            return None;
        }
    } else if SCHEME.is_match(text) && !DRIVE_PATH.is_match(text) && !HOST_PORT.is_match(text) {
        return None;
    }
    if SLASH_DRIVE.is_match(&path) {
        path.remove(0);
    }
    let (line, column, located) = if !fragment.is_empty() {
        let caps = FRAGMENT.captures(&fragment)?;
        (
            parse_location(caps.get(1)).ok()?,
            parse_location(caps.get(2)).ok()?,
            true,
        )
    } else if let Some(caps) = LOCATION.captures(&path) {
        let at = caps.get(0).map(|m| m.start()).unwrap_or_default();
        let line = parse_location(caps.get(1));
        let column = parse_location(caps.get(2));
        path.truncate(at);
        (line.ok()?, column.ok()?, true)
    } else {
        (None, None, false)
    };
    let without_drive = DRIVE.replace(&path, "");
    let dotted = if delimited {
        &*DOTTED_DELIMITED
    } else {
        &*DOTTED_BARE
    };
    if path.is_empty()
        || has_control_characters(&path)
        || UNC_START.is_match(&path)
        || DRIVE_RELATIVE.is_match(&path)
        || without_drive.contains(':')
        || (!path.contains(['\\', '/']) && !dotted.is_match(&path) && !located && !is_file_uri)
    {
        return None;
    }
    Some(TerminalDestination::File { path, line, column })
}

/// One way to read a link's text: the text, and whether delimiters made spaces
/// in it unambiguous.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkReading {
    pub text: String,
    pub delimited: bool,
}

/// A link found in a line of text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineLink {
    pub text: String,
    /// Its byte offset in the line.
    pub index: usize,
    pub delimited: bool,
    /// For a file link read across a filled-row join: other readings of it to
    /// open, in order, when it turns out to be missing.
    pub fallbacks: Vec<LinkReading>,
}

impl LineLink {
    fn new(text: &str, index: usize, delimited: bool) -> Self {
        Self {
            text: text.to_string(),
            index,
            delimited,
            fallbacks: Vec::new(),
        }
    }

    fn end(&self) -> usize {
        self.index + self.text.len()
    }

    fn overlaps(&self, other: &LineLink) -> bool {
        self.index < other.end() && other.index < self.end()
    }
}

/// Delimiters make spaces unambiguous; bare references stop at whitespace.
static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"`([^`\r\n]+)`|"([^"\r\n]+)"|'([^'\r\n]+)'|\]\((?:<([^>\r\n]+)>|([^\r\n]+?))\)|[^\s`"'<>()\[\]{}]+"#,
    )
});

/// The file references printed in `text`.
pub fn find_file_references(text: &str) -> Vec<LineLink> {
    let mut results = Vec::new();
    for caps in TOKENS.captures_iter(text) {
        let Some(whole) = caps.get(0) else { continue };
        let delimited = (1..=5).find_map(|i| caps.get(i)).map(|m| m.as_str());
        let candidate =
            delimited.unwrap_or_else(|| whole.as_str().trim_end_matches(['.', ',', ';', '!', '?']));
        if !matches!(
            classify_terminal_link(candidate, delimited.is_some()),
            Some(TerminalDestination::File { .. })
        ) {
            continue;
        }
        let at = whole.as_str().find(candidate).unwrap_or_default();
        results.push(LineLink::new(
            candidate,
            whole.start() + at,
            delimited.is_some(),
        ));
    }
    results
}

// From @xterm/addon-web-links (WebLinksAddon.ts, MIT): everything from
// http(s):// up to the first whitespace or quote, with unsafe characters,
// brackets and trailing punctuation excluded from the end.
static STRICT_URL: LazyLock<Regex> = LazyLock::new(|| {
    re(r#"(https?|HTTPS?):[/]{2}[^\s"'!*(){}|\\^<>`]*[^\s"':,.!?{}|\\^~\[\]`()<>]"#)
});

/// A web link's destination from its parsed URL: one with a host.
fn web_destination(url: &url::Url) -> Option<TerminalDestination> {
    url.host_str()
        .is_some_and(|h| !h.is_empty())
        .then(|| TerminalDestination::Web {
            url: url.as_str().to_string(),
        })
}

/// What [`classify_terminal_link`] makes of `text` as a web link, `url` being
/// `text` parsed already (so a scan parses each candidate once).
fn classify_web_link(text: &str, url: &url::Url) -> Option<TerminalDestination> {
    let plain = !text.is_empty() && text == js_trim(text) && !has_control_characters(text);
    if !plain || !HTTP_START.is_match(text) || SPACE_OR_BACKSLASH.is_match(text) {
        return None;
    }
    web_destination(url)
}

// From @xterm/addon-web-links (WebLinkProvider.ts, MIT): the match must start
// with the scheme, credentials and host the URL parser reads back.
fn is_url(text: &str, url: &url::Url) -> bool {
    let mut host = url.host_str().unwrap_or_default().to_string();
    if let Some(port) = url.port() {
        host.push_str(&format!(":{port}"));
    }
    let protocol = format!("{}:", url.scheme());
    let base = match (url.username(), url.password()) {
        (user, Some(pass)) if !user.is_empty() && !pass.is_empty() => {
            format!("{protocol}//{user}:{pass}@{host}")
        }
        (user, _) if !user.is_empty() => format!("{protocol}//{user}@{host}"),
        _ => format!("{protocol}//{host}"),
    };
    text.to_lowercase().starts_with(&base.to_lowercase())
}

/// Web URLs in `text`, matched as the xterm web links addon matches them.
pub fn find_web_links(text: &str) -> Vec<LineLink> {
    STRICT_URL
        .find_iter(text)
        .filter(|m| {
            let Ok(url) = url::Url::parse(m.as_str()) else {
                return false;
            };
            is_url(m.as_str(), &url) && classify_web_link(m.as_str(), &url).is_some()
        })
        .map(|m| LineLink::new(m.as_str(), m.start(), false))
        .collect()
}

/// How a row continues onto the next: a real soft wrap, or a row filled to its edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowJoin {
    Wrap,
    Filled,
}

/// The rows of a terminal as link detection reads them (0-based rows).
pub trait LinkRows {
    /// The row's text and cell map, read as continuing on the next row or not;
    /// `None` past the buffer.
    fn read(&self, row: usize, joins_next: bool) -> Option<RowCells>;
    /// Whether the terminal marked the row as continuing the row above.
    fn wrapped(&self, row: usize) -> bool;
    /// Whether the row is filled to its last cell.
    fn filled(&self, row: usize) -> bool;
    /// Whether the row is only spaces; `None` past the buffer.
    fn blank(&self, row: usize) -> Option<bool>;
}

/// [`LinkRows`] over a [`RowReader`] `cols` wide. For one scan: a row's blank
/// and filled reads share one read of its cells, kept as long as the reader.
pub struct BufferLinkRows<'a> {
    buf: &'a dyn RowReader,
    cols: usize,
    /// Each row's (blank, filled), `None` past the buffer.
    shapes: RefCell<HashMap<usize, Option<(bool, bool)>>>,
}

impl<'a> BufferLinkRows<'a> {
    pub fn new(buf: &'a dyn RowReader, cols: usize) -> Self {
        Self {
            buf,
            cols,
            shapes: RefCell::default(),
        }
    }

    /// Whether `row` is blank and whether it is filled, from one read.
    fn shape(&self, row: usize) -> Option<(bool, bool)> {
        *self.shapes.borrow_mut().entry(row).or_insert_with(|| {
            let cells = self.buf.cells(row)?;
            let blank = (0..self.cols).all(|col| is_blank(cells.get(col).map_or("", |c| &c.chars)));
            Some((blank, is_filled_cells(self.buf, row, self.cols, &cells)))
        })
    }
}

impl LinkRows for BufferLinkRows<'_> {
    fn read(&self, row: usize, joins_next: bool) -> Option<RowCells> {
        (row < self.buf.rows()).then(|| buffer_row_cells(self.buf, row, self.cols, joins_next))
    }

    fn wrapped(&self, row: usize) -> bool {
        self.buf.wrapped(row)
    }

    fn filled(&self, row: usize) -> bool {
        self.shape(row).is_some_and(|(_, filled)| filled)
    }

    fn blank(&self, row: usize) -> Option<bool> {
        self.shape(row).map(|(blank, _)| blank)
    }
}

/// Whether `row` continues on `row + 1`. A next row the terminal marked wrapped
/// joins verbatim. A repainted screen never marks rows wrapped, so a row filled
/// to its last cell also joins a non-blank next row.
pub fn joins_next(reader: &dyn LinkRows, row: usize) -> Option<RowJoin> {
    let blank = reader.blank(row + 1)?;
    if reader.wrapped(row + 1) {
        return Some(RowJoin::Wrap);
    }
    if !blank && reader.filled(row) {
        return Some(RowJoin::Filled);
    }
    None
}

/// A logical line: its text, the 0-based cell (`xs`) and row (`ys`) of each byte,
/// `breaks`, the byte offsets in `text` where a row joined because the row above
/// was filled begins, and `indents`, the leading spaces dropped at each of those
/// breaks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogicalLine {
    pub text: String,
    pub xs: Vec<usize>,
    pub ys: Vec<usize>,
    pub breaks: Vec<usize>,
    pub indents: Vec<String>,
}

/// The logical line through `row`, spanning at most `max_rows + 1` rows. A row
/// joined because the row above was filled loses its leading spaces and
/// no-break spaces (the indent full-screen programs print under their gutter), so they
/// are absent from the text and the maps.
pub fn logical_line_at(reader: &dyn LinkRows, row: usize, max_rows: usize) -> LogicalLine {
    let mut joins: std::collections::HashMap<usize, Option<RowJoin>> = Default::default();
    let mut join = |r: usize| *joins.entry(r).or_insert_with(|| joins_next(reader, r));
    let mut start = row;
    let mut end = row;
    while start > 0 && end - start < max_rows && join(start - 1).is_some() {
        start -= 1;
    }
    while end - start < max_rows && join(end).is_some() {
        end += 1;
    }
    let mut line = LogicalLine::default();
    for r in start..=end {
        let joined = r < end && join(r).is_some();
        let Some(cells) = reader.read(r, joined) else {
            break;
        };
        let RowCells {
            mut text,
            mut cell_at,
        } = cells;
        if r > start && join(r - 1) == Some(RowJoin::Filled) {
            let indent_len = text.len() - text.trim_start_matches([' ', '\u{a0}']).len();
            let indent = text[..indent_len].to_string();
            text.drain(..indent_len);
            cell_at.drain(..indent_len.min(cell_at.len()));
            line.breaks.push(line.text.len());
            line.indents.push(indent);
        }
        line.text.push_str(&text);
        for i in 0..text.len() {
            line.xs.push(cell_at.get(i).copied().unwrap_or_default());
            line.ys.push(r);
        }
    }
    line
}

/// The web links and the file links not overlapping one in `text`, offset by `offset`.
fn links_in(text: &str, offset: usize) -> (Vec<LineLink>, Vec<LineLink>) {
    let shift = |mut l: LineLink| {
        l.index += offset;
        l
    };
    let web = find_web_links(text);
    let files: Vec<LineLink> = find_file_references(text)
        .into_iter()
        .filter(|f| !web.iter().any(|w| w.overlaps(f)))
        .map(shift)
        .collect();
    (web.into_iter().map(shift).collect(), files)
}

static NOT_A_LETTER: LazyLock<Regex> = LazyLock::new(|| re(r"\P{L}"));

/// A web link crossing filled-row joins, cut back to before the last join it
/// crosses while the text after that join is only letters: a URL ending at the
/// right edge would otherwise absorb the next row's first word. `None` when
/// nothing reads as a URL before the cut.
fn web_across_joins(text: &str, breaks: &[usize], link: LineLink) -> Option<LineLink> {
    let mut current = Some(link);
    while let Some(m) = current {
        let index = m.index;
        let end = m.end();
        let cut = breaks.iter().copied().rfind(|&at| at > index && at < end);
        let Some(cut) = cut else { return Some(m) };
        if NOT_A_LETTER.is_match(&text[cut..end]) {
            return Some(m);
        }
        current = find_web_links(&text[index..cut])
            .into_iter()
            .find(|w| w.index == 0)
            .map(|mut head| {
                head.index = index;
                head
            });
    }
    None
}

/// The web and file links in a line, in order. A file link overlapping a web
/// link is dropped.
///
/// A filled-row join is a guess: it may glue unrelated text onto a link, or drop
/// real spaces with the indent. So links are also read per row (filled-row joins
/// left unjoined), and:
/// - a file link crossing a join carries fallbacks: its span with the indents
///   kept (when delimited, so spaces are part of it), then the per-row file
///   links it overlaps;
/// - a web link crossing a join is kept only while the text past the join is not
///   just letters;
/// - a per-row link no kept link overlaps (one the joined reading lost) is kept
///   as is.
pub fn find_line_links(text: &str, breaks: &[usize], indents: &[String]) -> Vec<LineLink> {
    let (joined_web, joined_files) = links_in(text, 0);
    if breaks.is_empty() {
        let mut all: Vec<LineLink> = joined_web.into_iter().chain(joined_files).collect();
        all.sort_by_key(|l| l.index);
        return all;
    }
    let mut bounds = vec![0];
    bounds.extend_from_slice(breaks);
    bounds.push(text.len());
    let rows: Vec<(Vec<LineLink>, Vec<LineLink>)> = bounds
        .windows(2)
        .map(|w| links_in(&text[w[0]..w[1]], w[0]))
        .collect();
    let crosses = |l: &LineLink| breaks.iter().any(|&at| at > l.index && at < l.end());

    let mut kept: Vec<LineLink> = Vec::new();
    for link in joined_web {
        let web = if crosses(&link) {
            web_across_joins(text, breaks, link)
        } else {
            Some(link)
        };
        kept.extend(web);
    }
    for mut link in joined_files {
        if !crosses(&link) {
            kept.push(link);
            continue;
        }
        let mut fallbacks = Vec::new();
        if link.delimited {
            let mut verbatim = String::new();
            let mut from = link.index;
            for (i, &at) in breaks.iter().enumerate() {
                if at <= link.index || at >= link.end() {
                    continue;
                }
                verbatim.push_str(&text[from..at]);
                verbatim.push_str(indents.get(i).map_or("", String::as_str));
                from = at;
            }
            verbatim.push_str(&text[from..link.end()]);
            if verbatim != link.text {
                fallbacks.push(LinkReading {
                    text: verbatim,
                    delimited: true,
                });
            }
        }
        for part in rows.iter().flat_map(|(_, files)| files) {
            if part.overlaps(&link) {
                fallbacks.push(LinkReading {
                    text: part.text.clone(),
                    delimited: part.delimited,
                });
            }
        }
        link.fallbacks = fallbacks;
        kept.push(link);
    }
    let lost: Vec<LineLink> = rows
        .into_iter()
        .flat_map(|(web, files)| web.into_iter().chain(files))
        .filter(|part| !kept.iter().any(|l| l.overlaps(part)))
        .collect();
    kept.extend(lost);
    kept.sort_by_key(|l| l.index);
    kept
}

/// A cell on the screen, 0-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellPos {
    pub x: usize,
    pub y: usize,
}

/// The cells a link covers: its first cell to its last, inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkRange {
    pub start: CellPos,
    pub end: CellPos,
}

/// A link under a row, with the cells it covers across its rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowLink {
    pub text: String,
    pub delimited: bool,
    pub fallbacks: Vec<LinkReading>,
    pub range: LinkRange,
}

/// Web and file links on `row`, read across the rows its logical line spans. A
/// link's range runs from its first to its last cell, so hovering any of its
/// rows finds the whole link.
pub fn links_at_row(buf: &dyn RowReader, cols: usize, row: usize) -> Vec<RowLink> {
    // Bound work even for pathological output with thousands of joined rows.
    let max_rows = 65536usize.div_ceil(cols.max(1)).max(1);
    let line = logical_line_at(&BufferLinkRows::new(buf, cols), row, max_rows);
    let (xs, ys) = (&line.xs, &line.ys);
    find_line_links(&line.text, &line.breaks, &line.indents)
        .into_iter()
        .filter_map(|m| {
            let first = m.index;
            let last = (m.index + m.text.len()).checked_sub(1)?;
            if last >= xs.len() || row < ys[first] || row > ys[last] {
                return None;
            }
            let last_width = buf
                .cells(ys[last])
                .and_then(|c| c.get(xs[last]).map(|c| usize::from(c.width)))
                .unwrap_or(1);
            Some(RowLink {
                range: LinkRange {
                    start: CellPos {
                        x: xs[first],
                        y: ys[first],
                    },
                    end: CellPos {
                        x: (xs[last] + last_width).saturating_sub(1),
                        y: ys[last],
                    },
                },
                text: m.text,
                delimited: m.delimited,
                fallbacks: m.fallbacks,
            })
        })
        .collect()
}

/// The link whose range holds `cell`, among `links` (from [`links_at_row`]).
pub fn link_at_cell(links: &[RowLink], cell: CellPos) -> Option<&RowLink> {
    links.iter().find(|l| {
        let (s, e) = (l.range.start, l.range.end);
        let after_start = cell.y > s.y || (cell.y == s.y && cell.x >= s.x);
        let before_end = cell.y < e.y || (cell.y == e.y && cell.x <= e.x);
        after_start && before_end
    })
}

/// The pointer a link click needs to have travelled less than, in pixels.
pub const DRAG_SLOP_PX: f32 = 4.0;

/// Whether a press turned into a drag: any move over [`DRAG_SLOP_PX`] with a
/// button held, since the last press.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DragTracker {
    down: Option<(f32, f32)>,
    dragged: bool,
}

impl DragTracker {
    pub fn mouse_down(&mut self, x: f32, y: f32) {
        self.down = Some((x, y));
        self.dragged = false;
    }

    pub fn mouse_move(&mut self, x: f32, y: f32, button_held: bool) {
        if let Some((dx, dy)) = self.down {
            if button_held && (x - dx).hypot(y - dy) > DRAG_SLOP_PX {
                self.dragged = true;
            }
        }
    }

    pub fn dragged(&self) -> bool {
        self.dragged
    }
}

/// Whether a click on a link opens it: the pane is shown, the left button, no
/// drag, and no selection (a selection's click is the selection's).
pub fn should_activate(
    visible: bool,
    left_button: bool,
    dragged: bool,
    has_selection: bool,
) -> bool {
    visible && left_button && !dragged && !has_selection
}

/// Open `text`. A file link that fails because the file is unavailable tries each
/// of `fallbacks` (other readings of the same link) in order, stopping at the
/// first that opens or fails for any other reason; if none opens, the original
/// error is reported. The error is the message the pane shows.
pub fn activate_terminal_link(
    text: &str,
    delimited: bool,
    fallbacks: &[LinkReading],
    opener: &dyn Opener,
) -> Result<(), String> {
    let result = match classify_terminal_link(text, delimited) {
        None => Err(OpenError::Refused(
            "Unsupported or invalid terminal link.".into(),
        )),
        Some(TerminalDestination::Web { url }) => opener.open_url(&url),
        Some(TerminalDestination::File { path, .. }) => {
            open_first_available(&path, fallbacks, opener)
        }
    };
    result.map_err(|e| format!("Could not open link: {e}"))
}

fn open_first_available(
    path: &str,
    fallbacks: &[LinkReading],
    opener: &dyn Opener,
) -> Result<(), OpenError> {
    let Err(error) = opener.open_file(path) else {
        return Ok(());
    };
    if !error.is_unavailable() {
        return Err(error);
    }
    let mut tried: HashSet<String> = HashSet::from([path.to_string()]);
    for reading in fallbacks {
        let Some(TerminalDestination::File { path: other, .. }) =
            classify_terminal_link(&reading.text, reading.delimited)
        else {
            continue;
        };
        if !tried.insert(other.clone()) {
            continue;
        }
        match opener.open_file(&other) {
            Ok(()) => return Ok(()),
            Err(e) if !e.is_unavailable() => break,
            Err(_) => {}
        }
    }
    Err(error)
}

#[cfg(test)]
mod tests;
