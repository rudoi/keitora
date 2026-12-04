//! Which terminal key-downs are clipboard chords on Windows, ported from the
//! earlier TypeScript `terminalClipboard`, plus the Ctrl+C decision the pane made
//! inline: copy when there is a selection, otherwise let it through as SIGINT.

/// A key-down's modifiers and key name, as the classifier reads them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChordInput {
    pub key: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// The Windows / Command key.
    pub meta: bool,
}

/// A clipboard chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardKeyAction {
    Paste,
    Copy,
}

/// Classify a key-down as a Windows terminal clipboard chord.
///
/// - paste: Ctrl+V or Ctrl+Shift+V
/// - copy: Ctrl+C (the caller copies only when there is a selection; with none
///   it falls through to SIGINT, see [`ctrl_c_outcome`])
///
/// `None` off Windows (Ctrl+V is verbatim insert on Unix, and macOS pastes with
/// Cmd+V), and when Alt (AltGr reports Ctrl+Alt) or Meta is held.
pub fn clipboard_action_for_key(e: &ChordInput, is_windows: bool) -> Option<ClipboardKeyAction> {
    if !is_windows || !e.ctrl || e.alt || e.meta {
        return None;
    }
    match e.key.to_lowercase().as_str() {
        "v" => Some(ClipboardKeyAction::Paste),
        "c" if !e.shift => Some(ClipboardKeyAction::Copy),
        _ => None,
    }
}

/// What the pane does with a key-down once its chord is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardKeyOutcome {
    /// Read the clipboard and paste it.
    Paste,
    /// Copy the selection (and clear it); nothing reaches the PTY.
    CopySelection,
    /// Not a clipboard action: encode and send the key (Ctrl+C sends ^C).
    SendKey,
}

/// The decision for a key-down: a paste chord pastes; Ctrl+C copies only when
/// there is a non-empty selection, otherwise it is sent as SIGINT; anything
/// else is a normal key.
pub fn ctrl_c_outcome(
    action: Option<ClipboardKeyAction>,
    has_selection: bool,
) -> ClipboardKeyOutcome {
    match action {
        Some(ClipboardKeyAction::Paste) => ClipboardKeyOutcome::Paste,
        Some(ClipboardKeyAction::Copy) if has_selection => ClipboardKeyOutcome::CopySelection,
        _ => ClipboardKeyOutcome::SendKey,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ClipboardKeyAction::*;

    fn ev(key: &str) -> ChordInput {
        ChordInput {
            key: key.into(),
            ..ChordInput::default()
        }
    }

    fn ctrl(key: &str) -> ChordInput {
        ChordInput {
            ctrl: true,
            ..ev(key)
        }
    }

    fn act(e: ChordInput) -> Option<ClipboardKeyAction> {
        clipboard_action_for_key(&e, true)
    }

    // ---- paste

    #[test]
    fn ctrl_v_pastes() {
        assert_eq!(act(ctrl("v")), Some(Paste));
    }

    #[test]
    fn ctrl_shift_v_pastes() {
        assert_eq!(
            act(ChordInput {
                shift: true,
                ..ctrl("v")
            }),
            Some(Paste)
        );
    }

    #[test]
    fn uppercase_v_pastes() {
        assert_eq!(act(ctrl("V")), Some(Paste));
    }

    // ---- copy

    #[test]
    fn ctrl_c_copies() {
        assert_eq!(act(ctrl("c")), Some(Copy));
    }

    #[test]
    fn uppercase_c_copies() {
        assert_eq!(act(ctrl("C")), Some(Copy));
    }

    #[test]
    fn ctrl_shift_c_is_not_copy() {
        assert_eq!(
            act(ChordInput {
                shift: true,
                ..ctrl("c")
            }),
            None
        );
    }

    // ---- platform gating

    #[test]
    fn off_windows_ctrl_v_is_nothing() {
        assert_eq!(clipboard_action_for_key(&ctrl("v"), false), None);
    }

    #[test]
    fn off_windows_ctrl_c_is_nothing() {
        assert_eq!(clipboard_action_for_key(&ctrl("c"), false), None);
    }

    // ---- modifier discipline

    #[test]
    fn ctrl_alt_v_altgr_is_nothing() {
        assert_eq!(
            act(ChordInput {
                alt: true,
                ..ctrl("v")
            }),
            None
        );
    }

    #[test]
    fn meta_v_is_nothing() {
        assert_eq!(
            act(ChordInput {
                meta: true,
                ..ev("v")
            }),
            None
        );
    }

    #[test]
    fn bare_v_is_nothing() {
        assert_eq!(act(ev("v")), None);
    }

    #[test]
    fn bare_c_is_nothing() {
        assert_eq!(act(ev("c")), None);
    }

    #[test]
    fn an_unrelated_chord_is_nothing() {
        assert_eq!(act(ctrl("a")), None);
    }

    // ---- new: the copy-or-SIGINT decision

    #[test]
    fn ctrl_c_copies_only_with_a_selection() {
        let c = act(ctrl("c"));
        assert_eq!(ctrl_c_outcome(c, true), ClipboardKeyOutcome::CopySelection);
        assert_eq!(ctrl_c_outcome(c, false), ClipboardKeyOutcome::SendKey);
    }

    #[test]
    fn paste_ignores_the_selection_and_other_keys_are_sent() {
        let v = act(ctrl("v"));
        assert_eq!(ctrl_c_outcome(v, true), ClipboardKeyOutcome::Paste);
        assert_eq!(ctrl_c_outcome(v, false), ClipboardKeyOutcome::Paste);
        assert_eq!(ctrl_c_outcome(None, true), ClipboardKeyOutcome::SendKey);
        // Ctrl+Shift+C is no chord, so it goes to the PTY even with a selection.
        let shifted = act(ChordInput {
            shift: true,
            ..ctrl("c")
        });
        assert_eq!(ctrl_c_outcome(shifted, true), ClipboardKeyOutcome::SendKey);
    }
}
