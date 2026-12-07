//! Process environment for tests that must exercise a resolver of a per-user path
//! (`resolve`, the CLI's roots, …): one process-wide lock, and every
//! change undone on drop, also when the test fails.
//!
//! Prefer passing paths explicitly; reach for this only to test the resolution itself.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// A throwaway on-disk task DB (not `:memory:`, which is per-connection, so a
/// two-connection test needs a file), deleted on drop.
#[cfg(test)]
pub(crate) struct TempDb {
    _dir: tempfile::TempDir,
    pub(crate) path: String,
}

#[cfg(test)]
impl TempDb {
    pub(crate) fn new() -> TempDb {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks.db").to_str().unwrap().to_string();
        TempDb { _dir: dir, path }
    }

    /// A new connection to the DB.
    pub(crate) fn open(&self) -> crate::LocalStore {
        crate::LocalStore::open(&self.path).unwrap()
    }
}

/// Holds the process-wide env lock; sets and removes env vars, restoring each on drop.
pub struct EnvOverride {
    saved: Vec<(OsString, Option<OsString>)>,
    dirs: Vec<tempfile::TempDir>,
    _lock: MutexGuard<'static, ()>,
}

impl EnvOverride {
    /// Take the process-wide env lock (tolerating a poisoned one: a failed test
    /// already restored what it changed).
    pub fn lock() -> Self {
        // What the process inherited is read before any test changes it.
        crate::live_guard::inherited();
        EnvOverride {
            saved: Vec::new(),
            dirs: Vec::new(),
            _lock: ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner()),
        }
    }

    /// Set `var` to `value` until drop.
    pub fn set(&mut self, var: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Self {
        self.save(var.as_ref());
        std::env::set_var(var, value);
        self
    }

    /// Remove `var` until drop.
    pub fn remove(&mut self, var: impl AsRef<OsStr>) -> &mut Self {
        self.save(var.as_ref());
        std::env::remove_var(var);
        self
    }

    /// [`Self::lock`] with Keitora's home and the config home each on a fresh temp dir:
    /// for a test whose code resolves a default under either.
    pub fn isolated() -> Self {
        let mut env = Self::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        env.temp_dir_for(crate::CONFIG_HOME_ENV);
        env
    }

    /// Point `var` at a fresh, empty temp dir (deleted on drop) and return it.
    pub fn temp_dir_for(&mut self, var: impl AsRef<OsStr>) -> PathBuf {
        let dir = tempfile::TempDir::new().expect("a temp dir");
        let path = dir.path().to_path_buf();
        self.dirs.push(dir);
        self.set(var, &path);
        path
    }

    fn save(&mut self, var: &OsStr) {
        if !self.saved.iter().any(|(v, _)| v == var) {
            self.saved.push((var.to_owned(), std::env::var_os(var)));
        }
    }
}

/// Set `var` to `value` for the rest of the process, without the lock: for a test
/// binary that pins its environment once, before any test resolves a path (the live-path
/// guard still tells this value from an inherited one).
pub fn set_for_process(var: impl AsRef<OsStr>, value: impl AsRef<OsStr>) {
    crate::live_guard::inherited();
    std::env::set_var(var, value);
}

impl Drop for EnvOverride {
    fn drop(&mut self) {
        for (var, prev) in self.saved.drain(..).rev() {
            match prev {
                Some(v) => std::env::set_var(&var, v),
                None => std::env::remove_var(&var),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VAR: &str = "KEITORA_TEST_ENV_PROBE";

    #[test]
    fn changes_are_undone_on_drop() {
        let mut outer = EnvOverride::lock();
        outer.set(VAR, "before");
        drop(outer);
        assert_eq!(std::env::var_os(VAR), None, "an unset var is removed again");

        let mut env = EnvOverride::lock();
        env.set(VAR, "a").set(VAR, "b");
        let dir = env.temp_dir_for("KEITORA_TEST_ENV_DIR");
        assert_eq!(std::env::var(VAR).unwrap(), "b");
        assert!(dir.is_dir());
        drop(env);
        assert_eq!(std::env::var_os(VAR), None);
        assert_eq!(std::env::var_os("KEITORA_TEST_ENV_DIR"), None);
        assert!(!dir.exists(), "the temp dir goes with the override");
    }
}
