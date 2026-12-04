//! The file work of the move, behind a trait so a test can make any of it fail.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

pub trait Files: Send + Sync {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    /// Write `bytes` to `path` whole and synced, for this user alone: a new file beside it,
    /// renamed over it, the folder synced too.
    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
    /// A folder that didn't exist before, for this user alone.
    fn new_dir(&self, path: &Path) -> io::Result<()>;
}

/// The disk.
pub struct Disk;

fn private(options: &mut std::fs::OpenOptions) {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    #[cfg(not(unix))]
    let _ = options;
}

fn sync_dir(path: &Path) -> io::Result<()> {
    match path.parent() {
        #[cfg(unix)]
        Some(dir) => std::fs::File::open(dir)?.sync_all(),
        _ => Ok(()),
    }
}

/// Write `bytes` to `path` whole, for this user alone: a new file beside it (made fresh, 0o600
/// on Unix), synced, then renamed over it. `sync_folder`: also sync the folder after the
/// rename. On any failure the new file is removed.
pub(crate) fn replace_private(path: &Path, bytes: &[u8], sync_folder: bool) -> io::Result<()> {
    let mut name = path
        .file_name()
        .ok_or_else(|| io::Error::other("no file name"))?
        .to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temp: PathBuf = path.with_file_name(name);
    match std::fs::remove_file(&temp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let written = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        private(&mut options);
        let mut f = options.open(&temp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&temp, path)?;
        if sync_folder {
            sync_dir(path)?;
        }
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// A folder maker whose folders are for this user alone (0o700 on Unix).
pub(crate) fn private_dir_builder() -> std::fs::DirBuilder {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut dir = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
    dir
}

impl Files for Disk {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        replace_private(path, bytes, true)
    }

    fn new_dir(&self, path: &Path) -> io::Result<()> {
        let dir = private_dir_builder();
        if let Some(parent) = path.parent() {
            let _ = dir.create(parent);
        }
        dir.create(path)?;
        sync_dir(path)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// The disk, whose `at`th call (from 0) fails.
    pub(crate) struct Failing {
        at: usize,
        calls: AtomicUsize,
    }

    impl Failing {
        pub(crate) fn at(at: usize) -> Failing {
            Failing {
                at,
                calls: AtomicUsize::new(0),
            }
        }

        pub(crate) fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        fn turn(&self) -> io::Result<()> {
            match self.calls.fetch_add(1, Ordering::SeqCst) == self.at {
                true => Err(io::Error::other("disk full")),
                false => Ok(()),
            }
        }
    }

    impl Files for Failing {
        fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
            self.turn()?;
            Disk.read(path)
        }
        fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            self.turn()?;
            Disk.write(path, bytes)
        }
        fn new_dir(&self, path: &Path) -> io::Result<()> {
            self.turn()?;
            Disk.new_dir(path)
        }
    }
}
