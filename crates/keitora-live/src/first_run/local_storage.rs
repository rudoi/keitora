//! The desktop app's UI preferences, read from its webview's localStorage: WebView2's
//! LevelDB folder on Windows, WKWebView's SQLite files on macOS. Only the app's own origins
//! and only the keys in [`KEYS`] are read; nothing is ever written to either store.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::leveldb;

/// The localStorage keys the GPUI app has a setting for (`src/lib/*.ts`, `src/components/*.tsx`).
pub const KEYS: &[&str] = &[
    "keitora.theme",
    "keitora:termFontSize",
    "keitora.board.showDone",
    "keitora:inspectorCollapsed",
    "keitora:diffSbs",
    "keitora:diffHideWs",
    "keitora:railExpanded",
];

/// The desktop app's origins: WebView2's (Windows, http or https) and WKWebView's custom
/// scheme (macOS).
pub const ORIGINS: &[&str] = &[
    "http://tauri.localhost",
    "https://tauri.localhost",
    "tauri://localhost",
];

/// The webview's localStorage folder under a local app data folder, for the app id
/// `app_id` (WebView2's default user-data folder, which the desktop app never moves).
pub fn webview2_dir(local_app_data: &Path, app_id: &str) -> PathBuf {
    local_app_data
        .join(app_id)
        .join("EBWebView")
        .join("Default")
        .join("Local Storage")
        .join("leveldb")
}

/// WKWebView's website data folder under a user home, for the bundle id `app_id`.
pub fn webkit_dir(user_home: &Path, app_id: &str) -> PathBuf {
    user_home
        .join("Library")
        .join("WebKit")
        .join(app_id)
        .join("WebsiteData")
}

/// What was read: each known key's string value, and a note per file that was skipped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TauriPrefs {
    pub values: BTreeMap<String, String>,
    pub skipped: Vec<String>,
}

/// A Chromium localStorage string: a format byte (1: Latin-1, 0: UTF-16LE), then the bytes.
fn chromium_string(b: &[u8]) -> Option<String> {
    let (&format, rest) = b.split_first()?;
    match format {
        1 => Some(rest.iter().map(|&c| char::from(c)).collect()),
        0 => utf16le(rest),
        _ => None,
    }
}

/// UTF-16LE bytes as a string; `None` when they aren't.
pub(crate) fn utf16le(b: &[u8]) -> Option<String> {
    if !b.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = b
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16(&units).ok()
}

/// A Chromium localStorage data key, `_<origin>\0<string>`, as its origin and key.
fn chromium_key(raw: &[u8]) -> Option<(String, String)> {
    let rest = raw.strip_prefix(b"_")?;
    let sep = rest.iter().position(|&b| b == 0)?;
    let origin = std::str::from_utf8(&rest[..sep]).ok()?.to_string();
    Some((origin, chromium_string(&rest[sep + 1..])?))
}

/// The known keys of the desktop app's origins in WebView2's LevelDB folder `dir`.
pub fn read_webview2(dir: &Path) -> Result<TauriPrefs, String> {
    let read = leveldb::read_dir(dir)?;
    let mut out = TauriPrefs {
        skipped: read.skipped.clone(),
        ..TauriPrefs::default()
    };
    // Newest sequence first, so one origin's newer write wins over another's.
    let mut live: Vec<_> = read
        .records
        .iter()
        .filter_map(|(k, r)| Some((r.seq, k, r.value.as_ref()?)))
        .collect();
    live.sort_by_key(|(seq, _, _)| std::cmp::Reverse(*seq));
    for (_, k, v) in live {
        let Some((origin, key)) = chromium_key(k) else {
            continue;
        };
        if !ORIGINS.contains(&origin.as_str()) || !KEYS.contains(&key.as_str()) {
            continue;
        }
        if let Some(value) = chromium_string(v) {
            out.values.entry(key).or_insert(value);
        }
    }
    Ok(out)
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) mod fixture {
    /// A Chromium localStorage key for `origin`, its string in Latin-1.
    pub(crate) fn key(origin: &str, key: &str) -> Vec<u8> {
        let mut k = format!("_{origin}").into_bytes();
        k.push(0);
        k.push(1);
        k.extend_from_slice(key.as_bytes());
        k
    }

    /// A Chromium localStorage value, in UTF-16LE (`wide`) or Latin-1.
    pub(crate) fn value(v: &str, wide: bool) -> Vec<u8> {
        if wide {
            let mut b = vec![0];
            b.extend(v.encode_utf16().flat_map(u16::to_le_bytes));
            b
        } else {
            let mut b = vec![1];
            b.extend_from_slice(v.as_bytes());
            b
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::leveldb::fixture::{batch_bytes, log, table};
    use super::fixture::*;
    use super::*;

    #[test]
    fn the_app_s_keys_are_read_from_its_origin_only() {
        let tmp = tempfile::TempDir::new().unwrap();
        let app = "http://tauri.localhost";
        let (theme, font, other) = (
            key(app, "keitora.theme"),
            key(app, "keitora:termFontSize"),
            key("https://example.com", "keitora.theme"),
        );
        let unknown = key(app, "keitora:debug-wheel");
        let (dark, sixteen, light, one) = (
            value("dark", true),
            value("16", false),
            value("light", false),
            value("1", false),
        );
        std::fs::write(
            tmp.path().join("000004.ldb"),
            table(&[(&theme, 3, Some(&value("nord", false)))], true),
        )
        .unwrap();
        std::fs::write(
            tmp.path().join("000005.log"),
            log(&[batch_bytes(
                10,
                &[
                    (&theme, Some(&dark)),
                    (&font, Some(&sixteen)),
                    (&other, Some(&light)),
                    (&unknown, Some(&one)),
                    (b"META:http://tauri.localhost", Some(b"x")),
                    (b"VERSION", Some(b"1")),
                ],
            )]),
        )
        .unwrap();
        let prefs = read_webview2(tmp.path()).unwrap();
        assert_eq!(
            prefs.values,
            BTreeMap::from([
                ("keitora.theme".to_string(), "dark".to_string()),
                ("keitora:termFontSize".to_string(), "16".to_string()),
            ])
        );
    }

    #[test]
    fn strings_decode_in_both_formats() {
        assert_eq!(chromium_string(&value("hé", true)).as_deref(), Some("hé"));
        assert_eq!(
            chromium_string(&value("abc", false)).as_deref(),
            Some("abc")
        );
        assert_eq!(chromium_string(&[0, 1]), None, "odd UTF-16");
        assert_eq!(chromium_string(&[7, b'a']), None, "unknown format");
        assert_eq!(chromium_string(&[]), None);
    }

    #[test]
    fn paths_follow_the_webviews_defaults() {
        let base = Path::new("/x");
        assert!(webview2_dir(base, "com.example.app")
            .ends_with("com.example.app/EBWebView/Default/Local Storage/leveldb"));
        assert!(webkit_dir(base, "com.example.app")
            .ends_with("Library/WebKit/com.example.app/WebsiteData"));
    }
}
