//! An xterm-compatible keystroke encoder. Keitora has no Rust one (xterm.js
//! encodes keys in the webview), so this crate brings its own.
//!
//! [`KeyInput`] mirrors GPUI's `Keystroke` (`key` is the key's name, `key_char`
//! the text it would type) without depending on GPUI.

/// One keystroke.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyInput {
    /// The key's name, as GPUI spells it: `a`, `enter`, `up`, `f5`, `pageup`, …
    pub key: String,
    /// The text the key types with the current modifiers, when it types any.
    pub key_char: Option<String>,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl KeyInput {
    /// A key with no modifiers.
    pub fn new(key: &str) -> Self {
        Self {
            key: key.to_string(),
            ..Self::default()
        }
    }

    /// A key that types `ch`.
    pub fn char(ch: char) -> Self {
        Self {
            key: ch.to_lowercase().to_string(),
            key_char: Some(ch.to_string()),
            shift: ch.is_uppercase(),
            ..Self::default()
        }
    }

    pub fn ctrl(mut self) -> Self {
        self.ctrl = true;
        self
    }

    pub fn alt(mut self) -> Self {
        self.alt = true;
        self
    }

    pub fn shift(mut self) -> Self {
        self.shift = true;
        self
    }

    /// xterm's modifier parameter: 1 + shift + 2·alt + 4·ctrl.
    fn modifier_param(&self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.ctrl)
    }
}

const ESC: u8 = 0x1b;

/// `ESC` before `bytes` when `alt` is held.
fn alt_prefixed(alt: bool, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 1);
    if alt {
        out.push(ESC);
    }
    out.extend_from_slice(bytes);
    out
}

/// A cursor-style key (`final` is `A`–`D`, `H` or `F`): CSI normally, SS3 in
/// application-cursor mode, `ESC[1;<m><final>` with modifiers.
fn cursor_key(k: &KeyInput, final_byte: u8, app_cursor: bool) -> Vec<u8> {
    let m = k.modifier_param();
    if m > 1 {
        format!("\x1b[1;{m}{}", final_byte as char).into_bytes()
    } else if app_cursor {
        vec![ESC, b'O', final_byte]
    } else {
        vec![ESC, b'[', final_byte]
    }
}

/// A `CSI <n> ~` key, with `;<m>` when modified.
fn tilde_key(k: &KeyInput, n: u8) -> Vec<u8> {
    let m = k.modifier_param();
    if m > 1 {
        format!("\x1b[{n};{m}~").into_bytes()
    } else {
        format!("\x1b[{n}~").into_bytes()
    }
}

/// F1–F4: SS3 `P`–`S`, or `ESC[1;<m><P–S>` when modified.
fn ss3_function_key(k: &KeyInput, final_byte: u8) -> Vec<u8> {
    let m = k.modifier_param();
    if m > 1 {
        format!("\x1b[1;{m}{}", final_byte as char).into_bytes()
    } else {
        vec![ESC, b'O', final_byte]
    }
}

/// The bytes a keystroke sends to the terminal, or `None` when the key sends
/// nothing (a bare modifier, an unknown key, a Ctrl chord with no control
/// code) and the app may treat it as a shortcut instead.
pub fn encode(k: &KeyInput, app_cursor: bool) -> Option<Vec<u8>> {
    let named = match k.key.as_str() {
        "enter" => Some(alt_prefixed(k.alt, b"\r")),
        "backspace" => Some(alt_prefixed(k.alt, if k.ctrl { b"\x08" } else { b"\x7f" })),
        "tab" if k.shift => Some(alt_prefixed(k.alt, b"\x1b[Z")),
        "tab" => Some(alt_prefixed(k.alt, b"\t")),
        "escape" => Some(alt_prefixed(k.alt, b"\x1b")),
        "space" if k.ctrl => Some(alt_prefixed(k.alt, b"\x00")),
        "space" => Some(alt_prefixed(k.alt, b" ")),
        "up" => Some(cursor_key(k, b'A', app_cursor)),
        "down" => Some(cursor_key(k, b'B', app_cursor)),
        "right" => Some(cursor_key(k, b'C', app_cursor)),
        "left" => Some(cursor_key(k, b'D', app_cursor)),
        "home" => Some(cursor_key(k, b'H', app_cursor)),
        "end" => Some(cursor_key(k, b'F', app_cursor)),
        "insert" => Some(tilde_key(k, 2)),
        "delete" => Some(tilde_key(k, 3)),
        "pageup" => Some(tilde_key(k, 5)),
        "pagedown" => Some(tilde_key(k, 6)),
        "f1" => Some(ss3_function_key(k, b'P')),
        "f2" => Some(ss3_function_key(k, b'Q')),
        "f3" => Some(ss3_function_key(k, b'R')),
        "f4" => Some(ss3_function_key(k, b'S')),
        "f5" => Some(tilde_key(k, 15)),
        "f6" => Some(tilde_key(k, 17)),
        "f7" => Some(tilde_key(k, 18)),
        "f8" => Some(tilde_key(k, 19)),
        "f9" => Some(tilde_key(k, 20)),
        "f10" => Some(tilde_key(k, 21)),
        "f11" => Some(tilde_key(k, 23)),
        "f12" => Some(tilde_key(k, 24)),
        _ => None,
    };
    if named.is_some() {
        return named;
    }

    let mut chars = k.key.chars();
    let single = match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    };

    if k.ctrl {
        let code = match single? {
            c if c.is_ascii_alphabetic() => c.to_ascii_lowercase() as u8 & 0x1f,
            // xterm's control chords for the non-letters: NUL from @, 2 and
            // space; RS from ^ and 6; US from _, - and /; DEL from ?.
            '@' | '2' | ' ' => 0x00,
            '[' => 0x1b,
            '\\' => 0x1c,
            ']' => 0x1d,
            '^' | '6' => 0x1e,
            '_' | '-' | '/' => 0x1f,
            '?' => 0x7f,
            _ => return None,
        };
        return Some(alt_prefixed(k.alt, &[code]));
    }

    let text = match (&k.key_char, single) {
        (Some(t), _) if !t.is_empty() => t.clone(),
        (_, Some(c)) if k.shift => c.to_uppercase().collect(),
        (_, Some(c)) => c.to_string(),
        _ => return None,
    };
    if text.chars().any(char::is_control) {
        return None;
    }
    Some(alt_prefixed(k.alt, text.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(k: KeyInput) -> Vec<u8> {
        encode(&k, false).unwrap_or_else(|| panic!("{k:?} sent nothing"))
    }

    fn enc_app(k: KeyInput) -> Vec<u8> {
        encode(&k, true).unwrap()
    }

    #[test]
    fn printable_text() {
        assert_eq!(enc(KeyInput::char('a')), b"a");
        assert_eq!(enc(KeyInput::char('A')), b"A");
        assert_eq!(enc(KeyInput::char('7')), b"7");
        assert_eq!(enc(KeyInput::char('é')), "é".as_bytes());
        // No key_char: the key name, uppercased with Shift.
        assert_eq!(enc(KeyInput::new("q").shift()), b"Q");
        assert_eq!(enc(KeyInput::new("/")), b"/");
    }

    #[test]
    fn editing_keys() {
        assert_eq!(enc(KeyInput::new("enter")), b"\r");
        assert_eq!(enc(KeyInput::new("backspace")), b"\x7f");
        assert_eq!(enc(KeyInput::new("backspace").ctrl()), b"\x08");
        assert_eq!(enc(KeyInput::new("tab")), b"\t");
        assert_eq!(enc(KeyInput::new("tab").shift()), b"\x1b[Z");
        assert_eq!(enc(KeyInput::new("escape")), b"\x1b");
        assert_eq!(enc(KeyInput::new("space")), b" ");
        assert_eq!(enc(KeyInput::new("space").ctrl()), b"\x00");
    }

    #[test]
    fn ctrl_letters_and_brackets() {
        assert_eq!(enc(KeyInput::new("a").ctrl()), [0x01]);
        assert_eq!(enc(KeyInput::new("c").ctrl()), [0x03]);
        assert_eq!(enc(KeyInput::new("z").ctrl()), [0x1a]);
        assert_eq!(enc(KeyInput::new("c").ctrl().shift()), [0x03]);
        assert_eq!(enc(KeyInput::new("[").ctrl()), [0x1b]);
        assert_eq!(enc(KeyInput::new("\\").ctrl()), [0x1c]);
        assert_eq!(enc(KeyInput::new("]").ctrl()), [0x1d]);
        assert_eq!(encode(&KeyInput::new("1").ctrl(), false), None);
    }

    #[test]
    fn ctrl_punctuation_follows_xterm() {
        for (key, code) in [
            ("@", 0x00),
            ("2", 0x00),
            (" ", 0x00),
            ("^", 0x1e),
            ("6", 0x1e),
            ("_", 0x1f),
            ("-", 0x1f),
            ("/", 0x1f),
            ("?", 0x7f),
        ] {
            assert_eq!(enc(KeyInput::new(key).ctrl()), [code], "ctrl+{key}");
        }
        assert_eq!(enc(KeyInput::new("space").ctrl()), [0x00]);
        assert_eq!(enc(KeyInput::new("-").ctrl().alt()), [0x1b, 0x1f]);
        assert_eq!(
            encode(&KeyInput::new("tab").ctrl(), false),
            Some(b"\t".to_vec())
        );
    }

    #[test]
    fn alt_is_an_esc_prefix() {
        assert_eq!(enc(KeyInput::char('x').alt()), b"\x1bx");
        assert_eq!(enc(KeyInput::new("b").ctrl().alt()), b"\x1b\x02");
        assert_eq!(enc(KeyInput::new("enter").alt()), b"\x1b\r");
        assert_eq!(enc(KeyInput::new("backspace").alt()), b"\x1b\x7f");
    }

    #[test]
    fn arrows_follow_app_cursor_mode() {
        assert_eq!(enc(KeyInput::new("up")), b"\x1b[A");
        assert_eq!(enc(KeyInput::new("down")), b"\x1b[B");
        assert_eq!(enc(KeyInput::new("right")), b"\x1b[C");
        assert_eq!(enc(KeyInput::new("left")), b"\x1b[D");
        assert_eq!(enc(KeyInput::new("home")), b"\x1b[H");
        assert_eq!(enc(KeyInput::new("end")), b"\x1b[F");
        assert_eq!(enc_app(KeyInput::new("up")), b"\x1bOA");
        assert_eq!(enc_app(KeyInput::new("left")), b"\x1bOD");
        assert_eq!(enc_app(KeyInput::new("home")), b"\x1bOH");
    }

    #[test]
    fn modified_cursor_keys_use_xterm_parameters() {
        assert_eq!(enc(KeyInput::new("up").ctrl()), b"\x1b[1;5A");
        assert_eq!(enc_app(KeyInput::new("up").ctrl()), b"\x1b[1;5A");
        assert_eq!(enc(KeyInput::new("right").shift()), b"\x1b[1;2C");
        assert_eq!(enc(KeyInput::new("left").alt()), b"\x1b[1;3D");
        assert_eq!(enc(KeyInput::new("down").ctrl().shift()), b"\x1b[1;6B");
        assert_eq!(enc(KeyInput::new("end").ctrl().alt().shift()), b"\x1b[1;8F");
    }

    #[test]
    fn tilde_keys() {
        assert_eq!(enc(KeyInput::new("insert")), b"\x1b[2~");
        assert_eq!(enc(KeyInput::new("delete")), b"\x1b[3~");
        assert_eq!(enc(KeyInput::new("pageup")), b"\x1b[5~");
        assert_eq!(enc(KeyInput::new("pagedown")), b"\x1b[6~");
        assert_eq!(enc(KeyInput::new("delete").ctrl()), b"\x1b[3;5~");
        assert_eq!(enc(KeyInput::new("pageup").shift()), b"\x1b[5;2~");
    }

    #[test]
    fn function_keys() {
        let want: [(&str, &[u8]); 12] = [
            ("f1", b"\x1bOP"),
            ("f2", b"\x1bOQ"),
            ("f3", b"\x1bOR"),
            ("f4", b"\x1bOS"),
            ("f5", b"\x1b[15~"),
            ("f6", b"\x1b[17~"),
            ("f7", b"\x1b[18~"),
            ("f8", b"\x1b[19~"),
            ("f9", b"\x1b[20~"),
            ("f10", b"\x1b[21~"),
            ("f11", b"\x1b[23~"),
            ("f12", b"\x1b[24~"),
        ];
        for (key, bytes) in want {
            assert_eq!(enc(KeyInput::new(key)), bytes, "{key}");
        }
        assert_eq!(enc(KeyInput::new("f1").shift()), b"\x1b[1;2P");
        assert_eq!(enc(KeyInput::new("f5").ctrl()), b"\x1b[15;5~");
    }

    #[test]
    fn unknown_and_bare_modifiers_send_nothing() {
        assert_eq!(encode(&KeyInput::new("shift"), false), None);
        assert_eq!(encode(&KeyInput::new("control"), false), None);
        assert_eq!(encode(&KeyInput::new("f13"), false), None);
        assert_eq!(encode(&KeyInput::new(""), false), None);
    }
}
