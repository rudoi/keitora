//! The copies made before anything is stopped: `<data>/migration-backup/<seconds>/`. Every
//! copy is read back and compared. Nothing deletes them.

use std::io;
use std::path::{Path, PathBuf};

use super::files::Files;

pub const DIR: &str = "migration-backup";
pub const KEYMAP: &str = "keymap.json";
pub const RESUME: &str = "resume.db";
pub const RESUME_WAL: &str = "resume.db-wal";
pub const PANES: &str = "panes.json";
pub const NEW_SESSIONS: &str = "new-sessions.json";
pub const NEW_RESUME: &str = "new-resume.db";

/// What to keep.
pub struct Sources<'a> {
    /// The old app's herdr folder.
    pub old_herdr: &'a Path,
    /// The new app's `sessions.json`.
    pub new_sessions: &'a Path,
    /// The old server's pane list as it answered; `None` when no server runs.
    pub panes: Option<&'a str>,
    /// Copies the new app's open resume store to a path.
    pub copy_new_resume: &'a dyn Fn(&Path) -> Result<(), String>,
}

/// Copy everything under `data` into a new folder, and give its name. `seconds` names it.
pub fn save(
    files: &dyn Files,
    data: &Path,
    seconds: u64,
    from: &Sources<'_>,
) -> Result<String, String> {
    let (name, dir) = new_folder(files, data, seconds)?;
    for (source, to) in [
        (from.old_herdr.join(KEYMAP), KEYMAP),
        (from.old_herdr.join(RESUME), RESUME),
        (from.old_herdr.join(RESUME_WAL), RESUME_WAL),
        (from.new_sessions.to_path_buf(), NEW_SESSIONS),
    ] {
        copy(files, &source, &dir.join(to))?;
    }
    if let Some(panes) = from.panes {
        write_checked(files, &dir.join(PANES), panes.as_bytes())?;
    }
    let resume = dir.join(NEW_RESUME);
    (from.copy_new_resume)(&resume)?;
    let copied = files
        .read(&resume)
        .map_err(|e| format!("{}: {e}", resume.display()))?;
    if !copied.starts_with(b"SQLite format 3\0") {
        return Err(format!("{} is no copy", resume.display()));
    }
    Ok(name)
}

fn new_folder(files: &dyn Files, data: &Path, seconds: u64) -> Result<(String, PathBuf), String> {
    // A folder of the same second is another try's.
    for n in 0..100 {
        let name = match n {
            0 => seconds.to_string(),
            n => format!("{seconds}-{n}"),
        };
        let dir = data.join(DIR).join(&name);
        match files.new_dir(&dir) {
            Ok(()) => return Ok((name, dir)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        }
    }
    Err("no free backup folder".into())
}

/// Copy `from`, unless there is nothing there.
fn copy(files: &dyn Files, from: &Path, to: &Path) -> Result<(), String> {
    match files.read(from) {
        Ok(bytes) => write_checked(files, to, &bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", from.display())),
    }
}

fn write_checked(files: &dyn Files, to: &Path, bytes: &[u8]) -> Result<(), String> {
    let failed = |e: io::Error| format!("{}: {e}", to.display());
    files.write(to, bytes).map_err(failed)?;
    match files.read(to).map_err(failed)? == bytes {
        true => Ok(()),
        false => Err(format!("{} reads back different", to.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::super::files::{testing::Failing, Disk};
    use super::*;

    struct Rig {
        dir: tempfile::TempDir,
    }

    impl Rig {
        fn new() -> Rig {
            let dir = tempfile::tempdir().unwrap();
            let old = dir.path().join("old");
            std::fs::create_dir_all(&old).unwrap();
            std::fs::create_dir_all(dir.path().join("data")).unwrap();
            for name in [KEYMAP, RESUME, RESUME_WAL] {
                std::fs::write(old.join(name), format!("old {name}")).unwrap();
            }
            std::fs::write(dir.path().join("sessions.json"), "new").unwrap();
            Rig { dir }
        }

        fn data(&self) -> PathBuf {
            self.dir.path().join("data")
        }

        fn save(&self, files: &dyn Files) -> Result<String, String> {
            save(
                files,
                &self.data(),
                100,
                &Sources {
                    old_herdr: &self.dir.path().join("old"),
                    new_sessions: &self.dir.path().join("sessions.json"),
                    panes: Some("{\"result\":{}}"),
                    copy_new_resume: &|to| {
                        std::fs::write(to, b"SQLite format 3\0rest").map_err(|e| e.to_string())
                    },
                },
            )
        }
    }

    #[test]
    fn everything_is_copied_into_a_private_folder_of_its_own() {
        let r = Rig::new();
        let name = r.save(&Disk).unwrap();
        assert_eq!(name, "100");
        let dir = r.data().join(DIR).join(name);
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        let want = [KEYMAP, NEW_RESUME, NEW_SESSIONS, PANES, RESUME, RESUME_WAL];
        assert_eq!(names, want);
        assert_eq!(std::fs::read(dir.join(KEYMAP)).unwrap(), b"old keymap.json");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&dir), mode(&dir.join(KEYMAP))), (0o700, 0o600));
        }
        // Another try in the same second never writes over it.
        assert_eq!(r.save(&Disk).unwrap(), "100-1");
    }

    #[test]
    fn files_that_do_not_exist_are_left_out() {
        let r = Rig::new();
        std::fs::remove_dir_all(r.dir.path().join("old")).unwrap();
        std::fs::remove_file(r.dir.path().join("sessions.json")).unwrap();
        let dir = r.data().join(DIR).join(r.save(&Disk).unwrap());
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 2);
    }

    /// Every file call fails once: the save always says so, and the old files stay.
    #[test]
    fn a_failure_anywhere_is_a_failure() {
        let count = Failing::at(usize::MAX);
        Rig::new().save(&count).unwrap();
        assert!(count.calls() > 8);
        for at in 0..count.calls() {
            let r = Rig::new();
            assert!(r.save(&Failing::at(at)).is_err(), "call {at}");
            let old = std::fs::read(r.dir.path().join("old").join(KEYMAP)).unwrap();
            assert_eq!(old, b"old keymap.json");
        }
    }

    #[test]
    fn a_copy_that_reads_back_different_is_refused() {
        struct Torn;
        impl Files for Torn {
            fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
                Disk.read(path)
            }
            fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
                Disk.write(path, &bytes[1..])
            }
            fn new_dir(&self, path: &Path) -> io::Result<()> {
                Disk.new_dir(path)
            }
        }
        let e = Rig::new().save(&Torn).unwrap_err();
        assert!(e.contains("reads back different"), "{e}");
    }

    #[test]
    fn a_resume_store_that_was_not_copied_is_refused() {
        let r = Rig::new();
        let old = r.dir.path().join("old");
        let sources = |copy: &dyn Fn(&Path) -> Result<(), String>| {
            let from = Sources {
                old_herdr: &old,
                new_sessions: &old.join("none"),
                panes: None,
                copy_new_resume: copy,
            };
            save(&Disk, &r.data(), 5, &from)
        };
        assert!(sources(&|_| Err("no".into())).is_err());
        assert!(sources(&|_| Ok(())).is_err(), "nothing was written");
        assert!(sources(&|p| std::fs::write(p, "x").map_err(|e| e.to_string())).is_err());
    }
}
