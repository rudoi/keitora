//! The desktop app's resume rows (`<keitora home>/herdr/resume.db`), carried into the app's
//! own resume store through [`ResumeStore::import`]: rows the store already has are kept.
//! The source is copied (with its write-ahead log) into a scratch folder and read there, so
//! SQLite never takes a lock on, or checkpoints, the desktop app's file.

use std::path::{Path, PathBuf};

use keitora_core::session::SessionKey;
use keitora_tasks::LocalStore;

use crate::sessions::resume::ResumeStore;

/// What an import did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResumeImport {
    /// Rows in the source.
    pub rows: usize,
    /// Rows taken.
    pub imported: usize,
    /// Rows the store already had (or that held nothing), left alone.
    pub kept: usize,
    /// Rows that couldn't be written, one line each (the others still are).
    pub failed: Vec<String>,
}

/// The rows of the source DB `source`, read from a copy in `scratch`.
fn source_rows(
    source: &Path,
    scratch: &Path,
) -> Result<Vec<(String, String, keitora_tasks::ResumeRow)>, String> {
    std::fs::create_dir_all(scratch).map_err(|e| format!("{}: {e}", scratch.display()))?;
    let copy = scratch.join("resume.db");
    std::fs::copy(source, &copy).map_err(|e| format!("{}: {e}", source.display()))?;
    let wal = PathBuf::from(format!("{}-wal", source.display()));
    if wal.is_file() {
        std::fs::copy(&wal, scratch.join("resume.db-wal"))
            .map_err(|e| format!("{}: {e}", wal.display()))?;
    }
    #[allow(clippy::disallowed_methods)] // a scratch copy of the desktop app's resume DB
    let db = LocalStore::open(&copy.to_string_lossy())
        .map_err(|e| format!("{}: {e}", source.display()))?;
    db.resume_list()
        .map_err(|e| format!("{}: {e}", source.display()))
}

/// Import the desktop app's resume DB `source` into the store in `herdr_home`, reading the
/// source from a copy in `scratch`. `Ok(None)`: there is no source. A source that can't be
/// read, or a store that can't be opened on disk, is an error and nothing is imported.
pub fn import_resume(
    source: &Path,
    herdr_home: &Path,
    scratch: &Path,
) -> Result<Option<ResumeImport>, String> {
    if !source.is_file() {
        return Ok(None);
    }
    let rows = source_rows(source, scratch)?;
    let (store, note) = ResumeStore::open(herdr_home);
    if let Some(note) = note {
        return Err(note);
    }
    let mut out = ResumeImport {
        rows: rows.len(),
        ..ResumeImport::default()
    };
    for (project, worktree, row) in rows {
        let key = SessionKey { project, worktree };
        match store.import(&key, &row) {
            Ok(true) => out.imported += 1,
            Ok(false) => out.kept += 1,
            Err(e) => out.failed.push(format!("{key}: {e}")),
        }
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use keitora_tasks::CliKind;

    use super::*;

    /// A desktop-style resume DB at `path` with a live Claude row and a cleared Codex row.
    pub(crate) fn desktop_db(path: &Path) {
        #[allow(clippy::disallowed_methods)] // a test's own DB in a temp folder
        let db = LocalStore::open(&path.to_string_lossy()).unwrap();
        db.resume_observe(
            "proj",
            "alpha",
            CliKind::Claude,
            Some("c-1"),
            "herdr:claude",
            true,
            10,
        )
        .unwrap();
        db.resume_observe(
            "proj",
            "bravo",
            CliKind::Codex,
            Some("x-1"),
            "herdr:codex",
            false,
            20,
        )
        .unwrap();
        db.resume_clear("proj", "bravo").unwrap();
    }

    #[test]
    fn rows_come_over_and_the_store_s_own_rows_win() {
        let tmp = tempfile::TempDir::new().unwrap();
        let source = tmp.path().join("desktop").join("resume.db");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        desktop_db(&source);
        let herdr_home = tmp.path().join("herdr");
        {
            let (store, _) = ResumeStore::open(&herdr_home);
            let key = SessionKey {
                project: "proj".into(),
                worktree: "alpha".into(),
            };
            store.replace(&key, CliKind::Claude, "mine-1").unwrap();
        }
        let got = import_resume(&source, &herdr_home, &tmp.path().join("scratch")).unwrap();
        assert_eq!(
            got,
            Some(ResumeImport {
                rows: 2,
                imported: 1,
                kept: 1,
                failed: Vec::new(),
            })
        );
        let (store, _) = ResumeStore::open(&herdr_home);
        let row = |wt: &str| {
            store
                .row(&SessionKey {
                    project: "proj".into(),
                    worktree: wt.into(),
                })
                .unwrap()
        };
        assert_eq!(row("alpha").session_id.as_deref(), Some("mine-1"));
        let bravo = row("bravo");
        assert_eq!(
            (bravo.session_id, bravo.cleared_id.as_deref()),
            (None, Some("x-1"))
        );
    }

    #[test]
    fn no_source_is_nothing_and_a_corrupt_one_is_an_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        let herdr_home = tmp.path().join("herdr");
        let scratch = tmp.path().join("scratch");
        assert_eq!(
            import_resume(&tmp.path().join("none.db"), &herdr_home, &scratch),
            Ok(None)
        );
        let bad = tmp.path().join("bad.db");
        std::fs::write(&bad, b"this is not an sqlite database, not at all").unwrap();
        assert!(import_resume(&bad, &herdr_home, &scratch).is_err());
        assert_eq!(
            std::fs::read(&bad).unwrap(),
            b"this is not an sqlite database, not at all"
        );
    }
}
