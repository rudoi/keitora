//! Bracketed-paste rules, ported from Keitora's earlier herdr backend.
//!
//! herdr treats an input message as a paste only when it is exactly one complete
//! `ESC[200~ … ESC[201~` block, then re-wraps it per the pane's real
//! bracketed-paste mode. So the sender strips any markers inside the text (an
//! embedded end marker would end the block early and let the rest run as
//! keystrokes) and wraps the result in exactly one block. A paste over herdr's
//! per-message limit is refused, never truncated.

use std::borrow::Cow;

/// Bracketed-paste start marker.
pub const BRACKET_START: &str = "\x1b[200~";
/// Bracketed-paste end marker.
pub const BRACKET_END: &str = "\x1b[201~";

const MARKERS_LEN: usize = BRACKET_START.len() + BRACKET_END.len();

/// The largest block (payload plus both markers, in bytes) sent as one paste:
/// herdr's 1 MiB per-message input limit, enforced as `len > limit`, so a block
/// of exactly this size is accepted.
pub const PASTE_LIMIT: usize = 1024 * 1024;

/// A paste refused for size: `len` bytes once bracketed, over [`PASTE_LIMIT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PasteTooLarge {
    pub len: usize,
}

impl std::fmt::Display for PasteTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The backend's wording, which `terminal_paste::parse_paste_refusal` reads.
        write!(f, "PasteTooLarge: {} > {PASTE_LIMIT}", self.len)
    }
}

impl std::error::Error for PasteTooLarge {}

/// `text` with every bracketed-paste marker and NUL removed, including markers
/// spliced together by a deletion (`ESC[20` + `ESC[200~` + `0~`), in one linear
/// pass: each char is appended and a marker the output then ends with is cut.
/// Text with no NUL and no ESC is borrowed as is.
pub fn sanitize(text: &str) -> Cow<'_, str> {
    if !text.bytes().any(|b| b == 0 || b == 0x1b) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\0' => {}
            '~' => {
                out.push(c);
                if out.ends_with(BRACKET_START) || out.ends_with(BRACKET_END) {
                    out.truncate(out.len() - BRACKET_START.len());
                }
            }
            _ => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// The length in bytes of `payload` once [`bracketed`].
pub fn bracketed_len(payload: &str) -> usize {
    payload.len() + MARKERS_LEN
}

/// `payload` wrapped in one bracketed-paste block.
pub fn bracketed(payload: &str) -> String {
    let mut block = String::with_capacity(bracketed_len(payload));
    block.push_str(BRACKET_START);
    block.push_str(payload);
    block.push_str(BRACKET_END);
    block
}

/// The block to send for a paste of `text`: sanitized, wrapped once, and refused
/// when over [`PASTE_LIMIT`].
pub fn paste_block(text: &str) -> Result<String, PasteTooLarge> {
    let clean = sanitize(text);
    let len = bracketed_len(&clean);
    if len > PASTE_LIMIT {
        return Err(PasteTooLarge { len });
    }
    Ok(bracketed(&clean))
}

/// The input for a paste of `text` into a terminal whose bracketed-paste mode
/// is `bracketed`: sanitized (no markers, no NUL) and wrapped in one block only
/// while the mode is on. The byte stream writes input to the PTY verbatim, so
/// the pane composes this itself. Refused when the bracketed length is over
/// [`PASTE_LIMIT`], with the mode on or off, so the cap never depends on it.
pub fn paste_input(text: &str, bracketed_mode: bool) -> Result<String, PasteTooLarge> {
    let clean = sanitize(text);
    let len = bracketed_len(&clean);
    if len > PASTE_LIMIT {
        return Err(PasteTooLarge { len });
    }
    Ok(if bracketed_mode {
        bracketed(&clean)
    } else {
        clean.into_owned()
    })
}

/// The most bytes one chunk of a paste typed by `pane send-text` carries, markers included:
/// one command-line argument, under the Windows command line (32,767 UTF-16 units) even
/// when every char is quoted.
pub const PASTE_CHUNK_MAX: usize = 12 * 1024;

/// How long Enter waits after a paste: the bundled herdr's own wait after a prompt's paste,
/// longer than a typed line's so the agent has taken the whole block.
pub const PASTE_SUBMIT_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

/// The most bytes a pasted text may carry (the drive CLI's own send cap).
pub const PASTE_TEXT_MAX: usize = 32 * 1024;

/// Why a text can't be pasted in chunks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChunkRefusal {
    Empty,
    /// Over [`PASTE_TEXT_MAX`] bytes.
    TooLong(usize),
    /// A control character other than `\n`.
    Control,
    /// A run of `-` longer than a chunk: no chunk may start with `-` (the CLI would read it
    /// as an option), so it can't be split.
    DashRun,
}

impl std::fmt::Display for ChunkRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChunkRefusal::Empty => write!(f, "nothing to paste"),
            ChunkRefusal::TooLong(len) => write!(
                f,
                "too long to paste ({len} bytes, max {} KiB)",
                PASTE_TEXT_MAX / 1024
            ),
            ChunkRefusal::Control => write!(f, "a paste can't carry control characters"),
            ChunkRefusal::DashRun => write!(f, "a run of dashes too long to paste"),
        }
    }
}

impl std::error::Error for ChunkRefusal {}

/// `text` as one bracketed paste split into `pane send-text` chunks, in order: each at most
/// [`PASTE_CHUNK_MAX`] bytes, split at char boundaries, the start marker opening the first
/// and the end marker closing the last (so a marker is never split), and no chunk starting
/// with `-`. The text may hold no control character but `\n`, and nothing is sanitised away:
/// what doesn't fit the rules is refused, never altered.
pub fn paste_chunks(text: &str) -> Result<Vec<String>, ChunkRefusal> {
    if text.is_empty() {
        return Err(ChunkRefusal::Empty);
    }
    if text.len() > PASTE_TEXT_MAX {
        return Err(ChunkRefusal::TooLong(text.len()));
    }
    if text.chars().any(|c| c != '\n' && c.is_control()) {
        return Err(ChunkRefusal::Control);
    }
    let floor = |mut i: usize| {
        while !text.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let bytes = text.as_bytes();
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let mut end = floor((start + PASTE_CHUNK_MAX - MARKERS_LEN).min(text.len()));
        if end < text.len() && bytes[end] == b'-' {
            // Back past that run of dashes and the char before it, so the next chunk opens
            // on that char.
            let mut run = end;
            while run > start && bytes[run - 1] == b'-' {
                run -= 1;
            }
            end = if run == start { start } else { floor(run - 1) };
            if end == start {
                return Err(ChunkRefusal::DashRun);
            }
        }
        let mut chunk = String::with_capacity(end - start + MARKERS_LEN);
        if start == 0 {
            chunk.push_str(BRACKET_START);
        }
        chunk.push_str(&text[start..end]);
        if end == text.len() {
            chunk.push_str(BRACKET_END);
        }
        chunks.push(chunk);
        start = end;
    }
    Ok(chunks)
}

/// Whether `s` is a chunk [`paste_chunks`] makes (or a lone end marker, which closes a paste
/// cut short): non-empty, at most [`PASTE_CHUNK_MAX`] bytes, not starting with `-`, and
/// between an optional opening start marker and an optional closing end marker, no control
/// character but `\n`.
pub fn is_paste_chunk(s: &str) -> bool {
    let inner = s.strip_prefix(BRACKET_START).unwrap_or(s);
    let inner = inner.strip_suffix(BRACKET_END).unwrap_or(inner);
    // A lone start marker would open a paste with nothing in it and never close it.
    s != BRACKET_START
        && !s.is_empty()
        && s.len() <= PASTE_CHUNK_MAX
        && !s.starts_with('-')
        && inner.chars().all(|c| c == '\n' || !c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    // A paste is bracketed only while the terminal asked for it, an embedded
    // end marker never survives, and the cap is the bracketed length either way.
    #[test]
    fn paste_input_brackets_only_in_bracketed_mode_and_caps_both_ways() {
        assert_eq!(paste_input("a[201~b", true).unwrap(), "[200~ab[201~");
        assert_eq!(paste_input("a[201~b ", false).unwrap(), "ab");
        let fits = "a".repeat(PASTE_LIMIT - BRACKET_START.len() - BRACKET_END.len());
        assert_eq!(paste_input(&fits, true).unwrap().len(), PASTE_LIMIT);
        assert_eq!(paste_input(&fits, false).unwrap(), fits);
        let over = format!("{fits}a");
        for mode in [true, false] {
            assert_eq!(
                paste_input(&over, mode),
                Err(PasteTooLarge {
                    len: PASTE_LIMIT + 1
                })
            );
        }
    }

    fn has_marker(s: &str) -> bool {
        s.contains(BRACKET_START) || s.contains(BRACKET_END)
    }

    /// Reference: delete markers until none is left.
    fn sanitize_by_repeat(text: &str) -> String {
        let mut out: String = text.chars().filter(|&c| c != '\0').collect();
        while has_marker(&out) {
            out = out.replace(BRACKET_START, "").replace(BRACKET_END, "");
        }
        out
    }

    #[test]
    fn sanitize_matches_repeated_deletion() {
        let cases = [
            "a\x1b[200~b\x1b[201~c\x1b[201~",
            "\x1b[20\x1b[200~0~",
            "x\x1b[20\x1b[20\x1b[201~1~1~y",
            "line1\rline2\r\tind\u{1F600} \x1b[A \x1b[20",
            "a\x1b[Ab",
            "a\0b\0",
            "a\x1b[2\x0000~b",
            "\x1b[200~\x1b[201~\0",
            "a\x1b[201~b\x1b[200~c\x1b[20\x1b[201~1~d",
            "\x1b[\x1b[200~200~~",
            "é\x1b[20\u{1F600}0~\x1b[2\x1b[201~01~",
        ];
        for text in cases {
            assert_eq!(sanitize(text), sanitize_by_repeat(text), "{text:?}");
        }
    }

    #[test]
    fn sanitize_matches_repeated_deletion_over_every_short_text() {
        let alphabet = ['\x1b', '[', '2', '0', '1', '~', '\0', 'a'];
        let mut level = vec![String::new()];
        let mut texts = Vec::new();
        for _ in 0..6 {
            level = level
                .iter()
                .flat_map(|t| alphabet.iter().map(move |&c| format!("{t}{c}")))
                .collect();
            texts.extend(level.iter().cloned());
        }
        for k in 1..4 {
            texts.push(format!(
                "{}\x1b[200~{}",
                "\x1b[20".repeat(k),
                "0~".repeat(k)
            ));
            texts.push(format!(
                "{}\x1b[201~{}",
                "\x1b[20".repeat(k),
                "1~".repeat(k)
            ));
        }
        for text in &texts {
            assert_eq!(sanitize(text), sanitize_by_repeat(text), "{text:?}");
        }
    }

    #[test]
    fn sanitize_is_linear_on_deeply_nested_splices() {
        let k = 50_000;
        let text = format!("x{}\x1b[200~{}y", "\x1b[20".repeat(k), "0~".repeat(k));
        assert_eq!(sanitize(&text), "xy");
    }

    #[test]
    fn sanitize_keeps_other_text_and_borrows_plain_text() {
        let text = "line1\rline2\r\tind\u{1F600} \x1b[A \x1b[20";
        assert_eq!(sanitize(text), text);
        assert!(matches!(sanitize("plain\r\ttext"), Cow::Borrowed(_)));
        assert!(matches!(sanitize("a\x1b[Ab"), Cow::Owned(_)));
    }

    #[test]
    fn sanitize_drops_nul_even_inside_a_marker() {
        assert_eq!(sanitize("a\0b\0"), "ab");
        assert_eq!(sanitize("a\x1b[2\x0000~b"), "ab");
    }

    #[test]
    fn bracketed_wraps_in_one_block() {
        assert_eq!(bracketed("p\rq"), "\x1b[200~p\rq\x1b[201~");
        assert_eq!(bracketed(""), "\x1b[200~\x1b[201~");
        assert_eq!(bracketed_len("é"), 14);
    }

    #[test]
    fn paste_block_sanitizes_then_wraps_once() {
        assert_eq!(paste_block("a\x1b[201~b").unwrap(), "\x1b[200~ab\x1b[201~");
    }

    #[test]
    fn paste_block_accepts_exactly_the_limit_and_refuses_one_more() {
        let at = "a".repeat(PASTE_LIMIT - MARKERS_LEN);
        assert_eq!(paste_block(&at).unwrap().len(), PASTE_LIMIT);
        let over = "a".repeat(PASTE_LIMIT - MARKERS_LEN + 1);
        assert_eq!(
            paste_block(&over),
            Err(PasteTooLarge {
                len: PASTE_LIMIT + 1
            })
        );
        // The limit applies after sanitizing: stripped markers do not count.
        let with_markers = format!("{at}{BRACKET_END}");
        assert!(paste_block(&with_markers).is_ok());
    }

    fn joined(chunks: &[String]) -> String {
        chunks.concat()
    }

    #[test]
    fn a_short_text_is_one_bracketed_chunk() {
        assert_eq!(
            paste_chunks("first\nsecond").unwrap(),
            vec![format!("{BRACKET_START}first\nsecond{BRACKET_END}")]
        );
        assert_eq!(
            paste_chunks("-x").unwrap(),
            vec![format!("{BRACKET_START}-x{BRACKET_END}")],
            "a leading dash is behind the start marker"
        );
    }

    #[test]
    fn a_long_text_splits_into_valid_chunks_that_join_to_one_block() {
        let text = "line of text é ✓\n".repeat(1500);
        assert!(text.len() > 2 * PASTE_CHUNK_MAX && text.len() <= PASTE_TEXT_MAX);
        let chunks = paste_chunks(&text).unwrap();
        assert!(chunks.len() >= 3, "{}", chunks.len());
        assert_eq!(joined(&chunks), bracketed(&text));
        for (i, c) in chunks.iter().enumerate() {
            assert!(c.len() <= PASTE_CHUNK_MAX, "chunk {i}: {}", c.len());
            assert!(is_paste_chunk(c), "chunk {i}");
            assert_eq!(c.starts_with(BRACKET_START), i == 0);
            assert_eq!(c.ends_with(BRACKET_END), i == chunks.len() - 1);
        }
    }

    #[test]
    fn no_chunk_after_the_first_starts_with_a_dash() {
        let budget = PASTE_CHUNK_MAX - BRACKET_START.len() - BRACKET_END.len();
        // A dash run straddling the first boundary.
        let text = format!("{}{}tail", "a".repeat(budget - 3), "-".repeat(10));
        let chunks = paste_chunks(&text).unwrap();
        assert_eq!(joined(&chunks), bracketed(&text));
        assert!(chunks.iter().all(|c| !c.starts_with('-')), "{chunks:?}");
        assert!(
            chunks[1].starts_with("a----------tail"),
            "{:?}",
            &chunks[1][..20]
        );
    }

    #[test]
    fn a_dash_run_longer_than_a_chunk_is_refused() {
        let text = format!("a{}", "-".repeat(PASTE_CHUNK_MAX + 1));
        assert_eq!(paste_chunks(&text), Err(ChunkRefusal::DashRun));
    }

    #[test]
    fn bad_texts_are_refused_and_never_altered() {
        assert_eq!(paste_chunks(""), Err(ChunkRefusal::Empty));
        assert_eq!(paste_chunks("a\x1b[201~b"), Err(ChunkRefusal::Control));
        assert_eq!(paste_chunks("a\rb"), Err(ChunkRefusal::Control));
        assert_eq!(paste_chunks("a\0b"), Err(ChunkRefusal::Control));
        assert_eq!(paste_chunks("a\tb"), Err(ChunkRefusal::Control));
        let over = "a".repeat(PASTE_TEXT_MAX + 1);
        assert_eq!(
            paste_chunks(&over),
            Err(ChunkRefusal::TooLong(PASTE_TEXT_MAX + 1))
        );
    }

    #[test]
    fn a_chunk_is_markers_at_its_ends_and_plain_text_between() {
        for ok in [
            format!("{BRACKET_START}a\nb{BRACKET_END}"),
            format!("{BRACKET_START}-a"),
            "middle text\n".to_string(),
            format!("end{BRACKET_END}"),
            BRACKET_END.to_string(),
        ] {
            assert!(is_paste_chunk(&ok), "{ok:?}");
        }
        for bad in [
            String::new(),
            "-x".to_string(),
            "a\x1bb".to_string(),
            format!("a{BRACKET_START}b"),
            format!("{BRACKET_END}a"),
            "a\x03".to_string(),
            "a\r".to_string(),
            "a".repeat(PASTE_CHUNK_MAX + 1),
            BRACKET_START.to_string(),
        ] {
            assert!(!is_paste_chunk(&bad), "{bad:?}");
        }
    }
}
