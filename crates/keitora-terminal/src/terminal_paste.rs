//! The terminal paste path, ported from the earlier TypeScript `terminalPaste`:
//! newline normalisation, the 1 MiB cap checked locally before sending, the
//! size refusal read back from an error. The banner wording is the app's.
//!
//! The bracketing itself lives in [`crate::paste`]: it strips embedded markers
//! and wraps the text in one block, so nothing here adds them.

use crate::paste::{PasteTooLarge, BRACKET_END, BRACKET_START, PASTE_LIMIT};

/// Newline normalisation for a paste, as xterm prepares one: `\r\n` and `\n`
/// become `\r` (what Enter sends). A lone `\r` is left alone.
pub fn prepare_paste_text(text: &str) -> String {
    text.replace("\r\n", "\r").replace('\n', "\r")
}

/// A paste refused for size: its measured size and the cap it exceeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PasteRefusal {
    pub bytes: u64,
    pub limit: u64,
}

impl From<PasteTooLarge> for PasteRefusal {
    fn from(e: PasteTooLarge) -> Self {
        Self {
            bytes: e.len as u64,
            limit: PASTE_LIMIT as u64,
        }
    }
}

/// The size refusal in an error message (`PasteTooLarge: <bytes> > <limit>`), or
/// `None` for any other error.
pub fn parse_paste_refusal(err: &str) -> Option<PasteRefusal> {
    let rest = &err[err.find("PasteTooLarge: ")? + "PasteTooLarge: ".len()..];
    let digits = |s: &str| -> Option<(u64, usize)> {
        let n = s.bytes().take_while(u8::is_ascii_digit).count();
        (n > 0).then(|| s[..n].parse().ok().map(|v| (v, n)))?
    };
    let (bytes, n) = digits(rest)?;
    let rest = rest[n..].strip_prefix(" > ")?;
    let (limit, _) = digits(rest)?;
    Some(PasteRefusal { bytes, limit })
}

/// The largest bracketed block (payload plus both markers, UTF-8 bytes) sent as
/// one paste.
pub const PASTE_BLOCK_LIMIT: usize = PASTE_LIMIT;
/// The bytes the two bracketed-paste markers add to a block.
pub const PASTE_MARKERS_LEN: usize = BRACKET_START.len() + BRACKET_END.len();
/// The largest payload that fits in one block.
pub const PASTE_PAYLOAD_LIMIT: usize = PASTE_BLOCK_LIMIT - PASTE_MARKERS_LEN;

/// The UTF-8 length of `text`. Rust strings are UTF-8 already, so this is
/// `len()`; kept for parity with the TS helper (which counted UTF-16 units).
pub fn utf8_length(text: &str) -> usize {
    text.len()
}

/// The size refusal a prepared paste would get, found without sending it, or
/// `None` when it may fit (or only the sender can tell). The sender refuses by
/// the size left after it strips embedded markers and NULs, so text holding an
/// ESC or NUL is left to it.
pub fn local_paste_refusal(text: &str) -> Option<PasteRefusal> {
    if text.len() <= PASTE_PAYLOAD_LIMIT {
        return None;
    }
    if text.contains('\x1b') || text.contains('\0') {
        return None;
    }
    let bytes = utf8_length(text) + PASTE_MARKERS_LEN;
    (bytes > PASTE_BLOCK_LIMIT).then_some(PasteRefusal {
        bytes: bytes as u64,
        limit: PASTE_BLOCK_LIMIT as u64,
    })
}

/// What a paste's delivery reports back.
pub trait PasteHooks {
    /// The sender took the paste.
    fn accepted(&mut self);
    /// The paste was refused for size; the view words the banner line.
    fn refused(&mut self, refusal: PasteRefusal);
}

/// Send a prepared, non-empty paste through `send`. One over the cap is
/// refused locally without sending it. `accepted` runs only once the sender
/// took the paste; a size refusal from either side reaches `refused`, and other
/// errors stay silent (as a keystroke's would).
pub fn deliver_paste(
    text: &str,
    send: impl FnOnce(&str) -> Result<(), String>,
    hooks: &mut dyn PasteHooks,
) {
    if let Some(local) = local_paste_refusal(text) {
        hooks.refused(local);
        return;
    }
    match send(text) {
        Ok(()) => hooks.accepted(),
        Err(err) => {
            if let Some(refusal) = parse_paste_refusal(&err) {
                hooks.refused(refusal);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    // ---- prepare_paste_text

    #[test]
    fn turns_crlf_and_lf_into_cr() {
        assert_eq!(prepare_paste_text("a\r\nb\nc"), "a\rb\rc");
    }

    #[test]
    fn leaves_a_lone_cr_alone() {
        assert_eq!(prepare_paste_text("a\rb"), "a\rb");
    }

    #[test]
    fn keeps_empty_text_empty() {
        assert_eq!(prepare_paste_text(""), "");
    }

    #[test]
    fn normalises_a_trailing_newline_and_blank_lines() {
        assert_eq!(prepare_paste_text("x\n"), "x\r");
        assert_eq!(prepare_paste_text("\r\n\r\n"), "\r\r");
    }

    #[test]
    fn adds_no_bracketed_paste_markers() {
        assert!(!prepare_paste_text("a\nb").contains("\x1b[200~"));
    }

    // ---- parse_paste_refusal

    #[test]
    fn parses_the_rejection_string() {
        assert_eq!(
            parse_paste_refusal("PasteTooLarge: 1048577 > 1048576"),
            Some(PasteRefusal {
                bytes: 1048577,
                limit: 1048576
            })
        );
    }

    #[test]
    fn parses_an_error_value() {
        // TS read `Error.message`; here any error's text, such as the paste
        // module's own refusal.
        let err = PasteTooLarge { len: 30000 };
        assert_eq!(
            parse_paste_refusal(&format!("send failed: {err}")),
            Some(PasteRefusal {
                bytes: 30000,
                limit: PASTE_LIMIT as u64
            })
        );
        assert_eq!(
            PasteRefusal::from(err),
            parse_paste_refusal(&err.to_string()).unwrap()
        );
    }

    #[test]
    fn returns_none_for_any_other_error() {
        assert_eq!(parse_paste_refusal("herdr is recovering"), None);
        assert_eq!(parse_paste_refusal("no live session"), None);
        assert_eq!(parse_paste_refusal(""), None);
        assert_eq!(parse_paste_refusal("PasteTooLarge: x > 1"), None);
    }

    // ---- utf8_length

    #[test]
    fn utf8_length_matches_the_encoded_length() {
        let lone = String::from_utf16_lossy(&[0xd800]);
        let pair = String::from_utf16_lossy(&[0xd800, 0xd800]);
        let low = String::from_utf16_lossy(&[0xdc00, u16::from(b'x')]);
        for t in [
            "",
            "abc",
            "é",
            "€",
            "😀",
            "a\u{e9}\u{20ac}\u{1F600}z",
            lone.as_str(),
            low.as_str(),
            pair.as_str(),
        ] {
            assert_eq!(utf8_length(t), t.len(), "{t:?}");
        }
        // A lone surrogate is U+FFFD, three bytes, as TextEncoder counts it.
        assert_eq!(utf8_length(&lone), 3);
        assert_eq!(utf8_length(&pair), 6);
    }

    // ---- local_paste_refusal

    #[test]
    fn passes_a_payload_of_exactly_the_limit() {
        assert_eq!(PASTE_PAYLOAD_LIMIT, PASTE_BLOCK_LIMIT - 12);
        assert_eq!(local_paste_refusal(&"a".repeat(PASTE_PAYLOAD_LIMIT)), None);
    }

    #[test]
    fn refuses_one_byte_over_measured_with_the_markers() {
        assert_eq!(
            local_paste_refusal(&"a".repeat(PASTE_PAYLOAD_LIMIT + 1)),
            Some(PasteRefusal {
                bytes: PASTE_BLOCK_LIMIT as u64 + 1,
                limit: PASTE_BLOCK_LIMIT as u64
            })
        );
        // The same verdict the sender reaches.
        assert!(crate::paste::paste_block(&"a".repeat(PASTE_PAYLOAD_LIMIT + 1)).is_err());
        assert!(crate::paste::paste_block(&"a".repeat(PASTE_PAYLOAD_LIMIT)).is_ok());
    }

    #[test]
    fn counts_utf8_bytes_not_chars() {
        let euros = "€".repeat(PASTE_PAYLOAD_LIMIT / 3 + 1);
        assert!(euros.chars().count() < PASTE_PAYLOAD_LIMIT);
        assert_eq!(
            local_paste_refusal(&euros).map(|r| r.bytes),
            Some(3 * euros.chars().count() as u64 + 12)
        );
    }

    #[test]
    fn leaves_text_with_an_esc_or_nul_to_the_sender() {
        let over = "a".repeat(PASTE_PAYLOAD_LIMIT + 1);
        assert_eq!(local_paste_refusal(&format!("{over}\x1b")), None);
        assert_eq!(local_paste_refusal(&format!("{over}\0")), None);
    }

    // ---- deliver_paste

    #[derive(Default)]
    struct Log(Rc<RefCell<Vec<String>>>);

    impl PasteHooks for Log {
        fn accepted(&mut self) {
            self.0.borrow_mut().push("accepted".into());
        }
        fn refused(&mut self, refusal: PasteRefusal) {
            self.0
                .borrow_mut()
                .push(format!("refused: {} > {}", refusal.bytes, refusal.limit));
        }
    }

    #[test]
    fn reports_acceptance_only_once_the_sender_took_the_paste() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut hooks = Log(log.clone());
        let seen = log.clone();
        deliver_paste(
            "p",
            |t| {
                // Nothing is reported while the send is still running.
                assert!(seen.borrow().is_empty());
                seen.borrow_mut().push(format!("sent {t}"));
                Ok(())
            },
            &mut hooks,
        );
        assert_eq!(*log.borrow(), vec!["sent p", "accepted"]);
    }

    #[test]
    fn a_sender_size_refusal_is_a_banner_not_an_acceptance() {
        let log = Rc::new(RefCell::new(Vec::new()));
        deliver_paste(
            "p",
            |_| Err("PasteTooLarge: 2000000 > 1048576".into()),
            &mut Log(log.clone()),
        );
        assert_eq!(*log.borrow(), vec!["refused: 2000000 > 1048576"]);
    }

    #[test]
    fn stays_silent_on_other_errors() {
        let log = Rc::new(RefCell::new(Vec::new()));
        deliver_paste("p", |_| Err("NoSuchSession".into()), &mut Log(log.clone()));
        assert!(log.borrow().is_empty());
    }

    #[test]
    fn refuses_an_oversized_paste_locally_without_sending_it() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut sent = false;
        deliver_paste(
            &"a".repeat(PASTE_PAYLOAD_LIMIT + 1),
            |_| {
                sent = true;
                Ok(())
            },
            &mut Log(log.clone()),
        );
        assert!(!sent);
        let want = format!("refused: {} > {PASTE_BLOCK_LIMIT}", PASTE_BLOCK_LIMIT + 1);
        assert_eq!(*log.borrow(), vec![want]);
    }

    #[test]
    fn a_refusal_reaches_the_hook_unformatted() {
        struct Seen(Option<PasteRefusal>);
        impl PasteHooks for Seen {
            fn accepted(&mut self) {
                panic!("a refused paste is never accepted");
            }
            fn refused(&mut self, refusal: PasteRefusal) {
                self.0 = Some(refusal);
            }
        }
        let mut seen = Seen(None);
        deliver_paste(
            "p",
            |_| Err("PasteTooLarge: 2000000 > 1048576".into()),
            &mut seen,
        );
        assert_eq!(
            seen.0,
            Some(PasteRefusal {
                bytes: 2000000,
                limit: 1048576
            })
        );
    }
}
