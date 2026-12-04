//! WKWebView's localStorage on macOS: SQLite files with an `ItemTable(key, value)`, values
//! in UTF-16LE (`*.localstorage` in older WebKit, `localstorage.sqlite3` under a per-origin
//! folder in newer). Each file is copied into a scratch folder and read there, so SQLite
//! never locks or checkpoints the webview's own file.

use std::path::{Path, PathBuf};

use super::local_storage::{utf16le, TauriPrefs, KEYS};

/// How deep under the website data folder a store may sit.
const MAX_DEPTH: usize = 6;

fn is_store(p: &Path) -> bool {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name == "localstorage.sqlite3" || name.ends_with(".localstorage")
}

/// Whether the store at `p` is the desktop app's origin (`tauri://localhost`): an older
/// store's file name says so (`tauri_localhost_0.localstorage`); a newer one's folder holds
/// an `origin` file naming it (a store whose folder has none is taken: the app has one
/// origin).
fn is_app_origin(p: &Path) -> bool {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name.ends_with(".localstorage") {
        return name.starts_with("tauri_");
    }
    // `<top>/<frame>/LocalStorage/localstorage.sqlite3`, the `origin` file in `<frame>`
    // (or `<top>`).
    let frame = p.parent().and_then(Path::parent);
    let candidates = [frame, frame.and_then(Path::parent)];
    match candidates
        .into_iter()
        .flatten()
        .find_map(|d| std::fs::read(d.join("origin")).ok())
    {
        Some(bytes) => bytes.windows(5).any(|w| w == b"tauri"),
        None => true,
    }
}

/// When the store at `p` last changed: its write-ahead log counts, which holds the
/// newest writes until a checkpoint.
fn last_change(p: &Path) -> Option<std::time::SystemTime> {
    let m = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let wal = PathBuf::from(format!("{}-wal", p.display()));
    m(p).max(m(&wal))
}

fn stores(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() && depth < MAX_DEPTH {
            stores(&p, depth + 1, out);
        } else if kind.is_file() && is_store(&p) && is_app_origin(&p) {
            out.push(p);
        }
    }
}

/// The known keys in the desktop app's stores under `dir` (the most recently changed store
/// wins a key), each read from a copy in `scratch`.
pub fn read_webkit(dir: &Path, scratch: &Path) -> Result<TauriPrefs, String> {
    if !dir.is_dir() {
        return Err(format!("{}: no such folder", dir.display()));
    }
    let mut files = Vec::new();
    stores(dir, 0, &mut files);
    files.sort_by_key(|p| std::cmp::Reverse(last_change(p)));
    let mut out = TauriPrefs::default();
    for (i, file) in files.iter().enumerate() {
        match read_one(file, &scratch.join(format!("webkit-{i}"))) {
            Ok(pairs) => {
                for (k, v) in pairs {
                    out.values.entry(k).or_insert(v);
                }
            }
            Err(e) => out.skipped.push(format!("{}: {e}", file.display())),
        }
    }
    Ok(out)
}

fn read_one(file: &Path, scratch: &Path) -> Result<Vec<(String, String)>, String> {
    std::fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let copy = scratch.join("store.sqlite3");
    std::fs::copy(file, &copy).map_err(|e| e.to_string())?;
    let wal = PathBuf::from(format!("{}-wal", file.display()));
    if wal.is_file() {
        std::fs::copy(&wal, scratch.join("store.sqlite3-wal")).map_err(|e| e.to_string())?;
    }
    let conn = rusqlite::Connection::open(&copy).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT key, value FROM ItemTable")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            let key: String = r.get(0)?;
            let value = match r.get_ref(1)? {
                rusqlite::types::ValueRef::Blob(b) => utf16le(b),
                rusqlite::types::ValueRef::Text(t) => {
                    std::str::from_utf8(t).ok().map(str::to_string)
                }
                _ => None,
            };
            Ok((key, value))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let (key, value) = row.map_err(|e| e.to_string())?;
        if let (true, Some(v)) = (KEYS.contains(&key.as_str()), value) {
            out.push((key, v));
        }
    }
    Ok(out)
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) mod fixture {
    use std::path::Path;

    /// A WebKit store at `file` holding `pairs`, values in UTF-16LE.
    pub(crate) fn store(file: &Path, pairs: &[(&str, &str)]) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let conn = rusqlite::Connection::open(file).unwrap();
        conn.execute_batch(
            "CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB NOT NULL)",
        )
        .unwrap();
        for (k, v) in pairs {
            let blob: Vec<u8> = v.encode_utf16().flat_map(u16::to_le_bytes).collect();
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                rusqlite::params![k, blob],
            )
            .unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_layouts_are_read_and_only_the_known_keys_kept() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data = tmp.path().join("WebsiteData");
        fixture::store(
            &data
                .join("Default")
                .join("aa")
                .join("bb")
                .join("LocalStorage")
                .join("localstorage.sqlite3"),
            &[("keitora.theme", "gruvbox"), ("other", "x")],
        );
        fixture::store(
            &data
                .join("LocalStorage")
                .join("tauri_localhost_0.localstorage"),
            &[("keitora:diffSbs", "0")],
        );
        std::fs::write(
            data.join("LocalStorage")
                .join("tauri_broken_0.localstorage"),
            b"no db",
        )
        .unwrap();
        // Another origin's stores, in both layouts, are never read.
        fixture::store(
            &data
                .join("LocalStorage")
                .join("https_example.com_0.localstorage"),
            &[("keitora:diffHideWs", "1")],
        );
        let other = data.join("Default").join("cc").join("dd");
        fixture::store(
            &other.join("LocalStorage").join("localstorage.sqlite3"),
            &[("keitora.board.showDone", "1")],
        );
        std::fs::write(other.join("origin"), b"https example.com").unwrap();
        let before = std::fs::read(
            data.join("LocalStorage")
                .join("tauri_localhost_0.localstorage"),
        )
        .unwrap();
        let prefs = read_webkit(&data, &tmp.path().join("scratch")).unwrap();
        assert_eq!(
            prefs.values.get("keitora.theme").map(String::as_str),
            Some("gruvbox")
        );
        assert_eq!(
            prefs.values.get("keitora:diffSbs").map(String::as_str),
            Some("0")
        );
        assert!(!prefs.values.contains_key("other"));
        assert!(!prefs.values.contains_key("keitora:diffHideWs"));
        assert!(!prefs.values.contains_key("keitora.board.showDone"));
        assert_eq!(prefs.skipped.len(), 1, "{:?}", prefs.skipped);
        let after = std::fs::read(
            data.join("LocalStorage")
                .join("tauri_localhost_0.localstorage"),
        )
        .unwrap();
        assert_eq!(before, after, "read from a copy");
        assert!(read_webkit(&tmp.path().join("missing"), tmp.path()).is_err());
    }
}
