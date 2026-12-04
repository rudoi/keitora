//! What the app reads from the desktop (Tauri) app it replaces, on its first
//! start: the resume rows, the webview's UI preferences and whether the desktop app's herdr
//! server may still be running. Every reader is read only on the desktop app's files: a
//! file is read with the shared default mode, or copied into a scratch folder and read
//! there. Paths are always passed in, so tests run on temp folders. The app's
//! `shell::first_run` drives these; the hook rewrite is `crate::hooks::rewrite_all`.
//! [`record`] holds the first run's own writes: its marker, its log and the resume rows it
//! imports into the run's resume store.

pub mod herdr;
mod leveldb;
pub mod local_storage;
pub mod record;
pub mod resume;
mod snappy;
pub mod webkit;

/// Test-only fixture writers for another crate's tests: a webview LevelDB folder and a
/// desktop resume DB, in the formats the readers above take.
#[cfg(any(test, feature = "test-support"))]
pub mod fixtures {
    use std::path::Path;

    /// Write a WebView2 localStorage folder at `dir` holding `pairs` for the desktop app's
    /// origin: one Snappy table with the first half and a log with the rest.
    pub fn webview2(dir: &Path, pairs: &[(&str, &str)]) {
        use super::leveldb::fixture::{batch_bytes, log, table, Row};
        use super::local_storage::fixture::{key, value};
        std::fs::create_dir_all(dir).unwrap();
        let origin = super::local_storage::ORIGINS[0];
        let (keys, values): (Vec<_>, Vec<_>) = pairs
            .iter()
            .map(|(k, v)| (key(origin, k), value(v, true)))
            .unzip();
        let half = pairs.len() / 2;
        let mut rows: Vec<Row<'_>> = (0..half)
            .map(|i| (&keys[i][..], i as u64 + 1, Some(&values[i][..])))
            .collect();
        rows.sort_by(|a, b| a.0.cmp(b.0));
        std::fs::write(dir.join("000005.ldb"), table(&rows, true)).unwrap();
        let ops: Vec<(&[u8], Option<&[u8]>)> = (half..pairs.len())
            .map(|i| (&keys[i][..], Some(&values[i][..])))
            .collect();
        std::fs::write(dir.join("000006.log"), log(&[batch_bytes(100, &ops)])).unwrap();
        std::fs::write(dir.join("LOCK"), b"").unwrap();
        std::fs::write(dir.join("CURRENT"), b"MANIFEST-000004\n").unwrap();
    }

    /// Write a Mac webview's website data folder at `dir` (`~/Library/WebKit/<app
    /// id>/WebsiteData`), laid out as a newer WebKit lays it out: the app's own store holding
    /// `pairs` under hashed folders with an `origin` file, and a web page's store beside it
    /// holding a theme that must never be read.
    pub fn webkit(dir: &Path, pairs: &[(&str, &str)]) {
        use super::webkit::fixture::store;
        let app = dir.join("Default").join("1f2e3d").join("1f2e3d");
        store(
            &app.join("LocalStorage").join("localstorage.sqlite3"),
            pairs,
        );
        std::fs::write(app.join("origin"), b"\x05tauri\x09localhost").unwrap();
        let page = dir.join("Default").join("4a5b6c").join("4a5b6c");
        store(
            &page.join("LocalStorage").join("localstorage.sqlite3"),
            &[("keitora.theme", "from-a-web-page")],
        );
        std::fs::write(page.join("origin"), b"\x05https\x0bexample.com").unwrap();
    }

    /// Write a desktop-style resume DB at `path` holding `rows` of
    /// `(project, worktree, session id)` for Claude.
    pub fn resume_db(path: &Path, rows: &[(&str, &str, &str)]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        #[allow(clippy::disallowed_methods)] // a test's own DB in a temp folder
        let db = keitora_tasks::LocalStore::open(&path.to_string_lossy()).unwrap();
        for (i, (p, w, id)) in rows.iter().enumerate() {
            db.resume_observe(
                p,
                w,
                keitora_tasks::CliKind::Claude,
                Some(id),
                "herdr:claude",
                true,
                1_000 + i as i64,
            )
            .unwrap();
        }
    }

    #[test]
    fn the_fixture_reads_back() {
        let tmp = tempfile::TempDir::new().unwrap();
        webview2(
            tmp.path(),
            &[
                ("keitora.theme", "nord"),
                ("keitora:diffSbs", "0"),
                ("keitora:termFontSize", "15"),
            ],
        );
        let prefs = super::local_storage::read_webview2(tmp.path()).unwrap();
        assert_eq!(prefs.values.len(), 3, "{prefs:?}");
        assert_eq!(prefs.values["keitora.theme"], "nord");
        assert!(prefs.skipped.is_empty());
    }
}
