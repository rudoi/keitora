//! The start record: which process a start spawned, written to the server's home right after
//! the spawn. A Mac server too busy to answer its socket looks like a dead one's leftover
//! file; the record says whether the process is still there.
//!
//! It only ever causes a refusal. It never shows that a process is ours, so it never permits
//! an adopt, a stop or a kill.

use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::server::isolation::{ProcessFacts, ProcessId};

/// The record's file name in the server's home.
pub const FILE: &str = "server-start.json";
/// The largest record read, in bytes.
pub const MAX: u64 = 4 * 1024;
const VERSION: u32 = 1;

/// Where the record of the server in `home` is.
pub fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The record's text.
#[derive(Serialize, Deserialize)]
struct Text {
    version: u32,
    pid: u32,
    start_time: u64,
}

/// What a read of the record found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// There is no record.
    None,
    /// It names this process.
    Names(ProcessId),
    /// Something is there that can't be trusted, and why.
    Bad(String),
}

impl Record {
    /// The record as read from its file.
    pub fn of(read: io::Result<String>) -> Record {
        match read {
            Ok(text) => parse(&text).map_or_else(Record::Bad, Record::Names),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Record::None,
            Err(e) => Record::Bad(e.to_string()),
        }
    }
}

/// The text that names `id`.
pub fn text(id: ProcessId) -> String {
    let t = Text {
        version: VERSION,
        pid: id.pid,
        start_time: id.start_time,
    };
    serde_json::to_string(&t).unwrap_or_default()
}

fn parse(text: &str) -> Result<ProcessId, String> {
    let t: Text = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if t.version != VERSION {
        return Err(format!("unknown version {}", t.version));
    }
    if t.pid <= 1 || t.start_time == 0 {
        return Err("it names no process".into());
    }
    Ok(ProcessId {
        pid: t.pid,
        start_time: t.start_time,
    })
}

/// Read the plain file at `path`: a link, another kind of file and one larger than [`MAX`]
/// are errors.
pub fn read_plain(path: &Path) -> io::Result<String> {
    let bad = |why: &str| Err(io::Error::other(why.to_string()));
    if !std::fs::symlink_metadata(path)?.file_type().is_file() {
        return bad("it is not a plain file");
    }
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Never through a link, and never waiting on a pipe put there meanwhile.
        open.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = open.open(path)?;
    if !file.metadata()?.is_file() {
        return bad("it is not a plain file");
    }
    let mut text = String::new();
    file.take(MAX + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX {
        return bad("it is too large");
    }
    Ok(text)
}

/// Whether the record leaves room for a new server: it names nothing, or a process that is
/// certainly gone. `process` gives a PID's facts (`None`: gone). An error says which process
/// may still be there.
pub fn clear(record: &Record, process: impl Fn(u32) -> Option<ProcessFacts>) -> Result<(), String> {
    match record {
        Record::None => Ok(()),
        Record::Bad(why) => Err(format!(
            "a terminal server may still be running: its start record can't be read ({why})"
        )),
        Record::Names(id) => match process(id.pid).filter(|f| f.alive) {
            None => Ok(()),
            Some(f) if f.start_time != 0 && f.start_time != id.start_time => Ok(()),
            Some(_) => Err(format!(
                "a terminal server (process {}) may still be running but doesn't answer",
                id.pid
            )),
        },
    }
}

/// Whether the record speaks against `id` being the home's server: it must name `id`, or be
/// clear ([`clear`]) and so say nothing.
pub fn agrees(
    record: &Record,
    id: ProcessId,
    process: impl Fn(u32) -> Option<ProcessFacts>,
) -> Result<(), String> {
    match record {
        Record::Names(r) if *r == id => Ok(()),
        r => clear(r, process),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: ProcessId = ProcessId {
        pid: 4242,
        start_time: 77,
    };

    fn alive(start_time: u64) -> Option<ProcessFacts> {
        Some(ProcessFacts {
            alive: true,
            image: "/a/keitora-herdr".into(),
            start_time,
            uid: Some(501),
        })
    }

    #[test]
    fn a_record_reads_back_as_the_process_it_names() {
        assert_eq!(Record::of(Ok(text(ID))), Record::Names(ID));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text(ID)).unwrap(),
            serde_json::json!({"version": 1, "pid": 4242, "start_time": 77})
        );
        assert_eq!(path(Path::new("h")), Path::new("h").join(FILE));
    }

    #[test]
    fn no_record_and_one_of_a_process_that_is_gone_or_another_one_are_clear() {
        assert_eq!(clear(&Record::None, |_| panic!("not asked")), Ok(()));
        let names = Record::Names(ID);
        assert_eq!(clear(&names, |_| None), Ok(()), "gone");
        let dead = |_| alive(77).map(|f| ProcessFacts { alive: false, ..f });
        assert_eq!(clear(&names, dead), Ok(()), "ended");
        assert_eq!(clear(&names, |_| alive(78)), Ok(()), "a reused PID");
    }

    #[test]
    fn a_record_of_a_live_or_unreadable_process_is_not_clear() {
        let names = Record::Names(ID);
        for start in [77, 0] {
            assert_eq!(
                clear(&names, |pid| {
                    assert_eq!(pid, 4242);
                    alive(start)
                }),
                Err(
                    "a terminal server (process 4242) may still be running but doesn't answer"
                        .into()
                ),
                "{start}"
            );
        }
    }

    #[test]
    fn a_record_that_cant_be_trusted_is_not_clear() {
        for bad in [
            "",
            "{",
            "[]",
            "4242",
            r#"{"pid":4242,"start_time":77}"#,
            r#"{"version":2,"pid":4242,"start_time":77}"#,
            r#"{"version":1,"pid":0,"start_time":77}"#,
            r#"{"version":1,"pid":1,"start_time":77}"#,
            r#"{"version":1,"pid":-4242,"start_time":77}"#,
            r#"{"version":1,"pid":4242,"start_time":0}"#,
            r#"{"version":1,"pid":4242}"#,
        ] {
            let r = Record::of(Ok(bad.into()));
            assert!(matches!(r, Record::Bad(_)), "{bad}: {r:?}");
            assert!(clear(&r, |_| None).is_err(), "{bad}");
            assert!(agrees(&r, ID, |_| None).is_err(), "{bad}");
        }
        let unreadable = Record::of(Err(io::ErrorKind::PermissionDenied.into()));
        assert!(clear(&unreadable, |_| None).is_err());
        assert_eq!(
            Record::of(Err(io::ErrorKind::NotFound.into())),
            Record::None
        );
    }

    #[test]
    fn a_record_of_another_live_process_speaks_against_a_server() {
        let names = Record::Names(ID);
        let other = ProcessId {
            pid: 5000,
            start_time: 77,
        };
        assert_eq!(agrees(&names, ID, |_| panic!("not asked")), Ok(()));
        assert_eq!(agrees(&Record::None, other, |_| None), Ok(()));
        assert!(agrees(&names, other, |_| alive(77)).is_err());
        // A clear record says nothing.
        assert_eq!(agrees(&names, other, |_| None), Ok(()));
        assert_eq!(agrees(&names, other, |_| alive(90)), Ok(()));
        // The same PID at another start.
        let again = ProcessId {
            start_time: 78,
            ..ID
        };
        assert!(agrees(&names, again, |_| alive(77)).is_err());
    }

    #[test]
    fn only_a_small_plain_file_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        let f = path(tmp.path());
        assert_eq!(Record::of(read_plain(&f)), Record::None);
        std::fs::write(&f, text(ID)).unwrap();
        assert_eq!(Record::of(read_plain(&f)), Record::Names(ID));
        // Padded past the cap, the same text is refused.
        let padded = |len: usize| format!("{}{}", text(ID), " ".repeat(len - text(ID).len()));
        std::fs::write(&f, padded(MAX as usize)).unwrap();
        assert_eq!(Record::of(read_plain(&f)), Record::Names(ID));
        std::fs::write(&f, padded(MAX as usize + 1)).unwrap();
        assert!(matches!(Record::of(read_plain(&f)), Record::Bad(_)));
        std::fs::write(&f, b"\xff\xfe").unwrap();
        assert!(matches!(Record::of(read_plain(&f)), Record::Bad(_)));
        std::fs::remove_file(&f).unwrap();
        std::fs::create_dir(&f).unwrap();
        assert!(matches!(Record::of(read_plain(&f)), Record::Bad(_)));
    }

    #[cfg(unix)]
    #[test]
    fn a_record_behind_a_link_is_not_read() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        std::fs::write(&real, text(ID)).unwrap();
        let f = path(tmp.path());
        std::os::unix::fs::symlink(&real, &f).unwrap();
        assert!(matches!(Record::of(read_plain(&f)), Record::Bad(_)));
        std::fs::remove_file(&real).unwrap();
        // A dangling link is not "no record".
        assert!(matches!(Record::of(read_plain(&f)), Record::Bad(_)));
    }
}
