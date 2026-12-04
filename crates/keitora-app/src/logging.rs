//! The app logger: `env_logger` to stderr, teed to a rotating file.
//!
//! A release build has no console, so stderr alone leaves nothing to read after a crash.
//! [`init`] keeps `env_logger`'s filtering and stderr output (`KEITORA_LOG`, default
//! `warn,keitora=info`) and also appends every record it lets through to the run's log file.
//! Records on the `lifecycle` target always reach the file, whatever the filter says.
//!
//! The file lives in `logs/` beside the run's state file, never in the live Keitora home,
//! and only the run holding the single-instance lock writes it (`shell::plan` picks it,
//! [`file_name`] names it), so two apps never rotate one file. Screenshot, perf and smoke
//! runs, and the rail-only view, log to stderr only.
//!
//! The file sink is best-effort: each record is one unbuffered `write_all` of a whole line
//! (a record is complete or absent, nothing sits in a buffer when the process aborts), and
//! every I/O error is swallowed. Rotation is size-based: `<name>` -> `<name>.1` (newest)
//! ... `<name>.4` (oldest).

use std::cell::Cell;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use keitora_core::run::Knobs;
use log::{Level, LevelFilter, Log, Metadata, Record};

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
const KEEP_ROTATED: usize = 4;
/// `log` target used by lifecycle records (always written to the file).
const LIFECYCLE_TARGET: &str = "lifecycle";
/// Keitora's own crates at info; GPUI and the rest only when they warn.
const DEFAULT_FILTER: &str = "warn,keitora=info";
/// The log folder's name beside the state file.
pub const LOGS_DIR: &str = "logs";

/// After a failed rotation, keep appending and retry only once this many more bytes have
/// been written, so a stuck rename cannot cost a syscall per line.
const ROTATE_RETRY_BYTES: u64 = 256 * 1024;

/// The log file's name: `live` on the user's real projects, and `build` (a development
/// build's key) when the folder is the installed app's own, so a development build never
/// rotates the installed app's file or another build's.
pub fn file_name(live: bool, build: Option<&str>) -> String {
    let mut name = "keitora-app".to_string();
    if let Some(build) = build {
        let _ = write!(name, "-dev-{build}");
    }
    if live {
        name.push_str("-live");
    }
    name.push_str(".log");
    name
}

/// One file line: `{ts} {LEVEL:<5} [{target}] {message}\n`. Embedded `\r` / `\n` in the
/// message become the two characters `\r` / `\n`, so a record is always exactly one line.
fn format_line(ts: &str, level: Level, target: &str, message: &str) -> String {
    let message = message.replace('\r', "\\r").replace('\n', "\\n");
    format!("{ts} {:<5} [{target}] {message}\n", level.as_str())
}

/// Append-only log file with size-based rotation.
struct RotatingFile {
    path: PathBuf,
    file: File,
    written: u64,
    max_bytes: u64,
    keep: usize,
    /// `written` must reach this before rotation is attempted again (0 = no failed
    /// rotation pending).
    next_retry_at: u64,
}

impl RotatingFile {
    /// Open (creating its folder) the log file for append. A file already at or over the
    /// cap is rotated first. `keep` is at least 1.
    fn open(path: &Path, max_bytes: u64, keep: usize) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = open_append(path)?;
        let written = file.metadata().map(|m| m.len()).unwrap_or(0);
        let mut rf = RotatingFile {
            path: path.to_path_buf(),
            file,
            written,
            max_bytes,
            keep: keep.max(1),
            next_retry_at: 0,
        };
        if rf.written >= rf.max_bytes {
            rf.rotate();
        }
        Ok(rf)
    }

    /// Append one whole line, rotating first when it would push the file past the cap.
    fn write_line(&mut self, line: &str) -> std::io::Result<()> {
        let len = line.len() as u64;
        if self.written > 0
            && self.written.saturating_add(len) > self.max_bytes
            && self.written >= self.next_retry_at
        {
            self.rotate();
        }
        self.file.write_all(line.as_bytes())?;
        self.written = self.written.saturating_add(len);
        Ok(())
    }

    fn rotated_path(&self, n: usize) -> PathBuf {
        let mut p = OsString::from(self.path.as_os_str());
        p.push(format!(".{n}"));
        PathBuf::from(p)
    }

    fn rotate(&mut self) {
        match self.try_rotate() {
            Ok(()) => self.next_retry_at = 0,
            Err(_) => self.next_retry_at = self.written.saturating_add(ROTATE_RETRY_BYTES),
        }
    }

    /// Shift the older files up one slot, then move the current file to `.1`. A shift that
    /// fails (a file held open elsewhere) gives up before anything is overwritten.
    fn try_rotate(&mut self) -> std::io::Result<()> {
        let _ = std::fs::remove_file(self.rotated_path(self.keep));
        for n in (1..self.keep).rev() {
            let from = self.rotated_path(n);
            if from.exists() {
                std::fs::rename(&from, self.rotated_path(n + 1))?;
            }
        }
        let first = self.rotated_path(1);
        if first.exists() {
            return Err(std::io::Error::other(
                "the newest rotated log is still there",
            ));
        }
        std::fs::rename(&self.path, &first)?;
        match open_append(&self.path) {
            Ok(file) => {
                self.file = file;
                self.written = self.file.metadata().map(|m| m.len()).unwrap_or(0);
                Ok(())
            }
            Err(e) => {
                // Put the file back rather than keep writing into `.1`, which the next
                // rotation would shift away and in time delete.
                let _ = std::fs::rename(&first, &self.path);
                Err(e)
            }
        }
    }
}

fn open_append(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

thread_local! {
    /// This thread is inside a file write (holds the file's lock).
    static WRITING: Cell<bool> = const { Cell::new(false) };
}

/// `env_logger` for stderr and filtering, teed to the rotating file.
struct AppLogger {
    inner: env_logger::Logger,
    file: Option<Mutex<RotatingFile>>,
}

impl AppLogger {
    fn write_file(&self, record: &Record) {
        let Some(file) = &self.file else {
            return;
        };
        // A panic raised while this thread holds the lock would deadlock on it: skip that
        // one record. Any other thread's panic waits its turn and is written.
        if WRITING.with(Cell::get) {
            return;
        }
        let ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let line = format_line(
            &ts,
            record.level(),
            record.target(),
            &record.args().to_string(),
        );
        // A poisoned lock means another thread panicked mid-write: write anyway, the
        // file only ever holds whole lines.
        let mut f = file.lock().unwrap_or_else(|e| e.into_inner());
        WRITING.with(|w| w.set(true));
        let _ = f.write_line(&line);
        WRITING.with(|w| w.set(false));
    }
}

fn is_lifecycle(target: &str, level: Level) -> bool {
    target == LIFECYCLE_TARGET && level <= Level::Info
}

impl Log for AppLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        self.inner.enabled(metadata) || is_lifecycle(metadata.target(), metadata.level())
    }

    fn log(&self, record: &Record) {
        let matches = self.inner.matches(record);
        if matches {
            self.inner.log(record);
        }
        if matches || is_lifecycle(record.target(), record.level()) {
            self.write_file(record);
        }
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

/// The stderr logger as the Run settings' knobs ask: their filter (the app's own variable,
/// so a `RUST_LOG` meant for other tools doesn't fill the installed app's files), else
/// [`DEFAULT_FILTER`], and their colour choice. Nothing here reads the environment.
fn builder(knobs: &Knobs) -> env_logger::Builder {
    let mut b = env_logger::Builder::new();
    b.parse_filters(knobs.log_filter.as_deref().unwrap_or(DEFAULT_FILTER));
    if let Some(style) = knobs.log_style.as_deref() {
        b.parse_write_style(style);
    }
    b
}

/// Install the app logger and the panic hook, and record the start. Never fails: if the
/// log file can't be opened the app logs to stderr only, and says so on stderr and in the
/// start record.
pub fn init(file: Option<&Path>, mode: &str, view: &str, knobs: &Knobs) {
    let inner = builder(knobs).build();
    let (sink, log_file) =
        match file.map(|f| (f, RotatingFile::open(f, MAX_LOG_BYTES, KEEP_ROTATED))) {
            Some((f, Ok(rf))) => (Some(Mutex::new(rf)), f.display().to_string()),
            Some((f, Err(e))) => {
                eprintln!("keitora-app: no log file ({}): {e}", f.display());
                (None, "none".to_string())
            }
            None => (None, "none".to_string()),
        };
    // At least Info, so lifecycle records pass the global gate under a `warn` filter.
    log::set_max_level(inner.filter().max(LevelFilter::Info));
    let _ = log::set_boxed_logger(Box::new(AppLogger { inner, file: sink }));

    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!(target: LIFECYCLE_TARGET, "panic: {info}");
        prev(info);
    }));

    lifecycle(
        "start",
        &[
            ("version", crate::shell::identity::VERSION),
            ("pid", &std::process::id().to_string()),
            ("mode", mode),
            ("view", view),
            ("log_file", &log_file),
        ],
    );
}

/// One lifecycle record: `event` and its `key=value` fields.
pub fn lifecycle(event: &str, fields: &[(&str, &str)]) {
    log::info!(target: LIFECYCLE_TARGET, "{}", lifecycle_line(event, fields));
}

/// `event k=v …`: a value of plain characters (letters, digits, `.`, `_`, `-`, `:`, `/`)
/// stays bare; any other is quoted and escaped as a Rust string, so a field never splits.
fn lifecycle_line(event: &str, fields: &[(&str, &str)]) -> String {
    let mut line = event.to_string();
    for (k, v) in fields {
        let bare = !v.is_empty()
            && v.chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-_:/".contains(c));
        if bare {
            let _ = write!(line, " {k}={v}");
        } else {
            let _ = write!(line, " {k}={v:?}");
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(dir: &Path, name: &str) -> String {
        std::fs::read_to_string(dir.join(name)).unwrap_or_default()
    }

    /// Highest `line N` number in a file's contents.
    fn last_line_no(text: &str) -> u32 {
        text.lines()
            .filter_map(|l| l.strip_prefix("line ")?.trim().parse().ok())
            .max()
            .expect("file has numbered lines")
    }

    #[test]
    fn the_file_is_named_for_the_mode_and_a_development_build() {
        assert_eq!(file_name(false, None), "keitora-app.log");
        assert_eq!(file_name(true, None), "keitora-app-live.log");
        assert_eq!(
            file_name(false, Some("0a1b2c3d")),
            "keitora-app-dev-0a1b2c3d.log"
        );
        assert_eq!(
            file_name(true, Some("0a1b2c3d")),
            "keitora-app-dev-0a1b2c3d-live.log"
        );
    }

    #[test]
    fn the_default_filter_keeps_keitora_at_info_and_the_rest_at_warn() {
        let f = env_logger::Builder::new()
            .parse_filters(DEFAULT_FILTER)
            .build();
        let m = |target: &str, level| {
            f.enabled(&Metadata::builder().target(target).level(level).build())
        };
        assert!(m("keitora_app::focus", Level::Info));
        assert!(m("keitora_core::server", Level::Info));
        assert!(!m("keitora_app::focus", Level::Debug));
        assert!(!m("gpui::window", Level::Info));
        assert!(m("gpui::window", Level::Warn));
    }

    #[test]
    fn the_log_filter_comes_from_the_settings_not_the_environment() {
        let enabled = |f: &env_logger::Logger, target: &str, level| {
            f.enabled(&Metadata::builder().target(target).level(level).build())
        };
        let debug = Knobs {
            log_filter: Some("debug".into()),
            ..Knobs::default()
        };
        let f = builder(&debug).build();
        assert!(enabled(&f, "gpui::window", Level::Debug));
        // No knob: the default, whatever the process environment holds.
        let f = builder(&Knobs::default()).build();
        assert!(enabled(&f, "keitora_app::focus", Level::Info));
        assert!(!enabled(&f, "keitora_app::focus", Level::Debug));
    }

    #[test]
    fn lifecycle_records_are_one_line_with_fields_that_never_split() {
        assert_eq!(
            lifecycle_line(
                "start",
                &[("pid", "7"), ("log_file", "/d/logs/keitora-app.log")]
            ),
            "start pid=7 log_file=/d/logs/keitora-app.log"
        );
        // A Windows path, a space, a tab or a quote is quoted the same way every time.
        assert_eq!(
            lifecycle_line("start", &[("log_file", r"C:\Users\x\logs")]),
            r#"start log_file="C:\\Users\\x\\logs""#
        );
        assert_eq!(
            lifecycle_line(
                "real_projects_fallback",
                &[("reason", "no \"home\"\there\n"), ("e", "")]
            ),
            r#"real_projects_fallback reason="no \"home\"\there\n" e="""#
        );
    }

    #[test]
    fn format_line_golden() {
        assert_eq!(
            format_line(
                "2026-10-05T08:03:19.123Z",
                Level::Info,
                "lifecycle",
                "event=x"
            ),
            "2026-10-05T08:03:19.123Z INFO  [lifecycle] event=x\n"
        );
        assert_eq!(
            format_line("t", Level::Error, "a::b", "boom"),
            "t ERROR [a::b] boom\n"
        );
    }

    #[test]
    fn format_line_escapes_embedded_newlines() {
        let line = format_line("t", Level::Warn, "x", "one\ntwo\r\nthree");
        assert_eq!(line, "t WARN  [x] one\\ntwo\\r\\nthree\n");
        assert_eq!(line.matches('\n').count(), 1);
    }

    #[test]
    fn rotating_file_rotates_and_keeps_bounded_history() {
        let tmp = tempfile::tempdir().unwrap();
        let mut f = RotatingFile::open(&tmp.path().join("app.log"), 64, 2).unwrap();
        for i in 0..40 {
            f.write_line(&format!("line {i:02}\n")).unwrap();
        }
        drop(f);
        let dir = tmp.path();
        assert!(dir.join("app.log").exists());
        assert!(dir.join("app.log.1").exists());
        assert!(dir.join("app.log.2").exists());
        assert!(!dir.join("app.log.3").exists());
        let current = read(dir, "app.log");
        assert!(current.contains("line 39"), "newest line in current file");
        let one = last_line_no(&read(dir, "app.log.1"));
        let two = last_line_no(&read(dir, "app.log.2"));
        assert!(last_line_no(&current) > one);
        assert!(one > two, ".1 is newer than .2");
        for name in ["app.log", "app.log.1", "app.log.2"] {
            assert!(std::fs::metadata(dir.join(name)).unwrap().len() <= 64);
        }
    }

    #[test]
    fn rotating_file_rotates_an_oversized_file_at_open() {
        let tmp = tempfile::tempdir().unwrap();
        let old = "x".repeat(100);
        std::fs::write(tmp.path().join("app.log"), &old).unwrap();
        drop(RotatingFile::open(&tmp.path().join("app.log"), 64, 2).unwrap());
        assert_eq!(read(tmp.path(), "app.log.1"), old);
        assert_eq!(read(tmp.path(), "app.log"), "");
    }

    #[test]
    fn a_failed_rotation_keeps_appending_and_waits_before_retrying() {
        let tmp = tempfile::tempdir().unwrap();
        let mut f = RotatingFile::open(&tmp.path().join("app.log"), 16, 1).unwrap();
        // A folder where `.1` would go makes the rotation fail.
        std::fs::create_dir(tmp.path().join("app.log.1")).unwrap();
        std::fs::write(tmp.path().join("app.log.1").join("keep"), "x").unwrap();
        for i in 0..4 {
            f.write_line(&format!("line {i:02}\n")).unwrap();
        }
        // The third line found the file full and the rotation failing; the fourth waited.
        assert_eq!(f.next_retry_at, 16 + ROTATE_RETRY_BYTES);
        assert_eq!(read(tmp.path(), "app.log").lines().count(), 4);
    }

    #[test]
    fn a_shift_that_fails_never_overwrites_the_newest_rotated_log() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("app.log.1"), "line 01\n").unwrap();
        std::fs::write(dir.join("app.log.2"), "line 00\n").unwrap();
        // `.3` is a folder holding a file: `.2` can't move there.
        std::fs::create_dir(dir.join("app.log.3")).unwrap();
        std::fs::write(dir.join("app.log.3").join("keep"), "x").unwrap();
        let mut f = RotatingFile::open(&dir.join("app.log"), 16, 3).unwrap();
        for i in 2..6 {
            f.write_line(&format!("line {i:02}\n")).unwrap();
        }
        assert_eq!(read(dir, "app.log.1"), "line 01\n");
        assert_eq!(read(dir, "app.log.2"), "line 00\n");
        assert_eq!(read(dir, "app.log").lines().count(), 4);
    }

    #[test]
    fn rotating_file_open_fails_under_a_regular_file() {
        let tmp = tempfile::tempdir().unwrap();
        let blocker = tmp.path().join("not-a-dir");
        std::fs::write(&blocker, "x").unwrap();
        assert!(RotatingFile::open(&blocker.join("logs").join("app.log"), 64, 2).is_err());
    }

    fn logger(dir: &Path, filter: LevelFilter) -> AppLogger {
        AppLogger {
            inner: env_logger::Builder::new().filter_level(filter).build(),
            file: Some(Mutex::new(
                RotatingFile::open(&dir.join("app.log"), MAX_LOG_BYTES, KEEP_ROTATED).unwrap(),
            )),
        }
    }

    fn record(logger: &AppLogger, target: &str, level: Level, text: &str) {
        logger.log(
            &Record::builder()
                .args(format_args!("{text}"))
                .level(level)
                .target(target)
                .build(),
        );
    }

    #[test]
    fn the_logger_without_a_file_logs_without_panicking() {
        let logger = AppLogger {
            inner: env_logger::Builder::new()
                .filter_level(LevelFilter::Off)
                .build(),
            file: None,
        };
        record(&logger, LIFECYCLE_TARGET, Level::Info, "no file");
        logger.flush();
    }

    #[test]
    fn lifecycle_records_reach_the_file_despite_the_filter() {
        let tmp = tempfile::tempdir().unwrap();
        let logger = logger(tmp.path(), LevelFilter::Warn);
        record(&logger, LIFECYCLE_TARGET, Level::Info, "event=kept");
        record(
            &logger,
            "keitora_app::focus",
            Level::Info,
            "plain info dropped",
        );
        drop(logger);
        let text = read(tmp.path(), "app.log");
        assert!(text.contains("INFO  [lifecycle] event=kept"), "{text}");
        assert!(!text.contains("plain info dropped"), "{text}");
        assert_eq!(text.lines().count(), 1);
    }

    #[test]
    fn a_record_from_another_thread_waits_for_the_lock_and_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let logger = std::sync::Arc::new(logger(tmp.path(), LevelFilter::Off));
        let held = logger.file.as_ref().unwrap().lock().unwrap();
        let other = std::sync::Arc::clone(&logger);
        let writer = std::thread::spawn(move || {
            record(&other, LIFECYCLE_TARGET, Level::Error, "panic: elsewhere");
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(held);
        writer.join().unwrap();
        assert!(read(tmp.path(), "app.log").contains("panic: elsewhere"));
    }

    #[test]
    fn a_record_raised_inside_this_thread_s_own_write_is_skipped_not_deadlocked() {
        let tmp = tempfile::tempdir().unwrap();
        let logger = logger(tmp.path(), LevelFilter::Off);
        WRITING.with(|w| w.set(true));
        record(&logger, LIFECYCLE_TARGET, Level::Error, "panic: mid-write");
        WRITING.with(|w| w.set(false));
        record(&logger, LIFECYCLE_TARGET, Level::Info, "after");
        let text = read(tmp.path(), "app.log");
        assert!(
            !text.contains("mid-write") && text.contains("after"),
            "{text}"
        );
    }
}
