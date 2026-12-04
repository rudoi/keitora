//! Opening a task DB that another app owns for writing, without changing its schema.
//!
//! [`SqliteBackend::open`](crate::SqliteBackend::open) and
//! [`LocalStore::open`](crate::LocalStore::open) create a missing DB (and its folders), set
//! WAL mode and run the schema init, which migrates an older DB in place. A process that
//! writes tasks into a DB the user's running Keitora owns must do none of that:
//! [`open_existing_conn`] opens the file only if it is already there (no file or folder is
//! made), sets only connection-scoped pragmas (`foreign_keys`, the busy timeout: never
//! `journal_mode`, which is stored in the file), runs no DDL, and refuses unless the DB's
//! schema version is exactly this build's.
//!
//! A task DB carries no version number (`init_schema` is additive and idempotent), so its
//! schema version is a fingerprint of what `init_schema` shapes: every table with its
//! columns (name, declared type, `NOT NULL`, primary key; sorted by name, so a column a
//! migration appended reads the same as one a fresh DB declared), whether each table whose
//! CHECK `init_schema` rebuilds has the current one, and the index and trigger names. Column
//! defaults and other constraints are left out: a migration may spell them differently from
//! a fresh create, and a long-lived DB must read as current when it is.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rusqlite::{Connection, OpenFlags};

use crate::digest::fnv1a64;
use crate::sqlite_backend::{init_schema, CHECK_MARKERS};

/// How long a write on an existing DB waits on another writer's lock (the shared opener's).
const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(3000);

/// Why an existing DB wasn't opened for writing.
#[derive(Debug, thiserror::Error)]
pub enum ExistingDbError {
    /// Nothing is at the path (it is never created).
    #[error("no task DB at {}", .0.display())]
    Missing(PathBuf),
    /// The DB's schema version isn't this build's.
    #[error(
        "the task DB at {} has schema {found}, and this build expects {expected}: task changes \
         stay off until the keitora CLI and Keitora run the same version",
        path.display()
    )]
    Schema {
        path: PathBuf,
        found: String,
        expected: String,
    },
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

/// What the schema version digests: see the module docs.
fn schema_text(conn: &Connection) -> rusqlite::Result<String> {
    let mut tables: Vec<(String, String)> = conn
        .prepare(
            "SELECT name, COALESCE(sql, '') FROM sqlite_master \
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    tables.sort();
    let mut out = String::new();
    for (table, sql) in &tables {
        let mut cols: Vec<String> = conn
            .prepare("SELECT name, type, \"notnull\", pk FROM pragma_table_info(?1)")?
            .query_map([table], |r| {
                Ok(format!(
                    "{}:{}:{}:{}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?.to_ascii_uppercase(),
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        cols.sort();
        out.push_str(&format!("table {table} ({})", cols.join(",")));
        if let Some((_, marker)) = CHECK_MARKERS.iter().find(|(t, _)| t == table) {
            out.push_str(&format!(" check:{}", sql.contains(marker)));
        }
        out.push('\n');
    }
    let others: Vec<String> = conn
        .prepare(
            "SELECT type || ' ' || name FROM sqlite_master \
             WHERE type IN ('index', 'trigger') AND name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for o in others {
        out.push_str(&o);
        out.push('\n');
    }
    Ok(out)
}

/// The schema version of `conn`'s DB, as 16 hex digits (see the module docs).
pub fn task_schema_version(conn: &Connection) -> rusqlite::Result<String> {
    // FNV-1a: the version only has to tell schemas apart, not resist an attacker who
    // writes the user's DB anyway.
    Ok(format!("{:016x}", fnv1a64(schema_text(conn)?.as_bytes())))
}

/// The schema version this build's `init_schema` makes, worked out once on an in-memory DB.
pub fn expected_task_schema_version() -> &'static str {
    static EXPECTED: OnceLock<String> = OnceLock::new();
    EXPECTED.get_or_init(|| {
        let conn = Connection::open_in_memory().expect("an in-memory DB opens");
        init_schema(&conn).expect("the schema inits on an empty DB");
        task_schema_version(&conn).expect("the fresh schema reads")
    })
}

/// Check the task DB at `db_path` as [`open_existing_conn`] would open it for writing,
/// writing nothing: `Missing` when nothing is there, `Schema` when it is on another schema.
pub fn probe_existing(db_path: &Path) -> Result<(), ExistingDbError> {
    open_existing_conn(db_path).map(drop)
}

/// Open the existing task DB at `db_path` for writing, by the module's rules: refused when
/// nothing is there (nothing is created) and when its schema version isn't exactly this
/// build's (nothing is written).
pub(crate) fn open_existing_conn(db_path: &Path) -> Result<Connection, ExistingDbError> {
    let path =
        crate::config::normalize(&crate::config::strip_extended_prefix(db_path.to_path_buf()));
    if !path.is_file() {
        return Err(ExistingDbError::Missing(path));
    }
    // No SQLITE_OPEN_CREATE: a file removed since the check fails the open, never reappears.
    keitora_probe_counters::inc(keitora_probe_counters::Counter::SqliteOpen);
    let conn = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    // Connection-scoped: the cascades the task writes rely on. Nothing stored in the file.
    conn.pragma_update(None, "foreign_keys", true)?;
    let found = task_schema_version(&conn)?;
    let expected = expected_task_schema_version();
    if found != expected {
        return Err(ExistingDbError::Schema {
            path,
            found,
            expected: expected.to_string(),
        });
    }
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LocalStore, SqliteBackend, TaskBackend};

    fn tmp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    /// Every entry under `dir`, sorted (the folder itself unchanged when this is).
    fn listing(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    /// A current DB at `path`, made the way the app makes one (WAL, full init).
    fn current_db(path: &Path) {
        SqliteBackend::open(path.to_str().unwrap()).unwrap();
    }

    #[test]
    fn a_missing_db_is_never_created_nor_its_folder() {
        let dir = tmp();
        let nested = dir.path().join("shared").join("tasks.db");
        let e = open_existing_conn(&nested).unwrap_err();
        assert!(matches!(e, ExistingDbError::Missing(_)), "{e}");
        assert!(!dir.path().join("shared").exists(), "no folder was made");
        let flat = dir.path().join("tasks.db");
        assert!(SqliteBackend::open_existing(&flat).is_err());
        assert!(LocalStore::open_existing(&flat).is_err());
        assert!(listing(dir.path()).is_empty(), "no file was made");
    }

    #[test]
    fn a_db_on_another_schema_is_refused_and_left_byte_identical() {
        let dir = tmp();
        let db = dir.path().join("tasks.db");
        current_db(&db);
        // A newer app's DB: one column this build doesn't know.
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch("ALTER TABLE tasks ADD COLUMN estimate INTEGER")
                .unwrap();
        }
        let before = std::fs::read(&db).unwrap();
        let files = listing(dir.path());
        let e = open_existing_conn(&db).unwrap_err();
        let ExistingDbError::Schema {
            found, expected, ..
        } = &e
        else {
            panic!("{e}");
        };
        assert_ne!(found, expected);
        let text = e.to_string();
        assert!(
            text.contains(found.as_str()) && text.contains(expected.as_str()),
            "{text}"
        );
        let refused = SqliteBackend::open_existing(&db).err().unwrap().to_string();
        assert!(refused.contains(expected.as_str()), "{refused}");
        assert!(LocalStore::open_existing(&db).is_err());
        assert_eq!(std::fs::read(&db).unwrap(), before, "the file is unchanged");
        assert_eq!(listing(dir.path()), files, "nothing was left beside it");
    }

    /// A probe answers what a write would find, and changes nothing.
    #[test]
    fn a_probe_reads_what_a_write_would_find() {
        let dir = tmp();
        let db = dir.path().join("tasks.db");
        assert!(matches!(
            probe_existing(&db),
            Err(ExistingDbError::Missing(_))
        ));
        assert!(!db.exists(), "nothing created");
        current_db(&db);
        probe_existing(&db).unwrap();
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch("DROP TABLE drive_turns").unwrap();
        }
        let before = std::fs::read(&db).unwrap();
        let e = probe_existing(&db).unwrap_err();
        assert!(matches!(e, ExistingDbError::Schema { .. }), "{e:?}");
        assert!(e.to_string().contains("the keitora CLI and Keitora"), "{e}");
        assert_eq!(std::fs::read(&db).unwrap(), before);
    }

    #[test]
    fn an_older_db_is_refused_rather_than_migrated() {
        let dir = tmp();
        let db = dir.path().join("tasks.db");
        current_db(&db);
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch("DROP TABLE drive_turns").unwrap();
        }
        let before = std::fs::read(&db).unwrap();
        assert!(matches!(
            open_existing_conn(&db),
            Err(ExistingDbError::Schema { .. })
        ));
        let c = Connection::open(&db).unwrap();
        assert!(
            !crate::sqlite_backend::table_exists(&c, "drive_turns").unwrap(),
            "no migration ran"
        );
        drop(c);
        assert_eq!(std::fs::read(&db).unwrap(), before);
    }

    /// A DB made before a column existed and migrated since reads as current: the version
    /// sorts columns, so the appended one matches a fresh declaration.
    #[test]
    fn a_migrated_db_reads_as_current() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE worktree_sessions (
               worktree TEXT PRIMARY KEY,
               state TEXT NOT NULL DEFAULT 'idle',
               current_task_id INTEGER,
               pid INTEGER,
               last_heartbeat TEXT NOT NULL DEFAULT (datetime('now'))
             );",
        )
        .unwrap();
        assert_ne!(
            task_schema_version(&c).unwrap(),
            expected_task_schema_version()
        );
        init_schema(&c).unwrap();
        assert_eq!(
            task_schema_version(&c).unwrap(),
            expected_task_schema_version()
        );
    }

    #[test]
    fn a_current_db_takes_a_write_and_keeps_its_journal_mode() {
        let dir = tmp();
        let db = dir.path().join("tasks.db");
        // A current schema in rollback-journal mode: the open must not switch it to WAL.
        {
            let c = Connection::open(&db).unwrap();
            init_schema(&c).unwrap();
        }
        let store = SqliteBackend::open_existing(&db).unwrap();
        let t = futures::executor::block_on(store.create("app", "a task", "", "normal", &[], None))
            .unwrap();
        drop(store);
        let local = LocalStore::open_existing(&db).unwrap();
        drop(local);
        let c = Connection::open(&db).unwrap();
        let mode: String = c
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "delete");
        let ro = SqliteBackend::open_read_only(&db).unwrap();
        let got = futures::executor::block_on(ro.get(t.id)).unwrap().unwrap();
        assert_eq!(got.task.title, "a task");
    }

    #[test]
    fn a_wal_db_the_app_made_takes_a_write() {
        let dir = tmp();
        let db = dir.path().join("tasks.db");
        current_db(&db);
        let store = SqliteBackend::open_existing(&db).unwrap();
        futures::executor::block_on(store.create("app", "x", "", "normal", &[], None)).unwrap();
        let c = Connection::open(&db).unwrap();
        let mode: String = c
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }
}
