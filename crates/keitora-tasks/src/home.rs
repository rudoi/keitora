//! `~/.keitora/` root resolution shared by the app's on-disk state (logs, the herdr
//! home, the global status store) and the CLI.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Environment override for the Keitora file root (test isolation). When unset, blank
/// or relative the root is `<home>/.keitora`.
pub const KEITORA_HOME_ENV: &str = "KEITORA_HOME";

/// The Keitora file root directory: `$KEITORA_HOME` if it is a usable override (see
/// [`usable_override`]), else `<home>/.keitora`.
///
/// `<home>` is `$HOME` on unix and `%USERPROFILE%` on Windows — a GUI process
/// launched from Explorer/the Start menu/the installer inherits no `HOME`, so
/// relying on it there would silently resolve the root to `/tmp`.
///
/// A guarded test build refuses this unless `$KEITORA_HOME` points into the temp
/// dir (see [`crate::live_guard`]).
pub fn keitora_home() -> PathBuf {
    let over = env_override(KEITORA_HOME_ENV);
    let home = keitora_home_from(over.clone(), os_home());
    crate::live_guard::enforce(KEITORA_HOME_ENV, over.as_deref().map(Path::new), &home);
    home
}

/// [`keitora_home`] from its inputs: the `$KEITORA_HOME` value and the OS user home
/// (with the temp dir standing in when there is none).
fn keitora_home_from(over: Option<OsString>, home: Option<PathBuf>) -> PathBuf {
    match usable_override(over) {
        Some(over) => PathBuf::from(over),
        None => home.unwrap_or_else(fallback_home).join(".keitora"),
    }
}

/// The value of the override env var `var` if it is usable (see [`usable_override`]).
/// Says once per variable when a set value is ignored, so the fallback to the default
/// path is never silent: in the log when a logger is installed, else on stderr (the CLI
/// installs none). The app resolves its log folder through here before its logger is
/// up, so the stderr note does not spend the log warning; that one comes on the first
/// resolution after.
pub(crate) fn env_override(var: &'static str) -> Option<OsString> {
    let raw = std::env::var_os(var)?;
    let Some(why) = unusable_reason(&raw) else {
        return Some(raw);
    };
    let logged = log::log_enabled!(log::Level::Warn);
    if first_warning(var, logged) {
        let note = format!("{var} is {why} ({raw:?}); using the default path");
        if logged {
            log::warn!("{note}");
        } else {
            eprintln!("keitora: {note}");
        }
    }
    None
}

/// True the first time it is asked about `var` on this channel (the log, or stderr) in
/// this process.
fn first_warning(var: &'static str, logged: bool) -> bool {
    static WARNED: std::sync::Mutex<Vec<(&str, bool)>> = std::sync::Mutex::new(Vec::new());
    let mut warned = WARNED.lock().unwrap_or_else(|e| e.into_inner());
    if warned.contains(&(var, logged)) {
        return false;
    }
    warned.push((var, logged));
    true
}

/// `value` if it can move a per-user path: `None` when it is blank (as with
/// `XDG_CONFIG_HOME`) or not an absolute path (an unexpanded `~/…`, a bare folder
/// name), which would put the state under whatever the current directory is. Any
/// other value is kept verbatim, spaces and all.
pub fn usable_override(value: Option<OsString>) -> Option<OsString> {
    value.filter(|v| unusable_reason(v).is_none())
}

/// Why `value` is not a usable override, if it is not.
fn unusable_reason(value: &OsStr) -> Option<&'static str> {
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

/// The user's home as Keitora's root sees it: `%USERPROFILE%` on Windows, `$HOME` on
/// unix.
pub(crate) fn os_home() -> Option<PathBuf> {
    #[cfg(windows)]
    let var = "USERPROFILE";
    #[cfg(unix)]
    let var = "HOME";
    std::env::var_os(var).map(PathBuf::from)
}

fn fallback_home() -> PathBuf {
    #[cfg(windows)]
    return std::env::temp_dir();
    #[cfg(unix)]
    return PathBuf::from("/tmp");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_env::EnvOverride;

    /// An absolute path on this host.
    fn abs(rel: &str) -> PathBuf {
        std::env::temp_dir().join(rel)
    }

    #[test]
    fn keitora_home_honors_override() {
        let mut env = EnvOverride::lock();
        let dir = env.temp_dir_for(KEITORA_HOME_ENV);
        assert_eq!(keitora_home(), dir);
    }

    #[test]
    fn the_override_wins_over_the_user_home() {
        assert_eq!(
            keitora_home_from(
                Some(abs("override").into()),
                Some(PathBuf::from("/home/me"))
            ),
            abs("override")
        );
    }

    #[test]
    fn keitora_home_defaults_under_the_user_home() {
        assert_eq!(
            keitora_home_from(None, Some(PathBuf::from("/home/me"))),
            PathBuf::from("/home/me").join(".keitora")
        );
    }

    #[test]
    fn a_blank_override_falls_back_to_the_user_home() {
        for blank in ["", " ", "\t \n"] {
            assert_eq!(
                keitora_home_from(Some(blank.into()), Some(PathBuf::from("/home/me"))),
                PathBuf::from("/home/me").join(".keitora"),
                "{blank:?}"
            );
        }
    }

    #[test]
    fn a_relative_override_falls_back_to_the_user_home() {
        for rel in ["keitora-home", "~/.keitora-dev", ".", "./x", "../x"] {
            assert_eq!(
                keitora_home_from(Some(rel.into()), Some(PathBuf::from("/home/me"))),
                PathBuf::from("/home/me").join(".keitora"),
                "{rel:?}"
            );
        }
    }

    #[test]
    fn an_unusable_override_is_warned_about_once_per_variable() {
        assert!(first_warning("KEITORA_TEST_WARN_A", false));
        assert!(!first_warning("KEITORA_TEST_WARN_A", false));
        assert!(first_warning("KEITORA_TEST_WARN_B", false));
        // A stderr note does not spend the log warning.
        assert!(first_warning("KEITORA_TEST_WARN_A", true));
        assert!(!first_warning("KEITORA_TEST_WARN_A", true));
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

    #[test]
    fn an_override_with_spaces_is_used_verbatim() {
        let spaced = abs(" my home ");
        assert_eq!(
            keitora_home_from(Some(spaced.clone().into()), Some(PathBuf::from("/home/me"))),
            spaced
        );
    }

    #[test]
    fn a_missing_user_home_falls_back_to_a_scratch_dir() {
        assert_eq!(
            keitora_home_from(None, None),
            fallback_home().join(".keitora")
        );
    }
}
