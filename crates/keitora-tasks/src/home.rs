//! The rules for an environment override of a per-user folder (`KEITORA_HOME`,
//! `KEITORA_CONFIG_HOME`), shared by the binaries that read them: which values count.

use std::ffi::{OsStr, OsString};
use std::path::Path;

/// Environment override for Keitora's home (test isolation). When unset, blank or
/// relative the home is `<profile>/.keitora`.
pub const KEITORA_HOME_ENV: &str = "KEITORA_HOME";

/// `value` if it can move a per-user path: `None` when it is blank (as with
/// `XDG_CONFIG_HOME`) or not an absolute path (an unexpanded `~/…`, a bare folder
/// name), which would put the state under whatever the current directory is. Any
/// other value is kept verbatim, spaces and all.
pub fn usable_override(value: Option<OsString>) -> Option<OsString> {
    value.filter(|v| unusable_reason(v).is_none())
}

/// Why `value` is not a usable override (`blank`, `not an absolute path`), if it is not.
pub fn unusable_reason(value: &OsStr) -> Option<&'static str> {
    if is_blank(value) {
        Some("blank")
    } else if !Path::new(value).is_absolute() {
        Some("not an absolute path")
    } else {
        None
    }
}

/// Empty or only whitespace: an environment value that counts as unset. A value that is
/// not valid Unicode is never blank.
pub fn is_blank(value: &OsStr) -> bool {
    value.to_str().is_some_and(|s| s.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// An absolute path on this host.
    fn abs(rel: &str) -> PathBuf {
        std::env::temp_dir().join(rel)
    }

    #[test]
    fn the_warning_names_why_the_override_was_ignored() {
        assert_eq!(unusable_reason(OsStr::new(" ")), Some("blank"));
        assert_eq!(
            unusable_reason(OsStr::new("~/x")),
            Some("not an absolute path")
        );
        assert_eq!(unusable_reason(abs("x").as_os_str()), None);
    }

    #[test]
    fn usable_override_drops_blank_and_relative_values() {
        assert_eq!(usable_override(None), None);
        assert_eq!(usable_override(Some("".into())), None);
        assert_eq!(usable_override(Some(" \t\r\n".into())), None);
        assert_eq!(usable_override(Some("rel/home".into())), None);
        assert_eq!(usable_override(Some("~/x".into())), None);
        let spaced = abs(" my home ");
        assert_eq!(
            usable_override(Some(spaced.clone().into())),
            Some(spaced.into())
        );
    }

    #[test]
    fn is_blank_is_empty_or_whitespace_only() {
        assert!(is_blank(OsStr::new("")));
        assert!(is_blank(OsStr::new(" \t")));
        assert!(!is_blank(OsStr::new(" a ")));
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_absolute_override_is_usable() {
        use std::os::unix::ffi::OsStringExt;
        let raw = OsString::from_vec(b"/x/\xff".to_vec());
        assert!(!is_blank(&raw));
        assert_eq!(usable_override(Some(raw.clone())), Some(raw));
    }

    #[cfg(windows)]
    #[test]
    fn a_non_utf16_absolute_override_is_usable() {
        use std::os::windows::ffi::OsStringExt;
        let mut wide: Vec<u16> = r"C:\x\".encode_utf16().collect();
        wide.push(0xd800);
        let raw = OsString::from_wide(&wide);
        assert!(!is_blank(&raw));
        assert_eq!(usable_override(Some(raw.clone())), Some(raw));
    }
}
