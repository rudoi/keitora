//! Shared read-only handles on each project's `tasks.db`: one long-lived read-only
//! `LocalStore` per DB path ([`ReadStores`]), shared by the session engine's evidence, the
//! rail's drive reads, the background notifier and the drive pass. The host owns its
//! cache and drops handles of DBs that left its registry.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::locks::lock;

use keitora_tasks::LocalStore;

/// One cached read-only handle.
pub struct ReadStore {
    pub store: LocalStore,
    /// Unique per opened connection: a reopened handle never matches an earlier id,
    /// so a caller's cached `data_version` from the old connection is never reused.
    pub id: u64,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Read-only handles keyed by DB path, each behind its own lock (the map lock is only
/// held to look a handle up).
#[derive(Default)]
pub struct ReadStores {
    entries: Mutex<HashMap<PathBuf, Arc<Mutex<ReadStore>>>>,
}

impl ReadStores {
    /// Run `f` over the cached handle of `path`, opening it read-only (never creating
    /// the file) when there is none. A missing file or an error from opening or from
    /// `f` drops the handle, so the next call reopens it (the file may have been
    /// replaced).
    pub fn with<T>(
        &self,
        path: &Path,
        f: impl FnOnce(&ReadStore) -> keitora_tasks::Result<T>,
    ) -> keitora_tasks::Result<T> {
        if !path.exists() {
            lock(&self.entries).remove(path);
            return Err(keitora_tasks::Error::Config(format!(
                "{} does not exist",
                path.display()
            )));
        }
        let entry = {
            let mut entries = lock(&self.entries);
            match entries.get(path) {
                Some(e) => Arc::clone(e),
                None => {
                    let store = LocalStore::open_read_only(&path.to_string_lossy())?;
                    let e = Arc::new(Mutex::new(ReadStore {
                        store,
                        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                    }));
                    entries.insert(path.to_path_buf(), Arc::clone(&e));
                    e
                }
            }
        };
        let r = f(&lock(&entry));
        if r.is_err() {
            let mut entries = lock(&self.entries);
            if entries.get(path).is_some_and(|e| Arc::ptr_eq(e, &entry)) {
                entries.remove(path);
            }
        }
        r
    }

    /// Drop the handles of paths `keep` rejects.
    pub fn retain(&self, keep: impl Fn(&Path) -> bool) {
        lock(&self.entries).retain(|p, _| keep(p));
    }

    /// Whether a handle for `path` is cached.
    pub fn contains(&self, path: &Path) -> bool {
        lock(&self.entries).contains_key(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db_in(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        LocalStore::open(&p.to_string_lossy()).unwrap();
        p
    }

    #[test]
    fn one_handle_per_path_reused_until_an_error_or_eviction() {
        let tmp = tempfile::tempdir().unwrap();
        let a = db_in(tmp.path(), "a.db");
        let b = db_in(tmp.path(), "b.db");
        let stores = ReadStores::default();

        let id_a = stores.with(&a, |s| Ok(s.id)).unwrap();
        assert_eq!(
            stores.with(&a, |s| Ok(s.id)).unwrap(),
            id_a,
            "handle reused"
        );
        let id_b = stores.with(&b, |s| Ok(s.id)).unwrap();
        assert_ne!(id_a, id_b);

        // An error from the read drops the handle; the next call reopens it.
        let err: keitora_tasks::Result<()> =
            stores.with(&a, |_| Err(keitora_tasks::Error::Config("boom".into())));
        assert!(err.is_err());
        assert!(!stores.contains(&a));
        let reopened = stores.with(&a, |s| Ok(s.id)).unwrap();
        assert_ne!(reopened, id_a, "a reopened handle gets a new id");

        // Eviction keeps only the paths asked for.
        stores.retain(|p| p == b.as_path());
        assert!(!stores.contains(&a));
        assert!(stores.contains(&b));
    }

    #[test]
    fn a_missing_db_is_never_created_and_drops_its_handle() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("nope.db");
        let stores = ReadStores::default();
        assert!(stores.with(&missing, |_| Ok(())).is_err());
        assert!(!missing.exists());
        assert!(!stores.contains(&missing));
    }
}
