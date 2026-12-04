//! `SqliteBackend` — the SQLite implementation of [`TaskBackend`](crate::TaskBackend).
//!
//! The task + dispatch SQL bodies are ported (near-verbatim) from `Store` in
//! [`lib.rs`](crate). They live on synchronous `*_blocking` inherent methods holding the
//! real rusqlite calls; the async `TaskBackend` impl is a set of thin wrappers that call
//! those inherents directly — **no `block_on`, no `spawn_blocking`**.
//!
//! `rusqlite::Connection` is `!Sync`, so offloading to `spawn_blocking` would require an
//! `Arc<Mutex<Connection>>` / pool with no benefit at sub-millisecond local latencies. This
//! is a deliberate, documented choice.
//!
//! ## Transitional duplication
//!
//! This stage **duplicates** the SQL bodies rather than moving them off `Store`. The prompt
//! permits either; duplication keeps `Store` (and all its current consumers — the app and the CLI)
//! untouched and the tree green with the least risk. A later change reconciles the two
//! by making `Store` delegate to / wrap `SqliteBackend`.

use async_trait::async_trait;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, ToSql};
use std::sync::Mutex;

use crate::backend::{
    BackendError, BackendResult, ClaimOutcome, Consistency, DoneOutcome, Reservation, TaskBackend,
};
use crate::model::{
    DepNode, DispatchLogEntry, ListFilter, LogEntry, Task, TaskUpdate, TaskWithDeps,
};
use crate::rules;
use crate::{row_to_dispatch_log_entry, row_to_task};

/// Shared connection opener used by both `SqliteBackend` and, later,
/// `LocalStore`. Runs the same WAL PRAGMAs as `Store::open_actor_unchecked` (`lib.rs`).
/// Schema init is performed separately by the caller via `init_schema_blocking`.
pub(crate) fn open_conn(db_path: &str) -> rusqlite::Result<Connection> {
    keitora_probe_counters::inc(keitora_probe_counters::Counter::SqliteOpen);
    let conn = if db_path == ":memory:" || db_path.starts_with("file:") {
        // SQLite special / URI forms — open verbatim.
        Connection::open(db_path)?
    } else {
        // Resolve the on-disk path: strip the Windows `\\?\` extended-length prefix
        // (SQLite's VFS mishandles it) and lexically resolve `..`, then ensure the
        // parent directory exists. `Connection::open` creates the DB *file* but NOT
        // its parent dirs, so a configured `db_path` under a not-yet-created dir
        // (e.g. a fresh `shared/`) otherwise fails with "unable to open database
        // file". Best-effort: if the dir can't be made, `open` surfaces the error.
        let path = crate::config::normalize(&crate::config::strip_extended_prefix(
            std::path::PathBuf::from(db_path),
        ));
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        Connection::open(&path)?
    };
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 3000;",
    )?;
    Ok(conn)
}

/// The task revision of `conn`'s DB, `"<max log id>:<task count>:<max dispatch log id>"`:
/// it moves on every task write (log rows and ids are never reused). Shared by
/// [`SqliteBackend::revision_blocking`] and the read-only `LocalStore` so the two can't
/// drift.
pub(crate) fn task_revision(conn: &Connection) -> rusqlite::Result<String> {
    let (max_log, count, max_dispatch): (i64, i64, i64) = conn.query_row(
        "SELECT COALESCE((SELECT MAX(id) FROM task_log), 0), \
                (SELECT COUNT(*) FROM tasks), \
                COALESCE((SELECT MAX(id) FROM dispatch_log), 0)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok(format!("{max_log}:{count}:{max_dispatch}"))
}

/// Whether table `name` exists.
pub(crate) fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1")?
        .exists([name])
}

/// Whether `table` has column `column`.
pub(crate) fn column_exists(
    conn: &Connection,
    table: &str,
    column: &str,
) -> rusqlite::Result<bool> {
    conn.prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")?
        .exists([table, column])
}

/// Add `column` (declared `decl`) to `table` when it lacks it.
pub(crate) fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    decl: &str,
) -> rusqlite::Result<()> {
    if column_exists(conn, table, column)? {
        return Ok(());
    }
    add_column(conn, table, column, decl)
}

/// `ALTER TABLE ... ADD COLUMN`, succeeding when another connection added the column
/// between the caller's check and this (two processes opening one old DB at once).
fn add_column(conn: &Connection, table: &str, column: &str, decl: &str) -> rusqlite::Result<()> {
    match conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}")) {
        Ok(()) => Ok(()),
        Err(e) => {
            if column_exists(conn, table, column)? {
                Ok(())
            } else {
                Err(e)
            }
        }
    }
}

/// Create the full schema if absent. Shared by both [`SqliteBackend::open`] and
/// `LocalStore::open` so each handle sees every table when pointed at the same DB
/// file (WAL-safe concurrent opens). The DDL is `CREATE … IF NOT EXISTS`, so
/// running it from both opens is idempotent.
pub(crate) fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS tasks (
          id INTEGER PRIMARY KEY AUTOINCREMENT,
          title TEXT NOT NULL,
          description TEXT NOT NULL DEFAULT '',
          status TEXT NOT NULL DEFAULT 'open'
            CHECK(status IN ('open', 'active', 'backlog', 'done', 'cancelled')),
          priority TEXT NOT NULL DEFAULT 'normal'
            CHECK(priority IN ('low', 'normal', 'high', 'urgent')),
          assigned_to TEXT DEFAULT NULL,
          created_by TEXT DEFAULT NULL,
          tags TEXT NOT NULL DEFAULT '[]',
          branch TEXT DEFAULT NULL,
          pr_url TEXT DEFAULT NULL,
          created_at TEXT NOT NULL DEFAULT (datetime('now')),
          updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
        CREATE INDEX IF NOT EXISTS idx_tasks_assigned ON tasks(assigned_to);
        CREATE INDEX IF NOT EXISTS idx_tasks_status_assigned ON tasks(status, assigned_to);

        CREATE TABLE IF NOT EXISTS task_deps (
          task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
          depends_on INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
          PRIMARY KEY (task_id, depends_on)
        );
        CREATE INDEX IF NOT EXISTS idx_task_deps_depends_on ON task_deps(depends_on);

        CREATE TABLE IF NOT EXISTS task_log (
          id INTEGER PRIMARY KEY AUTOINCREMENT,
          task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
          worktree TEXT NOT NULL,
          action TEXT NOT NULL,
          detail TEXT NOT NULL DEFAULT '',
          created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE INDEX IF NOT EXISTS idx_task_log_task_id ON task_log(task_id);

        CREATE TRIGGER IF NOT EXISTS tasks_updated_at AFTER UPDATE ON tasks
        BEGIN
          UPDATE tasks SET updated_at = datetime('now') WHERE id = NEW.id;
        END;

        CREATE TABLE IF NOT EXISTS worktree_sessions (
          worktree        TEXT PRIMARY KEY,
          state           TEXT NOT NULL DEFAULT 'idle'
                          CHECK(state IN ('idle','busy','waiting','offline')),
          current_task_id INTEGER,
          pid             INTEGER,
          last_heartbeat  TEXT NOT NULL DEFAULT (datetime('now')),
          session_id      TEXT
        );

        -- Whether the user terminated a (project, worktree) session. Kept apart from
        -- resume_sessions so a flag survives resume rows being rewritten. Only the
        -- global resume DB uses it; project DBs carry it empty.
        CREATE TABLE IF NOT EXISTS session_flags (
          project    TEXT NOT NULL,
          worktree   TEXT NOT NULL,
          terminated INTEGER NOT NULL DEFAULT 0,
          updated_at TEXT NOT NULL DEFAULT (datetime('now')),
          PRIMARY KEY (project, worktree)
        );

        -- Dispatch requests written by another process (the CLI) for the running app
        -- to execute through its own dispatch path. SQLite is the only channel
        -- between the CLI and the app, so the request and its outcome live here. A
        -- short-lived mailbox, not a queue: each row is applied or refused at once.
        CREATE TABLE IF NOT EXISTS dispatch_requests (
          id           INTEGER PRIMARY KEY AUTOINCREMENT,
          task_id      INTEGER NOT NULL,
          worktree     TEXT NOT NULL,
          requested_by TEXT NOT NULL DEFAULT '',
          status       TEXT NOT NULL DEFAULT 'pending'
                       CHECK(status IN ('pending','running','applied','refused')),
          reason       TEXT NOT NULL DEFAULT '',
          created_at   TEXT NOT NULL DEFAULT (datetime('now')),
          resolved_at  TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_dispatch_requests_status ON dispatch_requests(status);
        "#,
    )?;

    // The agent session that wrote a hook row; an older table gains it in place.
    ensure_column(conn, "worktree_sessions", "session_id", "TEXT")?;

    // Cross-worktree drive state: bindings, brokered prompts, pane requests, replies.
    conn.execute_batch(crate::drive::DRIVE_DDL)?;
    conn.execute_batch(crate::drive::DRIVE_TURNS_DDL)?;
    // The id of the turn a Stop recorded, for deduping a repeated Stop.
    ensure_column(conn, "session_replies", "last_turn_id", "TEXT")?;
    // The agent session of that turn: a new session reuses turn ids.
    ensure_column(conn, "session_replies", "last_session_id", "TEXT")?;
    // A `drives` table created before deliveries carried a baseline lacks these
    // columns; add them in place (rows and `awaiting_turn` are kept).
    for (col, ty) in crate::drive::DRIVES_DELIVERY_COLUMNS {
        ensure_column(conn, "drives", col, ty)?;
    }
    conn.execute_batch(&crate::drive::drive_requests_ddl("drive_requests"))?;
    conn.execute_batch(crate::drive::DRIVE_REQUESTS_INDEX_DDL)?;
    // A `drive_requests` table created before a column existed lacks it; add each in
    // place. Before the rebuild below: it copies every listed column from the old table.
    for (col, decl) in crate::drive::DRIVE_REQUESTS_ADDED_COLUMNS {
        ensure_column(conn, "drive_requests", col, decl)?;
    }
    // One created before the `wake` kind rejects it; rebuild it with the new CHECK.
    let drive_requests_columns = crate::drive::drive_requests_columns();
    rebuild_for_check(
        conn,
        &TableRebuild {
            table: "drive_requests",
            marker: DRIVE_REQUESTS_MARKER,
            ddl: crate::drive::drive_requests_ddl,
            columns: &drive_requests_columns,
            after: crate::drive::DRIVE_REQUESTS_INDEX_DDL,
        },
    )?;

    // `dispatch_log` (table + index) shares one DDL source of truth with the
    // GitHub sidecar so the two schemas can never drift .
    conn.execute_batch(crate::github::sidecar::DISPATCH_LOG_DDL)?;

    conn.execute_batch(&resume_sessions_ddl("resume_sessions"))?;
    // One created before Antigravity rejects `'antigravity'`; rebuild it.
    rebuild_for_check(
        conn,
        &TableRebuild {
            table: "resume_sessions",
            marker: RESUME_SESSIONS_MARKER,
            ddl: resume_sessions_ddl,
            columns: "project, worktree, cli, session_id, source, agent_present, cleared_id,                       observed_at",
            after: "",
        },
    )?;

    Ok(())
}

/// Text `drive_requests`' current CREATE statement holds: its `kind` CHECK allows `wake`.
const DRIVE_REQUESTS_MARKER: &str = "'wake'";
/// Text `resume_sessions`' current CREATE statement holds: its `cli` CHECK allows Antigravity.
const RESUME_SESSIONS_MARKER: &str = "'antigravity'";

/// The tables whose CHECK constraint [`init_schema`] rebuilds, with the text their current
/// CREATE statement holds: part of a DB's schema version (`crate::existing`).
pub(crate) const CHECK_MARKERS: [(&str, &str); 2] = [
    ("drive_requests", DRIVE_REQUESTS_MARKER),
    ("resume_sessions", RESUME_SESSIONS_MARKER),
];

/// The agent conversation each (project, worktree) should resume. Only the
/// global resume DB uses it; project DBs carry it empty. `{name}` is the table
/// name, so the upgrade's replacement table is built from the same text.
const RESUME_SESSIONS_DDL: &str = "
        CREATE TABLE IF NOT EXISTS {name} (
          project        TEXT NOT NULL,
          worktree       TEXT NOT NULL,
          cli            TEXT NOT NULL CHECK(cli IN ('claude','codex','antigravity')),
          session_id     TEXT,
          source         TEXT NOT NULL DEFAULT '',
          agent_present  INTEGER NOT NULL DEFAULT 1,
          cleared_id     TEXT,
          observed_at    INTEGER NOT NULL,
          PRIMARY KEY (project, worktree)
        );
";

fn resume_sessions_ddl(name: &str) -> String {
    RESUME_SESSIONS_DDL.replace("{name}", name)
}

/// A table whose CHECK constraint may predate a value it must now accept.
struct TableRebuild<'a> {
    table: &'a str,
    /// Text the current CREATE statement contains (a newly allowed value, quoted).
    marker: &'a str,
    /// The table's DDL under a given name (`CREATE TABLE IF NOT EXISTS {name} …`).
    ddl: fn(&str) -> String,
    /// Every column, copied by name.
    columns: &'a str,
    /// SQL run after the rename (the table's indexes, which the drop removed).
    after: &'a str,
}

/// Rebuild `t.table` when its stored CREATE statement lacks `t.marker`, keeping every
/// row and its AUTOINCREMENT counter. SQLite cannot alter a CHECK in place, so the
/// table is copied into a replacement and renamed, all in one transaction. A table
/// that already has the marker (or doesn't exist) is left alone, so running this on
/// every open is cheap and idempotent.
fn rebuild_for_check(conn: &Connection, t: &TableRebuild<'_>) -> rusqlite::Result<()> {
    if !needs_rebuild(conn, t)? {
        return Ok(());
    }
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let result = (|| -> rusqlite::Result<()> {
        // Another connection may have upgraded between the check and the lock.
        if !needs_rebuild(conn, t)? {
            return Ok(());
        }
        let (table, cols) = (t.table, t.columns);
        let new = format!("{table}_new");
        let seq = autoincrement_seq(conn, table);
        conn.execute_batch(&format!("DROP TABLE IF EXISTS {new}"))?;
        conn.execute_batch(&(t.ddl)(&new))?;
        conn.execute_batch(&format!(
            "INSERT INTO {new} ({cols}) SELECT {cols} FROM {table};              DROP TABLE {table};              ALTER TABLE {new} RENAME TO {table};"
        ))?;
        if let Some(seq) = seq {
            // Ids are never reused, even ones whose rows were purged before the copy.
            let n = conn.execute(
                "UPDATE sqlite_sequence SET seq = MAX(seq, ?2) WHERE name = ?1",
                params![table, seq],
            )?;
            if n == 0 {
                conn.execute(
                    "INSERT INTO sqlite_sequence (name, seq) VALUES (?1, ?2)",
                    params![table, seq],
                )?;
            }
        }
        conn.execute_batch(t.after)
    })();
    match result {
        Ok(()) => conn.execute_batch("COMMIT"),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

/// True when `t.table` exists and its CREATE statement lacks `t.marker`.
fn needs_rebuild(conn: &Connection, t: &TableRebuild<'_>) -> rusqlite::Result<bool> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [t.table],
            |r| r.get(0),
        )
        .optional()?;
    Ok(sql.is_some_and(|s| !s.contains(t.marker)))
}

/// `table`'s AUTOINCREMENT counter; `None` without one (or without `sqlite_sequence`).
fn autoincrement_seq(conn: &Connection, table: &str) -> Option<i64> {
    conn.query_row(
        "SELECT seq FROM sqlite_sequence WHERE name = ?1",
        [table],
        |r| r.get(0),
    )
    .ok()
}

/// Map an arbitrary `rusqlite::Error` to a `BackendError`, classifying SQLITE_BUSY /
/// SQLITE_LOCKED as `Transient` (retryable) and everything else as `Permanent`.
pub(crate) fn map_sqlite(e: rusqlite::Error) -> BackendError {
    if let rusqlite::Error::SqliteFailure(err, _) = &e {
        match err.code {
            rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked => {
                return BackendError::Transient(e.to_string());
            }
            _ => {}
        }
    }
    BackendError::Permanent(e.to_string())
}

/// The SQLite-backed [`TaskBackend`]. Wraps a `rusqlite::Connection` behind a `Mutex`.
///
/// `rusqlite::Connection` is `!Sync`; the trait is `Send + Sync` and `#[async_trait]`
/// requires `Send` futures, so the connection is guarded by a `std::sync::Mutex`. This is
/// *not* `spawn_blocking` / `block_on` — the SQL still runs synchronously inline; the lock
/// only provides the `Sync` the trait surface needs and serializes the (sub-millisecond,
/// already-WAL-serialized) writes. The `*_blocking` inherents lock once and delegate to
/// `_locked` helpers that take the connection by reference, so reentrant calls within one
/// operation reuse the same guard (no deadlock) and keep the read-after-write diagnostics
/// atomic.
///
/// Carries no construction-time actor — every actor-attributed mutation receives an
/// explicit `actor: &str`.
pub struct SqliteBackend {
    conn: Mutex<Connection>,
}

impl SqliteBackend {
    /// Open (creating if needed) the DB at `db_path`. Runs the same WAL PRAGMAs and schema
    /// init as today's `Store::open_actor_unchecked`.
    pub fn open(db_path: &str) -> Result<Self, BackendError> {
        let conn = open_conn(db_path).map_err(|e| BackendError::Permanent(e.to_string()))?;
        init_schema(&conn).map_err(|e| BackendError::Permanent(e.to_string()))?;
        Ok(SqliteBackend {
            conn: Mutex::new(conn),
        })
    }

    /// Open the existing DB at `db_path` read-only: never created, no directories made, no
    /// PRAGMA writes, no schema init. Every read works on it; every write fails. For a
    /// reader that must not create or migrate a DB it was pointed at.
    pub fn open_read_only(db_path: &std::path::Path) -> Result<Self, BackendError> {
        let path =
            crate::config::normalize(&crate::config::strip_extended_prefix(db_path.to_path_buf()));
        let conn = crate::local_store::open_ro_conn(&path)
            .map_err(|e| BackendError::Permanent(e.to_string()))?;
        Ok(SqliteBackend {
            conn: Mutex::new(conn),
        })
    }

    /// Open the existing DB at `db_path` for writing without changing its schema (see
    /// [`crate::existing`]): never created (no file, no folder), no `journal_mode`, no schema
    /// init or migration, and refused unless its schema version is exactly this build's. For
    /// a writer on a DB another app owns. A missing DB or another schema is `Unavailable`.
    pub fn open_existing(db_path: &std::path::Path) -> Result<Self, BackendError> {
        let conn = crate::existing::open_existing_conn(db_path).map_err(|e| match e {
            crate::existing::ExistingDbError::Sqlite(e) => BackendError::Permanent(e.to_string()),
            other => BackendError::Unavailable(other.to_string()),
        })?;
        Ok(SqliteBackend {
            conn: Mutex::new(conn),
        })
    }

    /// Lock the connection. Poisoning is mapped to a `Permanent` error rather than
    /// panicking so one failed call cannot wedge the whole backend.
    fn lock(&self) -> BackendResult<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| BackendError::Permanent("task backend connection mutex poisoned".into()))
    }

    /// Append a log row attributed to an explicit `actor` (worktree name).
    fn log_locked(
        conn: &Connection,
        task_id: i64,
        actor: &str,
        action: &str,
        detail: &str,
    ) -> BackendResult<()> {
        conn.execute(
            "INSERT INTO task_log (task_id, worktree, action, detail) VALUES (?1, ?2, ?3, ?4)",
            params![task_id, actor, action, detail],
        )
        .map_err(map_sqlite)?;
        Ok(())
    }

    // ---- Reads ----

    fn require_locked(conn: &Connection, id: i64) -> BackendResult<Task> {
        conn.query_row(
            "SELECT * FROM tasks WHERE id = ?1",
            params![id],
            row_to_task,
        )
        .optional()
        .map_err(map_sqlite)?
        .ok_or(BackendError::NotFound(id))
    }

    pub(crate) fn require_blocking(&self, id: i64) -> BackendResult<Task> {
        let conn = self.lock()?;
        Self::require_locked(&conn, id)
    }

    fn attach_deps_locked(conn: &Connection, task: Task) -> BackendResult<TaskWithDeps> {
        let blocked_by = Self::blocked_by_locked(conn, task.id)?;
        let blocks = Self::blocks_locked(conn, task.id)?;
        Ok(TaskWithDeps {
            task,
            blocked_by,
            blocks,
        })
    }

    pub(crate) fn get_blocking(&self, id: i64) -> BackendResult<Option<TaskWithDeps>> {
        let conn = self.lock()?;
        let task = conn
            .query_row(
                "SELECT * FROM tasks WHERE id = ?1",
                params![id],
                row_to_task,
            )
            .optional()
            .map_err(map_sqlite)?;
        match task {
            Some(t) => Ok(Some(Self::attach_deps_locked(&conn, t)?)),
            None => Ok(None),
        }
    }

    pub fn list_blocking(&self, filter: &ListFilter) -> BackendResult<Vec<TaskWithDeps>> {
        let conn = self.lock()?;
        let mut sql = String::from("SELECT * FROM tasks");
        let mut conds: Vec<String> = Vec::new();
        let mut binds: Vec<String> = Vec::new();

        if !filter.include_archived {
            conds.push(format!(
                "NOT (status IN ('done','cancelled') AND updated_at < datetime('now', '-{} days'))",
                filter.archive_days
            ));
        }
        if !filter.include_backlog {
            conds.push("status != 'backlog'".to_string());
        }
        if let Some(who) = &filter.assigned_to {
            conds.push("assigned_to = ?".to_string());
            binds.push(who.clone());
        }
        if !conds.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&conds.join(" AND "));
        }
        sql.push_str(
            " ORDER BY CASE priority WHEN 'urgent' THEN 0 WHEN 'high' THEN 1 \
              WHEN 'normal' THEN 2 WHEN 'low' THEN 3 END, id",
        );

        let tasks = {
            let mut stmt = conn.prepare(&sql).map_err(map_sqlite)?;
            let bind_refs: Vec<&dyn ToSql> = binds.iter().map(|s| s as &dyn ToSql).collect();
            let tasks = stmt
                .query_map(params_from_iter(bind_refs), row_to_task)
                .map_err(map_sqlite)?
                .collect::<rusqlite::Result<Vec<Task>>>()
                .map_err(map_sqlite)?;
            tasks
        };

        tasks
            .into_iter()
            .map(|t| Self::attach_deps_locked(&conn, t))
            .collect()
    }

    pub(crate) fn find_blocking(&self, term: &str, archive_days: i64) -> BackendResult<Vec<Task>> {
        let conn = self.lock()?;
        let like = format!("%{term}%");
        let sql = format!(
            "SELECT * FROM tasks WHERE (title LIKE ?1 OR description LIKE ?1) \
             AND NOT (status IN ('done','cancelled') AND updated_at < datetime('now', '-{archive_days} days')) \
             ORDER BY id DESC"
        );
        let mut stmt = conn.prepare(&sql).map_err(map_sqlite)?;
        let tasks = stmt
            .query_map(params![like], row_to_task)
            .map_err(map_sqlite)?
            .collect::<rusqlite::Result<Vec<Task>>>()
            .map_err(map_sqlite)?;
        Ok(tasks)
    }

    fn blocked_by_locked(conn: &Connection, id: i64) -> BackendResult<Vec<i64>> {
        let mut stmt = conn
            .prepare(
                "SELECT d.depends_on FROM task_deps d JOIN tasks t ON d.depends_on = t.id \
                 WHERE d.task_id = ?1 AND t.status != 'done'",
            )
            .map_err(map_sqlite)?;
        let ids = stmt
            .query_map(params![id], |r| r.get::<_, i64>(0))
            .map_err(map_sqlite)?
            .collect::<rusqlite::Result<Vec<i64>>>()
            .map_err(map_sqlite)?;
        Ok(ids)
    }

    pub(crate) fn blocked_by_blocking(&self, id: i64) -> BackendResult<Vec<i64>> {
        let conn = self.lock()?;
        Self::blocked_by_locked(&conn, id)
    }

    fn blocks_locked(conn: &Connection, id: i64) -> BackendResult<Vec<i64>> {
        let mut stmt = conn
            .prepare("SELECT task_id FROM task_deps WHERE depends_on = ?1")
            .map_err(map_sqlite)?;
        let ids = stmt
            .query_map(params![id], |r| r.get::<_, i64>(0))
            .map_err(map_sqlite)?
            .collect::<rusqlite::Result<Vec<i64>>>()
            .map_err(map_sqlite)?;
        Ok(ids)
    }

    pub(crate) fn blocks_blocking(&self, id: i64) -> BackendResult<Vec<i64>> {
        let conn = self.lock()?;
        Self::blocks_locked(&conn, id)
    }

    pub(crate) fn deps_tree_blocking(&self, id: i64) -> BackendResult<Vec<DepNode>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "WITH RECURSIVE tree(id, depth) AS (
                   SELECT depends_on, 1 FROM task_deps WHERE task_id = ?1
                   UNION ALL
                   SELECT d.depends_on, t.depth + 1
                   FROM task_deps d JOIN tree t ON d.task_id = t.id
                   WHERE t.depth < 10
                 )
                 SELECT tree.id, tree.depth, tasks.title, tasks.status
                 FROM tree JOIN tasks ON tree.id = tasks.id
                 ORDER BY tree.depth, tree.id",
            )
            .map_err(map_sqlite)?;
        let nodes = stmt
            .query_map(params![id], |r| {
                Ok(DepNode {
                    id: r.get(0)?,
                    depth: r.get(1)?,
                    title: r.get(2)?,
                    status: r.get(3)?,
                })
            })
            .map_err(map_sqlite)?
            .collect::<rusqlite::Result<Vec<DepNode>>>()
            .map_err(map_sqlite)?;
        Ok(nodes)
    }

    pub(crate) fn logs_blocking(&self, id: i64, limit: i64) -> BackendResult<Vec<LogEntry>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT created_at, worktree, action, detail FROM task_log \
                 WHERE task_id = ?1 ORDER BY created_at DESC LIMIT ?2",
            )
            .map_err(map_sqlite)?;
        let logs = stmt
            .query_map(params![id, limit], |r| {
                Ok(LogEntry {
                    created_at: r.get(0)?,
                    worktree: r.get(1)?,
                    action: r.get(2)?,
                    detail: r.get(3)?,
                })
            })
            .map_err(map_sqlite)?
            .collect::<rusqlite::Result<Vec<LogEntry>>>()
            .map_err(map_sqlite)?;
        Ok(logs)
    }

    pub fn revision_blocking(&self) -> BackendResult<String> {
        let conn = self.lock()?;
        task_revision(&conn).map_err(map_sqlite)
    }

    // ---- Writes ----

    pub(crate) fn create_blocking(
        &self,
        actor: &str,
        title: &str,
        description: &str,
        priority: &str,
        tags: &[String],
        // SQLite ignores the idempotency key: its auto-increment primary key makes a
        // server-side dedupe key meaningless. Accepted for trait parity (the GitHub
        // backend uses it for find-before-create dedupe).
        _idempotency_key: Option<&str>,
    ) -> BackendResult<Task> {
        let tags_json = serde_json::to_string(tags)?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO tasks (title, description, priority, created_by, tags) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![title, description, priority, actor, tags_json],
        )
        .map_err(map_sqlite)?;
        let id = conn.last_insert_rowid();
        Self::log_locked(&conn, id, actor, "created", title)?;
        Self::require_locked(&conn, id)
    }

    pub(crate) fn claim_blocking(&self, id: i64, actor: &str) -> BackendResult<ClaimOutcome> {
        let conn = self.lock()?;
        // Snapshot the pre-write ownership so a same-actor idempotent re-claim can be
        // reported as `AlreadyYours` rather than `Claimed`. Read inside the same lock
        // as the CAS to keep the decision atomic. A missing task is fine here — the
        // CAS below leaves `changed == 0` and the error branch surfaces `NotFound`.
        let already_yours = conn
            .query_row(
                "SELECT assigned_to FROM tasks WHERE id = ?1",
                params![id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(map_sqlite)?
            .flatten()
            .as_deref()
            == Some(actor);
        let changed = conn
            .execute(
                "UPDATE tasks SET assigned_to = ?1, status = 'active' \
                 WHERE id = ?2 AND (assigned_to IS NULL OR assigned_to = ?1) \
                 AND NOT EXISTS ( \
                   SELECT 1 FROM task_deps d JOIN tasks t ON d.depends_on = t.id \
                   WHERE d.task_id = ?2 AND t.status != 'done' \
                 )",
                params![actor, id],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            let task = Self::require_locked(&conn, id)?; // NotFound if missing
            let blocked = Self::blocked_by_locked(&conn, id)?;
            let why = rules::claim_refusal(
                id,
                &task.status,
                task.assigned_to.as_deref(),
                &blocked,
                actor,
            );
            return Err(BackendError::Conflict(
                why.unwrap_or_else(|| format!("could not claim task #{id}")),
            ));
        }
        Self::log_locked(&conn, id, actor, "claimed", "")?;
        let task = Self::require_locked(&conn, id)?;
        // SqliteBackend is `Strong`: a fresh CAS → `Claimed`; an idempotent re-claim
        // by the same actor → `AlreadyYours`. It never returns `ClaimedUnverified`.
        if already_yours {
            Ok(ClaimOutcome::AlreadyYours(task))
        } else {
            Ok(ClaimOutcome::Claimed(task))
        }
    }

    pub(crate) fn unclaim_blocking(&self, id: i64, actor: &str) -> BackendResult<()> {
        let conn = self.lock()?;
        let changed = conn
            .execute(
                "UPDATE tasks SET assigned_to = NULL, status = 'open' WHERE id = ?1 AND assigned_to = ?2",
                params![id, actor],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            let task = Self::require_locked(&conn, id)?;
            let why = rules::unclaim_refusal(id, task.assigned_to.as_deref(), actor);
            return Err(BackendError::Conflict(
                why.unwrap_or_else(|| format!("could not unclaim task #{id}")),
            ));
        }
        Self::log_locked(&conn, id, actor, "unclaimed", "")?;
        Ok(())
    }

    pub(crate) fn set_done_blocking(&self, id: i64, actor: &str) -> BackendResult<DoneOutcome> {
        let conn = self.lock()?;
        let changed = conn
            .execute(
                "UPDATE tasks SET status = 'done' WHERE id = ?1 AND assigned_to = ?2",
                params![id, actor],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            let task = Self::require_locked(&conn, id)?;
            // Idempotency: already done (by the same actor or in terminal state) → success.
            // The trait contract (§9) requires already-done → Ok, not Conflict.
            if task.status == "done" {
                return Ok(DoneOutcome {
                    task,
                    unblocked: vec![],
                });
            }
            let why = rules::done_refusal(id, task.assigned_to.as_deref(), actor);
            return Err(BackendError::Conflict(
                why.unwrap_or_else(|| format!("could not mark task #{id} done")),
            ));
        }
        Self::log_locked(&conn, id, actor, "status_changed", "done")?;

        let unblocked = Self::newly_unblocked_by_locked(&conn, id)?;

        let task = Self::require_locked(&conn, id)?;
        Ok(DoneOutcome { task, unblocked })
    }

    /// IDs of tasks newly unblocked by `id` becoming done: dependents that are still
    /// `'open'` and whose every *other* dep is done. The single indexed unblock query
    /// shared by `set_done_blocking` and `newly_unblocked_by_blocking`.
    fn newly_unblocked_by_locked(conn: &Connection, id: i64) -> BackendResult<Vec<i64>> {
        let mut stmt = conn
            .prepare(
                "SELECT DISTINCT d.task_id FROM task_deps d \
                 JOIN tasks t ON d.task_id = t.id \
                 WHERE d.depends_on = ?1 AND t.status = 'open' \
                 AND NOT EXISTS ( \
                   SELECT 1 FROM task_deps d2 JOIN tasks t2 ON d2.depends_on = t2.id \
                   WHERE d2.task_id = d.task_id AND t2.status != 'done' AND d2.depends_on != ?1 \
                 )",
            )
            .map_err(map_sqlite)?;
        let unblocked = stmt
            .query_map(params![id], |r| r.get::<_, i64>(0))
            .map_err(map_sqlite)?
            .collect::<rusqlite::Result<Vec<i64>>>()
            .map_err(map_sqlite)?;
        Ok(unblocked)
    }

    pub(crate) fn newly_unblocked_by_blocking(&self, id: i64) -> BackendResult<Vec<i64>> {
        let conn = self.lock()?;
        Self::newly_unblocked_by_locked(&conn, id)
    }

    pub(crate) fn cancel_blocking(&self, id: i64, actor: &str) -> BackendResult<()> {
        let conn = self.lock()?;
        let changed = conn
            .execute(
                "UPDATE tasks SET status = 'cancelled' WHERE id = ?1",
                params![id],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            return Err(BackendError::NotFound(id));
        }
        Self::log_locked(&conn, id, actor, "status_changed", "cancelled")?;
        Ok(())
    }

    pub(crate) fn delete_blocking(&self, id: i64) -> BackendResult<()> {
        let conn = self.lock()?;
        // One transaction so the exists/dependent checks and the DELETE see a
        // consistent snapshot and the row + its owned edges/logs drop atomically.
        let tx = conn.unchecked_transaction().map_err(map_sqlite)?;

        // 1. Exists check → NotFound if absent (also makes a repeated delete → NotFound).
        Self::require_locked(&tx, id)?;

        // 2. Dependents (the `blocks` direction: tasks that depend on `id`). Block + name
        //    them rather than silently unblock other work (D3).
        let dependents = Self::blocks_locked(&tx, id)?;
        if !dependents.is_empty() {
            return Err(crate::backend::dependents_conflict(id, &dependents));
        }

        // 3. Hard delete. `task_deps`/`task_log` carry ON DELETE CASCADE so they drop
        //    with the row; `dispatch_log` has no FK to `tasks` (its DDL is shared with
        //    the GitHub sidecar, which has no `tasks` table — see github::sidecar), so
        //    purge it explicitly. No audit record is kept (D6).
        tx.execute("DELETE FROM dispatch_log WHERE task_id = ?1", params![id])
            .map_err(map_sqlite)?;
        tx.execute("DELETE FROM tasks WHERE id = ?1", params![id])
            .map_err(map_sqlite)?;

        tx.commit().map_err(map_sqlite)?;
        Ok(())
    }

    pub(crate) fn backlog_blocking(&self, id: i64, actor: &str) -> BackendResult<()> {
        let conn = self.lock()?;
        let changed = conn
            .execute(
                "UPDATE tasks SET status = 'backlog', assigned_to = NULL WHERE id = ?1",
                params![id],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            return Err(BackendError::NotFound(id));
        }
        Self::log_locked(&conn, id, actor, "status_changed", "backlog")?;
        Ok(())
    }

    pub(crate) fn update_blocking(
        &self,
        id: i64,
        actor: &str,
        upd: &TaskUpdate,
    ) -> BackendResult<()> {
        if let Some(why) = rules::update_refusal(upd.is_empty()) {
            return Err(BackendError::Conflict(why));
        }
        let conn = self.lock()?;
        Self::require_locked(&conn, id)?; // NotFound if missing

        let mut sets: Vec<&str> = Vec::new();
        let mut vals: Vec<String> = Vec::new();
        let mut fields: Vec<&str> = Vec::new();
        let push = |col: &'static str,
                    set: &'static str,
                    v: &Option<String>,
                    sets: &mut Vec<&str>,
                    vals: &mut Vec<String>,
                    fields: &mut Vec<&str>| {
            if let Some(x) = v {
                sets.push(set);
                vals.push(x.clone());
                fields.push(col);
            }
        };
        push(
            "title",
            "title = ?",
            &upd.title,
            &mut sets,
            &mut vals,
            &mut fields,
        );
        push(
            "description",
            "description = ?",
            &upd.description,
            &mut sets,
            &mut vals,
            &mut fields,
        );
        push(
            "priority",
            "priority = ?",
            &upd.priority,
            &mut sets,
            &mut vals,
            &mut fields,
        );
        push(
            "status",
            "status = ?",
            &upd.status,
            &mut sets,
            &mut vals,
            &mut fields,
        );
        push(
            "branch",
            "branch = ?",
            &upd.branch,
            &mut sets,
            &mut vals,
            &mut fields,
        );
        push(
            "pr_url",
            "pr_url = ?",
            &upd.pr_url,
            &mut sets,
            &mut vals,
            &mut fields,
        );

        let sql = format!("UPDATE tasks SET {} WHERE id = ?", sets.join(", "));
        let mut p: Vec<&dyn ToSql> = vals.iter().map(|s| s as &dyn ToSql).collect();
        p.push(&id);
        conn.execute(&sql, params_from_iter(p))
            .map_err(map_sqlite)?;
        Self::log_locked(&conn, id, actor, "updated", &fields.join(", "))?;
        Ok(())
    }

    pub(crate) fn add_dep_blocking(
        &self,
        task_id: i64,
        depends_on: i64,
        actor: &str,
    ) -> BackendResult<()> {
        if task_id == depends_on {
            return Err(BackendError::Conflict(
                "a task cannot depend on itself".to_string(),
            ));
        }
        let conn = self.lock()?;
        // Cycle detection: would `depends_on` reach `task_id` already?
        let cycle: Option<i64> = conn
            .query_row(
                "WITH RECURSIVE chain(id) AS (
                   SELECT ?1
                   UNION ALL
                   SELECT d.depends_on FROM task_deps d JOIN chain c ON d.task_id = c.id
                 )
                 SELECT 1 FROM chain WHERE id = ?2 LIMIT 1",
                params![depends_on, task_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite)?;
        if cycle.is_some() {
            return Err(BackendError::Conflict(
                "adding this dependency would create a cycle".to_string(),
            ));
        }
        let res = conn.execute(
            "INSERT INTO task_deps (task_id, depends_on) VALUES (?1, ?2)",
            params![task_id, depends_on],
        );
        match res {
            Ok(_) => {}
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                return Err(BackendError::Conflict(
                    "dependency already exists".to_string(),
                ));
            }
            Err(e) => return Err(map_sqlite(e)),
        }
        Self::log_locked(
            &conn,
            task_id,
            actor,
            "updated",
            &format!("added dependency on #{depends_on}"),
        )?;
        Ok(())
    }

    pub(crate) fn remove_dep_blocking(
        &self,
        task_id: i64,
        depends_on: i64,
        actor: &str,
    ) -> BackendResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "DELETE FROM task_deps WHERE task_id = ?1 AND depends_on = ?2",
            params![task_id, depends_on],
        )
        .map_err(map_sqlite)?;
        Self::log_locked(
            &conn,
            task_id,
            actor,
            "updated",
            &format!("removed dependency on #{depends_on}"),
        )?;
        Ok(())
    }

    // ---- Dispatcher primitives ----

    pub(crate) fn assign_blocking(
        &self,
        id: i64,
        actor: &str,
        worktree: &str,
    ) -> BackendResult<Task> {
        let conn = self.lock()?;
        let changed = conn
            .execute(
                "UPDATE tasks SET assigned_to = ?1 \
                 WHERE id = ?2 \
                   AND (assigned_to IS NULL OR assigned_to = ?1) \
                   AND status = 'open' \
                   AND NOT EXISTS ( \
                     SELECT 1 FROM task_deps d JOIN tasks t ON d.depends_on = t.id \
                     WHERE d.task_id = ?2 AND t.status != 'done' \
                   )",
                params![worktree, id],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            let task = Self::require_locked(&conn, id)?; // NotFound if missing
            let blocked = Self::blocked_by_locked(&conn, id)?;
            // Anything not `open` (active/backlog/done/cancelled) can't be reserved.
            let why = rules::reserve_refusal(
                id,
                &task.status,
                task.assigned_to.as_deref(),
                &blocked,
                worktree,
            );
            return Err(BackendError::Conflict(
                why.unwrap_or_else(|| format!("could not assign task #{id}")),
            ));
        }
        // Log as the dispatcher `actor` (the app = `keitora`), recording who dispatched; the
        // target worktree authors its own `claimed` log when it runs `./keitora task claim`.
        Self::log_locked(&conn, id, actor, "assigned", &format!("to @{worktree}"))?;
        Self::require_locked(&conn, id)
    }

    pub(crate) fn release_blocking(&self, id: i64, actor: &str) -> BackendResult<()> {
        let conn = self.lock()?;
        let changed = conn
            .execute(
                "UPDATE tasks SET assigned_to = NULL, status = 'open' \
                 WHERE id = ?1 AND status NOT IN ('done','cancelled','backlog')",
                params![id],
            )
            .map_err(map_sqlite)?;
        if changed == 0 {
            let task = Self::require_locked(&conn, id)?; // NotFound if missing
            let why = rules::release_refusal(id, &task.status);
            return Err(BackendError::Conflict(
                why.unwrap_or_else(|| format!("could not release task #{id}")),
            ));
        }
        Self::log_locked(&conn, id, actor, "released", "")?;
        Ok(())
    }

    // ---- Dispatch log ----

    pub(crate) fn dispatch_log_add_blocking(
        &self,
        task_id: i64,
        worktree: &str,
        decision: &str,
        rationale: &str,
    ) -> BackendResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO dispatch_log (task_id, worktree, decision, rationale) \
             VALUES (?1, ?2, ?3, ?4)",
            params![task_id, worktree, decision, rationale],
        )
        .map_err(map_sqlite)?;
        Ok(())
    }

    pub(crate) fn dispatch_log_list_blocking(
        &self,
        limit: i64,
    ) -> BackendResult<Vec<DispatchLogEntry>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, task_id, worktree, decision, rationale, created_at \
                 FROM dispatch_log ORDER BY created_at DESC, id DESC LIMIT ?1",
            )
            .map_err(map_sqlite)?;
        let rows = stmt
            .query_map(params![limit], row_to_dispatch_log_entry)
            .map_err(map_sqlite)?
            .collect::<rusqlite::Result<Vec<DispatchLogEntry>>>()
            .map_err(map_sqlite)?;
        Ok(rows)
    }

    pub(crate) fn dispatch_log_for_blocking(
        &self,
        task_id: i64,
    ) -> BackendResult<Vec<DispatchLogEntry>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, task_id, worktree, decision, rationale, created_at \
                 FROM dispatch_log WHERE task_id = ?1 ORDER BY created_at DESC, id DESC",
            )
            .map_err(map_sqlite)?;
        let rows = stmt
            .query_map(params![task_id], row_to_dispatch_log_entry)
            .map_err(map_sqlite)?
            .collect::<rusqlite::Result<Vec<DispatchLogEntry>>>()
            .map_err(map_sqlite)?;
        Ok(rows)
    }

    pub(crate) fn dispatch_log_latest_for_blocking(
        &self,
        task_id: i64,
        worktree: &str,
    ) -> BackendResult<Option<DispatchLogEntry>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, task_id, worktree, decision, rationale, created_at \
                 FROM dispatch_log WHERE task_id = ?1 AND worktree = ?2 \
                 ORDER BY created_at DESC, id DESC LIMIT 1",
            )
            .map_err(map_sqlite)?;
        let mut rows = stmt
            .query_map(params![task_id, worktree], row_to_dispatch_log_entry)
            .map_err(map_sqlite)?;
        rows.next().transpose().map_err(map_sqlite)
    }

    pub(crate) fn dispatched_reservations_blocking(&self) -> BackendResult<Vec<Reservation>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT t.id, t.assigned_to FROM tasks t \
                 WHERE t.status = 'open' AND t.assigned_to IS NOT NULL \
                   AND ( SELECT dl.decision FROM dispatch_log dl \
                         WHERE dl.task_id = t.id AND dl.worktree = t.assigned_to \
                         ORDER BY dl.created_at DESC, dl.id DESC LIMIT 1 ) = 'dispatched'",
            )
            .map_err(map_sqlite)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Reservation {
                    task_id: r.get::<_, i64>(0)?,
                    worktree: r.get::<_, String>(1)?,
                })
            })
            .map_err(map_sqlite)?
            .collect::<rusqlite::Result<Vec<Reservation>>>()
            .map_err(map_sqlite)?;
        Ok(rows)
    }
}

#[async_trait]
impl TaskBackend for SqliteBackend {
    fn consistency(&self) -> Consistency {
        Consistency::Strong
    }

    async fn revision(&self) -> BackendResult<String> {
        self.revision_blocking()
    }

    // ---- Reads ----

    async fn get(&self, id: i64) -> BackendResult<Option<TaskWithDeps>> {
        self.get_blocking(id)
    }

    async fn list(&self, filter: &ListFilter) -> BackendResult<Vec<TaskWithDeps>> {
        self.list_blocking(filter)
    }

    async fn find(&self, term: &str, archive_days: i64) -> BackendResult<Vec<Task>> {
        self.find_blocking(term, archive_days)
    }

    async fn logs(&self, id: i64, limit: i64) -> BackendResult<Vec<LogEntry>> {
        self.logs_blocking(id, limit)
    }

    async fn deps_tree(&self, id: i64) -> BackendResult<Vec<DepNode>> {
        self.deps_tree_blocking(id)
    }

    // Override the provided default with the targeted indexed query.
    async fn require(&self, id: i64) -> BackendResult<Task> {
        self.require_blocking(id)
    }

    async fn blocked_by(&self, id: i64) -> BackendResult<Vec<i64>> {
        self.blocked_by_blocking(id)
    }

    async fn blocks(&self, id: i64) -> BackendResult<Vec<i64>> {
        self.blocks_blocking(id)
    }

    // ---- Mutations: task lifecycle ----

    async fn create(
        &self,
        actor: &str,
        title: &str,
        description: &str,
        priority: &str,
        tags: &[String],
        idempotency_key: Option<&str>,
    ) -> BackendResult<Task> {
        self.create_blocking(actor, title, description, priority, tags, idempotency_key)
    }

    async fn claim(&self, id: i64, actor: &str) -> BackendResult<ClaimOutcome> {
        self.claim_blocking(id, actor)
    }

    async fn unclaim(&self, id: i64, actor: &str) -> BackendResult<()> {
        self.unclaim_blocking(id, actor)
    }

    async fn set_done(&self, id: i64, actor: &str) -> BackendResult<DoneOutcome> {
        self.set_done_blocking(id, actor)
    }

    // Override the default (read-derived) impl with the targeted indexed query.
    async fn newly_unblocked_by(&self, id: i64) -> BackendResult<Vec<i64>> {
        self.newly_unblocked_by_blocking(id)
    }

    async fn cancel(&self, id: i64, actor: &str) -> BackendResult<()> {
        self.cancel_blocking(id, actor)
    }

    async fn delete(&self, id: i64) -> BackendResult<()> {
        self.delete_blocking(id)
    }

    async fn backlog(&self, id: i64, actor: &str) -> BackendResult<()> {
        self.backlog_blocking(id, actor)
    }

    async fn update(&self, id: i64, actor: &str, upd: &TaskUpdate) -> BackendResult<()> {
        self.update_blocking(id, actor, upd)
    }

    // ---- Mutations: dependency graph ----

    async fn add_dep(&self, task_id: i64, depends_on: i64, actor: &str) -> BackendResult<()> {
        self.add_dep_blocking(task_id, depends_on, actor)
    }

    async fn remove_dep(&self, task_id: i64, depends_on: i64, actor: &str) -> BackendResult<()> {
        self.remove_dep_blocking(task_id, depends_on, actor)
    }

    // ---- Dispatcher primitives ----

    async fn assign(&self, id: i64, actor: &str, worktree: &str) -> BackendResult<Task> {
        self.assign_blocking(id, actor, worktree)
    }

    async fn release(&self, id: i64, actor: &str) -> BackendResult<()> {
        self.release_blocking(id, actor)
    }

    async fn dispatch_log_add(
        &self,
        task_id: i64,
        worktree: &str,
        decision: &str,
        rationale: &str,
    ) -> BackendResult<()> {
        self.dispatch_log_add_blocking(task_id, worktree, decision, rationale)
    }

    async fn dispatch_log_list(&self, limit: i64) -> BackendResult<Vec<DispatchLogEntry>> {
        self.dispatch_log_list_blocking(limit)
    }

    async fn dispatch_log_for(&self, task_id: i64) -> BackendResult<Vec<DispatchLogEntry>> {
        self.dispatch_log_for_blocking(task_id)
    }

    async fn dispatch_log_latest_for(
        &self,
        task_id: i64,
        worktree: &str,
    ) -> BackendResult<Option<DispatchLogEntry>> {
        self.dispatch_log_latest_for_blocking(task_id, worktree)
    }

    async fn dispatched_reservations(&self) -> BackendResult<Vec<Reservation>> {
        self.dispatched_reservations_blocking()
    }
}

#[cfg(test)]
mod contract_tests {
    use super::*;
    use crate::backend_tests;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static CTRACT_COUNTER: AtomicU32 = AtomicU32::new(0);

    struct TempDb {
        pub path: PathBuf,
    }
    impl TempDb {
        fn new() -> Self {
            let n = CTRACT_COUNTER.fetch_add(1, Ordering::SeqCst);
            let mut path = std::env::temp_dir();
            path.push(format!(
                "keitora-contract-test-{}-{}.db",
                std::process::id(),
                n
            ));
            let td = TempDb { path };
            td.cleanup();
            td
        }
        fn open(&self) -> SqliteBackend {
            SqliteBackend::open(self.path.to_str().unwrap()).unwrap()
        }
        fn cleanup(&self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{}", self.path.display(), suffix));
            }
        }
    }
    impl Drop for TempDb {
        fn drop(&mut self) {
            self.cleanup();
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn universal_tier() {
        let db = TempDb::new();
        let b = db.open();
        backend_tests::run_universal(&b).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn strong_tier() {
        let db = TempDb::new();
        let b = db.open();
        // Sanity-check: SqliteBackend must advertise Strong before running the tier.
        assert!(
            matches!(b.consistency(), crate::Consistency::Strong),
            "SqliteBackend must return Strong consistency"
        );
        backend_tests::run_strong(&b).await;

        // The concurrent-claim test needs its own db_path (N separate handles on one file).
        let race_db = TempDb::new();
        backend_tests::test_concurrent_claim_exactly_one_wins(race_db.path.to_str().unwrap()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    #[test]
    fn a_read_only_backend_reads_never_creates_and_refuses_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("tasks.db");
        assert!(
            SqliteBackend::open_read_only(&path).is_err(),
            "a missing DB is not created"
        );
        assert!(!path.parent().unwrap().exists(), "nor its folder");

        let rw = SqliteBackend::open(&path.to_string_lossy()).unwrap();
        let id = rw
            .create_blocking("keitora", "first", "", "normal", &[], None)
            .unwrap()
            .id;
        let ro = SqliteBackend::open_read_only(&path).unwrap();
        assert_eq!(ro.get_blocking(id).unwrap().unwrap().task.title, "first");
        assert_eq!(
            ro.revision_blocking().unwrap(),
            rw.revision_blocking().unwrap()
        );
        assert!(ro
            .create_blocking("keitora", "second", "", "normal", &[], None)
            .is_err());
        let local = crate::LocalStore::open_read_only(&path.to_string_lossy()).unwrap();
        assert_eq!(
            local.task_revision().unwrap(),
            rw.revision_blocking().unwrap()
        );
    }

    #[test]
    fn a_column_another_connection_added_after_the_check_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks.db");
        let a = Connection::open(&path).unwrap();
        let b = Connection::open(&path).unwrap();
        a.execute_batch("PRAGMA busy_timeout = 3000; CREATE TABLE t (id INTEGER PRIMARY KEY);")
            .unwrap();
        // Both opens find the column missing; `b` adds it first.
        assert!(!column_exists(&a, "t", "extra").unwrap());
        ensure_column(&b, "t", "extra", "TEXT").unwrap();
        // `a`, past its check, adds it too: already there, so fine.
        add_column(&a, "t", "extra", "TEXT").unwrap();
        ensure_column(&a, "t", "extra", "TEXT").unwrap();
        // A real failure still surfaces.
        assert!(add_column(&a, "missing_table", "extra", "TEXT").is_err());
    }

    #[test]
    fn init_schema_adds_confirm_column_to_an_older_drive_requests_table() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE drive_requests (
               id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, worktree TEXT NOT NULL,
               requested_by TEXT NOT NULL, payload TEXT NOT NULL DEFAULT '{}',
               queue INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT 'pending',
               reason TEXT NOT NULL DEFAULT '', result TEXT NOT NULL DEFAULT '',
               created_at TEXT NOT NULL DEFAULT (datetime('now')), resolved_at TEXT);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO drive_requests (kind, worktree, requested_by) VALUES ('send', 'b', 'a')",
            [],
        )
        .unwrap();
        init_schema(&conn).unwrap();
        // Idempotent on a second run.
        init_schema(&conn).unwrap();
        for col in [
            "confirm_started_at",
            "seen_at",
            "wait_reason",
            "wait_reason_at",
        ] {
            assert!(
                column_exists(&conn, "drive_requests", col).unwrap(),
                "{col}"
            );
        }
        // The existing row reads the defaults.
        let (seen, reason): (Option<String>, String) = conn
            .query_row(
                "SELECT seen_at, wait_reason FROM drive_requests WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((seen, reason.as_str()), (None, ""));
        // An older CLI's explicit column lists still work against the migrated table.
        conn.execute(
            "INSERT INTO drive_requests (kind, worktree, requested_by, payload, queue)              VALUES ('read', 'b', 'a', '{}', 0)",
            [],
        )
        .unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM (SELECT id, kind, worktree, requested_by, payload, queue,                  status, reason, result, created_at, resolved_at FROM drive_requests)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 2);
    }

    #[test]
    fn init_schema_keeps_wait_columns_through_the_wake_rebuild() {
        let conn = Connection::open_in_memory().unwrap();
        // The shape before `wake`, already carrying the wait columns with values.
        conn.execute_batch(
            "CREATE TABLE drive_requests (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               kind TEXT NOT NULL CHECK(kind IN ('send', 'read', 'reset', 'swap')),
               worktree TEXT NOT NULL, requested_by TEXT NOT NULL,
               payload TEXT NOT NULL DEFAULT '{}',
               queue INTEGER NOT NULL DEFAULT 0,
               status TEXT NOT NULL DEFAULT 'pending',
               reason TEXT NOT NULL DEFAULT '', result TEXT NOT NULL DEFAULT '',
               created_at TEXT NOT NULL DEFAULT (datetime('now')), resolved_at TEXT,
               seen_at TEXT, wait_reason TEXT NOT NULL DEFAULT '');
             INSERT INTO drive_requests (kind, worktree, requested_by, seen_at, wait_reason)
               VALUES ('send', 'bravo', 'alpha', '2026-01-02 03:04:05', 'waiting on the wake slot');",
        )
        .unwrap();
        init_schema(&conn).unwrap();
        init_schema(&conn).unwrap();
        let row: (String, Option<String>, String, Option<String>) = conn
            .query_row(
                "SELECT kind, seen_at, wait_reason, wait_reason_at FROM drive_requests",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "send".to_string(),
                Some("2026-01-02 03:04:05".to_string()),
                "waiting on the wake slot".to_string(),
                None
            )
        );
        // Rebuilt: `wake` is accepted now.
        conn.execute(
            "INSERT INTO drive_requests (kind, worktree, requested_by) VALUES ('wake', 'b', 'a')",
            [],
        )
        .unwrap();
    }

    #[test]
    fn init_schema_rebuilds_an_old_drive_requests_check_to_allow_wake() {
        let conn = Connection::open_in_memory().unwrap();
        // The shape before `wake` (and before `confirm_started_at`), with rows.
        conn.execute_batch(
            "CREATE TABLE drive_requests (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               kind TEXT NOT NULL CHECK(kind IN ('send', 'read', 'reset', 'swap')),
               worktree TEXT NOT NULL, requested_by TEXT NOT NULL,
               payload TEXT NOT NULL DEFAULT '{}',
               queue INTEGER NOT NULL DEFAULT 0 CHECK(queue IN (0, 1)),
               status TEXT NOT NULL DEFAULT 'pending'
                 CHECK(status IN ('pending','running','pending_confirm','applied','refused')),
               reason TEXT NOT NULL DEFAULT '', result TEXT NOT NULL DEFAULT '',
               created_at TEXT NOT NULL DEFAULT (datetime('now')), resolved_at TEXT);
             CREATE INDEX idx_drive_requests_status ON drive_requests(status);
             INSERT INTO drive_requests (kind, worktree, requested_by, payload, status, reason)
               VALUES ('send', 'bravo', 'alpha', '{\"text\":\"hi\"}', 'applied', ''),
                      ('reset', 'bravo', 'alpha', '{}', 'refused', 'busy'),
                      ('swap', 'charlie', 'alpha', '{\"to\":\"codex\"}', 'pending', '');
             DELETE FROM drive_requests WHERE id = 3;",
        )
        .unwrap();
        assert!(conn
            .execute(
                "INSERT INTO drive_requests (kind, worktree, requested_by) VALUES ('wake', 'b', 'a')",
                [],
            )
            .is_err());

        init_schema(&conn).unwrap();
        init_schema(&conn).unwrap(); // idempotent

        let rows: Vec<(i64, String, String, String, String)> = conn
            .prepare("SELECT id, kind, payload, status, reason FROM drive_requests ORDER BY id")
            .unwrap()
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                (
                    1,
                    "send".into(),
                    r#"{"text":"hi"}"#.into(),
                    "applied".into(),
                    "".into()
                ),
                (
                    2,
                    "reset".into(),
                    "{}".into(),
                    "refused".into(),
                    "busy".into()
                ),
            ]
        );
        // `wake` is accepted now, and the purged id 3 is not reused.
        conn.execute(
            "INSERT INTO drive_requests (kind, worktree, requested_by) VALUES ('wake', 'b', 'a')",
            [],
        )
        .unwrap();
        assert_eq!(conn.last_insert_rowid(), 4);
        // Unknown kinds are still rejected, and the index and column are back.
        assert!(conn
            .execute(
                "INSERT INTO drive_requests (kind, worktree, requested_by) VALUES ('nap', 'b', 'a')",
                [],
            )
            .is_err());
        let has_index: bool = conn
            .prepare(
                "SELECT 1 FROM sqlite_master WHERE type = 'index'                  AND name = 'idx_drive_requests_status'",
            )
            .unwrap()
            .exists([])
            .unwrap();
        assert!(has_index);
        for col in [
            "confirm_started_at",
            "seen_at",
            "wait_reason",
            "wait_reason_at",
        ] {
            assert!(
                column_exists(&conn, "drive_requests", col).unwrap(),
                "{col}"
            );
        }
        let leftover: bool = conn
            .prepare("SELECT 1 FROM sqlite_master WHERE name = 'drive_requests_new'")
            .unwrap()
            .exists([])
            .unwrap();
        assert!(!leftover);
    }

    /// A throwaway on-disk DB so multiple actors (worktrees) can share it.
    /// (`:memory:` is per-connection, so it can't model two worktrees.)
    struct TempDb {
        path: PathBuf,
    }
    impl TempDb {
        fn new() -> TempDb {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let mut path = std::env::temp_dir();
            path.push(format!(
                "keitora-sqlbackend-test-{}-{}.db",
                std::process::id(),
                n
            ));
            let td = TempDb { path };
            td.cleanup_files();
            td
        }
        fn open(&self) -> SqliteBackend {
            SqliteBackend::open(self.path.to_str().unwrap()).unwrap()
        }
        fn cleanup_files(&self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{}", self.path.display(), suffix));
            }
        }
    }
    impl Drop for TempDb {
        fn drop(&mut self) {
            self.cleanup_files();
        }
    }

    #[tokio::test]
    async fn consistency_is_strong() {
        let db = TempDb::new();
        let b = db.open();
        assert!(matches!(b.consistency(), Consistency::Strong));
    }

    #[tokio::test]
    async fn create_get_round_trip() {
        let db = TempDb::new();
        let b = db.open();
        let task = b
            .create(
                "alice",
                "hello",
                "world",
                "high",
                &["x".into(), "y".into()],
                None,
            )
            .await
            .unwrap();
        assert_eq!(task.title, "hello");
        assert_eq!(task.description, "world");
        assert_eq!(task.priority, "high");
        assert_eq!(task.status, "open");
        assert_eq!(task.created_by.as_deref(), Some("alice"));
        assert_eq!(task.tags, vec!["x".to_string(), "y".to_string()]);

        let got = b.get(task.id).await.unwrap().unwrap();
        assert_eq!(got.task.id, task.id);
        assert_eq!(got.task.created_by.as_deref(), Some("alice"));
        assert_eq!(got.task.tags, task.tags);
    }

    #[tokio::test]
    async fn claim_then_set_done_transitions() {
        let db = TempDb::new();
        let b = db.open();
        let task = b
            .create("alice", "work", "", "normal", &[], None)
            .await
            .unwrap();

        let claimed = b.claim(task.id, "alice").await.unwrap();
        assert!(
            matches!(claimed, ClaimOutcome::Claimed(_)),
            "fresh claim must be Claimed, got {claimed:?}"
        );
        let claimed = claimed.task();
        assert_eq!(claimed.status, "active");
        assert_eq!(claimed.assigned_to.as_deref(), Some("alice"));

        // Idempotent re-claim by the same actor → AlreadyYours.
        let reclaimed = b.claim(task.id, "alice").await.unwrap();
        assert!(
            matches!(reclaimed, ClaimOutcome::AlreadyYours(_)),
            "same-actor re-claim must be AlreadyYours, got {reclaimed:?}"
        );

        let outcome = b.set_done(task.id, "alice").await.unwrap();
        assert_eq!(outcome.task.status, "done");
        assert!(outcome.unblocked.is_empty());
    }

    #[tokio::test]
    async fn claim_returns_conflict_on_wrong_actor() {
        // Two actors sharing the same on-disk DB — a Strong-tier exclusivity check.
        let db = TempDb::new();
        let a = db.open();
        let task = a
            .create("alice", "contended", "", "normal", &[], None)
            .await
            .unwrap();
        a.claim(task.id, "alice").await.unwrap();

        let b = db.open();
        let err = b.claim(task.id, "bob").await.unwrap_err();
        assert!(matches!(err, BackendError::Conflict(_)), "got {err:?}");
    }

    #[tokio::test]
    async fn missing_task_is_not_found() {
        let db = TempDb::new();
        let b = db.open();
        let err = b.claim(999, "alice").await.unwrap_err();
        assert!(matches!(err, BackendError::NotFound(999)), "got {err:?}");
    }

    #[tokio::test]
    async fn dispatch_reserve_default_reserves_fresh_open_task() {
        // The provided default (sqlite inherits it): a fresh open task reserves to
        // the worktree and carries the post-assign Task.
        let db = TempDb::new();
        let b = db.open();
        let task = b
            .create("alice", "fresh", "", "normal", &[], None)
            .await
            .unwrap();

        let outcome = b
            .dispatch_reserve(task.id, "keitora", "feng")
            .await
            .unwrap();
        match outcome {
            crate::ReserveOutcome::Reserved(t) => {
                assert_eq!(t.id, task.id);
                assert_eq!(t.status, "open", "reserve leaves status open");
                assert_eq!(t.assigned_to.as_deref(), Some("feng"));
            }
            other => panic!("expected Reserved, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_reserve_default_guards_already_dispatched() {
        // status=open + assigned=worktree + latest decision="dispatched" → the
        // idempotency guard fires and NO new reserve write happens.
        let db = TempDb::new();
        let b = db.open();
        let task = b
            .create("alice", "guarded", "", "normal", &[], None)
            .await
            .unwrap();
        b.assign(task.id, "keitora", "feng").await.unwrap();
        b.dispatch_log_add(task.id, "feng", "dispatched", "")
            .await
            .unwrap();

        let outcome = b
            .dispatch_reserve(task.id, "keitora", "feng")
            .await
            .unwrap();
        assert!(
            matches!(outcome, crate::ReserveOutcome::AlreadyDispatched),
            "expected AlreadyDispatched, got {outcome:?}"
        );
    }

    #[tokio::test]
    async fn dispatch_reserve_default_conflict_bubbles_from_assign() {
        // A terminal (done) task is ineligible for reserve: the `Conflict` from the
        // underlying `assign` must bubble up through the default.
        let db = TempDb::new();
        let b = db.open();
        let task = b
            .create("alice", "terminal", "", "normal", &[], None)
            .await
            .unwrap();
        b.claim(task.id, "keitora").await.unwrap();
        b.set_done(task.id, "keitora").await.unwrap();

        let err = b
            .dispatch_reserve(task.id, "keitora", "feng")
            .await
            .unwrap_err();
        assert!(matches!(err, BackendError::Conflict(_)), "got {err:?}");
    }

    #[tokio::test]
    async fn board_snapshot_default_equals_list_plus_reservations() {
        // The provided default sequences `list` + `dispatched_reservations`; the
        // result must equal calling the two primitives directly.
        let db = TempDb::new();
        let b = db.open();
        let open = b
            .create("alice", "open-one", "", "normal", &[], None)
            .await
            .unwrap();
        // A dispatched-and-reserved task so `reservations` is non-empty.
        let reserved = b
            .create("alice", "reserved-one", "", "normal", &[], None)
            .await
            .unwrap();
        b.assign(reserved.id, "keitora", "feng").await.unwrap();
        b.dispatch_log_add(reserved.id, "feng", "dispatched", "")
            .await
            .unwrap();

        let filter = ListFilter::default();
        let snapshot = b.board_snapshot(&filter).await.unwrap();
        let tasks = b.list(&filter).await.unwrap();
        let reservations = b.dispatched_reservations().await.unwrap();

        assert_eq!(
            snapshot.tasks.iter().map(|t| t.task.id).collect::<Vec<_>>(),
            tasks.iter().map(|t| t.task.id).collect::<Vec<_>>(),
            "snapshot tasks must equal list()"
        );
        assert_eq!(
            snapshot
                .reservations
                .iter()
                .map(|r| (r.task_id, r.worktree.clone()))
                .collect::<Vec<_>>(),
            reservations
                .iter()
                .map(|r| (r.task_id, r.worktree.clone()))
                .collect::<Vec<_>>(),
            "snapshot reservations must equal dispatched_reservations()"
        );
        // Sanity: the seeded data actually exercises both halves.
        assert!(snapshot.tasks.iter().any(|t| t.task.id == open.id));
        assert!(snapshot
            .reservations
            .iter()
            .any(|r| r.task_id == reserved.id && r.worktree == "feng"));
    }
}
