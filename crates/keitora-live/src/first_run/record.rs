//! The first run's own files in the data folder, and its write into the server's home: the
//! marker that makes a second start a no-op, the log every step's outcome goes to, the
//! scratch folder sources are copied into, and the desktop app's resume rows imported into
//! the run's resume store ([`DataLayout::resume_db`], unchanged in place).
//!
//! Everything here writes only under the data folder it is given; the app's first run
//! decides when it runs and what its other steps carry over.

use std::io::Write as _;
use std::path::Path;

use keitora_core::run::DataLayout;
use serde_json::Value;

/// The marker in the data folder.
pub const MARKER: &str = "first-run.json";
/// The log in the data folder.
pub const LOG: &str = "first-run.log";
/// Where sources are copied to be read, in the data folder; removed afterwards.
pub const SCRATCH: &str = "first-run-scratch";
/// The marker's format.
pub const VERSION: u64 = 1;
/// The marker's `hooks` value until the hooks were rewritten.
pub const PENDING: &str = "pending";

/// The marker, when there is a readable one. One that doesn't parse (or isn't an object)
/// counts as none, so the (re-run safe) migration runs again.
pub fn read_marker(data: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(data.join(MARKER)).ok()?;
    serde_json::from_str::<Value>(&text)
        .ok()
        .filter(Value::is_object)
}

/// Write the marker whole (a temp file, then a rename).
pub fn write_marker(data: &Path, marker: &Value) -> std::io::Result<()> {
    keitora_core::hooks::json::write_json_atomic(&data.join(MARKER), marker)
}

/// Append `line` to the log, stamped with the time; best effort.
pub fn log_line(data: &Path, line: &str) {
    let _ = std::fs::create_dir_all(data);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data.join(LOG))
    {
        let _ = writeln!(f, "{} {line}", now_secs());
    }
}

/// Seconds since the Unix epoch.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `s` followed by `; <label>: a; b` when `items` has any.
pub fn with_list(s: &mut String, label: &str, items: &[impl AsRef<str>]) {
    if !items.is_empty() {
        let items: Vec<&str> = items.iter().map(AsRef::as_ref).collect();
        s.push_str(&format!("; {label}: {}", items.join("; ")));
    }
}

/// The resume step: the desktop app's resume rows (`<keitora_home>/herdr/resume.db`) into
/// the resume store of the run on the data folder `data`, its scratch copy under
/// `scratch`. The outcome line; skipped without a desktop Keitora home or rows.
pub fn import_resume_rows(
    keitora_home: Option<&Path>,
    data: &Path,
    scratch: &Path,
) -> Result<String, String> {
    let Some(home) = keitora_home else {
        return Ok("skipped: no desktop Keitora home".into());
    };
    let source = home.join("herdr").join("resume.db");
    let herdr_home = DataLayout::new(data).herdr_home;
    match super::resume::import_resume(&source, &herdr_home, &scratch.join("resume"))? {
        None => Ok("skipped: no desktop resume rows".into()),
        Some(r) => {
            let mut s = format!("{} rows: {} imported, {} kept", r.rows, r.imported, r.kept);
            with_list(&mut s, "failed", &r.failed);
            Ok(s)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_marker_round_trips_and_an_unreadable_one_counts_as_none() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data = tmp.path().join("data");
        assert_eq!(read_marker(&data), None, "no marker yet");
        let marker = json!({ "version": VERSION, "hooks": PENDING });
        write_marker(&data, &marker).unwrap();
        assert_eq!(read_marker(&data), Some(marker));
        std::fs::write(data.join(MARKER), "[1, 2]").unwrap();
        assert_eq!(read_marker(&data), None, "not an object");
        std::fs::write(data.join(MARKER), "{broken").unwrap();
        assert_eq!(read_marker(&data), None, "not JSON");
    }

    #[test]
    fn the_log_appends_stamped_lines_and_makes_its_folder() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data = tmp.path().join("data");
        log_line(&data, "first");
        log_line(&data, "second");
        let log = std::fs::read_to_string(data.join(LOG)).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 2, "{log}");
        assert!(lines[0].ends_with(" first") && lines[1].ends_with(" second"));
        assert!(lines[0].split(' ').next().unwrap().parse::<u64>().is_ok());
    }

    #[test]
    fn a_list_is_added_only_when_it_has_items() {
        let mut s = "3 written".to_string();
        with_list(&mut s, "failed", &[] as &[&str]);
        assert_eq!(s, "3 written");
        with_list(&mut s, "failed", &["a", "b"]);
        assert_eq!(s, "3 written; failed: a; b");
    }

    #[test]
    fn resume_rows_land_in_the_runs_resume_store_and_nothing_else_is_written() {
        let tmp = tempfile::TempDir::new().unwrap();
        let desktop = tmp.path().join("desktop");
        crate::first_run::fixtures::resume_db(
            &desktop.join("herdr").join("resume.db"),
            &[("proj", "alpha", "conv-1")],
        );
        let data = tmp.path().join("data");
        let scratch = data.join(SCRATCH);
        let out = import_resume_rows(Some(&desktop), &data, &scratch).unwrap();
        assert!(out.starts_with("1 rows: 1 imported"), "{out}");
        let db = DataLayout::new(&data).resume_db;
        let store = keitora_tasks::LocalStore::open_read_only(&db.to_string_lossy()).unwrap();
        assert!(store.resume_get("proj", "alpha").unwrap().is_some());
        // A second import keeps what the store has.
        let again = import_resume_rows(Some(&desktop), &data, &scratch).unwrap();
        assert!(again.contains("0 imported, 1 kept"), "{again}");
    }

    #[test]
    fn without_a_desktop_home_or_rows_the_step_is_skipped() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data = tmp.path().join("data");
        let scratch = data.join(SCRATCH);
        assert_eq!(
            import_resume_rows(None, &data, &scratch).unwrap(),
            "skipped: no desktop Keitora home"
        );
        let empty = tmp.path().join("desktop");
        assert_eq!(
            import_resume_rows(Some(&empty), &data, &scratch).unwrap(),
            "skipped: no desktop resume rows"
        );
        assert!(!DataLayout::new(&data).resume_db.exists());
    }
}
