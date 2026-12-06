//! Typing a bracketed paste into a pane through herdr's `pane send-text`: the
//! text split into chunks that each fit one command-line argument.

use crate::paste::{BRACKET_END, BRACKET_START, MARKERS_LEN};

/// The most bytes one chunk of a paste typed by `pane send-text` carries, markers included:
/// one command-line argument, under the Windows command line (32,767 UTF-16 units) even
/// when every char is quoted.
pub const PASTE_CHUNK_MAX: usize = 12 * 1024;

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
    use crate::paste::bracketed;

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
