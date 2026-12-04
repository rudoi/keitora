//! Which `app_projects` columns a writer sends at once and which it lets trail: a
//! reader acts on the urgent ones (the window's report, the watcher, pending on or off),
//! while pass times and counts can wait for the next heartbeat.

use std::collections::BTreeMap;

use keitora_tasks::{AppProject, AppProjectTouch};

use super::publisher::StatusPublisher;

/// Pure: whether `next` differs from the written `prev` in a column a reader acts on
/// (written at once): the window's report (open, and whether it reported at all),
/// the watcher's state, start or error, pending turning on or off, a restart, or
/// the project's key or DB.
pub fn presence_urgent(prev: &AppProject, next: &AppProject) -> bool {
    prev.registry_key != next.registry_key
        || prev.db_path != next.db_path
        || prev.open != next.open
        || prev.open_reported_at.is_some() != next.open_reported_at.is_some()
        || prev.watcher_state != next.watcher_state
        || prev.watcher_started_at != next.watcher_started_at
        || prev.last_error != next.last_error
        || prev.last_error_at != next.last_error_at
        || (prev.pending_count > 0) != (next.pending_count > 0)
        || prev.restarts != next.restarts
}

/// Pure: the throttled columns that moved, `None` when none did.
pub fn presence_touch(prev: &AppProject, next: &AppProject) -> Option<AppProjectTouch> {
    let t = AppProjectTouch {
        last_pass_at: (prev.last_pass_at != next.last_pass_at)
            .then_some(next.last_pass_at)
            .flatten(),
        last_pass_trigger: (prev.last_pass_trigger != next.last_pass_trigger)
            .then(|| next.last_pass_trigger.clone())
            .flatten(),
        watcher_last_event_at: (prev.watcher_last_event_at != next.watcher_last_event_at)
            .then_some(next.watcher_last_event_at)
            .flatten(),
        pending_count: (prev.pending_count != next.pending_count).then_some(next.pending_count),
        oldest_pending_at: (prev.oldest_pending_at != next.oldest_pending_at)
            .then_some(next.oldest_pending_at),
    };
    (t != AppProjectTouch::default()).then_some(t)
}

/// Where presence rows go: the lease holder's publisher (tests record).
pub trait PresenceSink: Send + Sync {
    /// Whether rows reach the file now (the lease is held). While not, a book forgets
    /// what it wrote: another writer may have changed or deleted those rows, so once
    /// the lease is back every row is written whole again.
    fn writing(&self) -> bool {
        true
    }
    /// Which of the sink's leases is held: a change means the lease was lost and taken back
    /// between two publishes, and another writer may have changed the rows meanwhile.
    fn generation(&self) -> u64 {
        0
    }
    /// Write `row` at once; `false` when it wasn't (standby, a failed write).
    fn set(&self, row: &AppProject) -> bool;
    /// Queue throttled columns for the next heartbeat.
    fn touch(&self, project: &str, touch: AppProjectTouch);
    fn delete(&self, project: &str);
}

impl PresenceSink for StatusPublisher {
    fn writing(&self) -> bool {
        self.lease() == super::publisher::LeaseState::Owned
    }
    fn generation(&self) -> u64 {
        StatusPublisher::generation(self)
    }
    fn set(&self, row: &AppProject) -> bool {
        self.app_project_set(row)
    }
    fn touch(&self, project: &str, touch: AppProjectTouch) {
        self.app_project_touch(project, touch);
    }
    fn delete(&self, project: &str) {
        self.app_project_delete(project);
    }
}

/// The `app_projects` rows a writer has written, so each publish sends only what
/// changed: an urgent change at once, throttled columns with the next heartbeat, and a
/// delete for each project no longer published.
#[derive(Debug, Default)]
pub struct PresenceBook {
    written: BTreeMap<String, AppProject>,
    /// The sink's lease generation the rows were written under.
    generation: u64,
}

impl PresenceBook {
    /// Bring the published rows to exactly `rows` (nothing, and forget them, while the
    /// sink isn't writing).
    pub fn publish<S: PresenceSink + ?Sized>(
        &mut self,
        rows: impl IntoIterator<Item = AppProject>,
        sink: &S,
    ) {
        if !sink.writing() {
            self.written.clear();
            return;
        }
        // A lease lost and taken back since the last publish: write every row whole, and
        // still delete the ones no longer published.
        let generation = sink.generation();
        let rewrite = generation != self.generation;
        self.generation = generation;
        let mut seen = std::collections::BTreeSet::new();
        for row in rows {
            seen.insert(row.project.clone());
            let written = match self.written.get(&row.project) {
                Some(prev) if !rewrite && !presence_urgent(prev, &row) => {
                    let Some(touch) = presence_touch(prev, &row) else {
                        continue;
                    };
                    sink.touch(&row.project, touch);
                    // The heartbeat doesn't carry the report time: keep the written one.
                    AppProject {
                        open_reported_at: prev.open_reported_at,
                        ..row
                    }
                }
                _ if sink.set(&row) => row,
                _ => continue,
            };
            self.written.insert(written.project.clone(), written);
        }
        let gone: Vec<String> = self
            .written
            .keys()
            .filter(|p| !seen.contains(*p))
            .cloned()
            .collect();
        for p in gone {
            sink.delete(&p);
            self.written.remove(&p);
        }
    }

    /// Delete every row this book wrote (before giving the lease up).
    pub fn clear<S: PresenceSink + ?Sized>(&mut self, sink: &S) {
        for p in std::mem::take(&mut self.written).into_keys() {
            sink.delete(&p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records each call; writes while `paused` is unset.
    #[derive(Default)]
    struct Recorded(std::sync::Mutex<Vec<String>>, std::sync::atomic::AtomicBool);

    impl PresenceSink for Recorded {
        fn writing(&self) -> bool {
            !self.1.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn set(&self, row: &AppProject) -> bool {
            self.0.lock().unwrap().push(format!("set {}", row.project));
            true
        }
        fn touch(&self, project: &str, _: AppProjectTouch) {
            self.0.lock().unwrap().push(format!("touch {project}"));
        }
        fn delete(&self, project: &str) {
            self.0.lock().unwrap().push(format!("delete {project}"));
        }
    }

    fn row(project: &str) -> AppProject {
        AppProject {
            project: project.into(),
            registry_key: project.into(),
            db_path: "/db".into(),
            open: true,
            open_reported_at: Some(1),
            watcher_state: "running".into(),
            watcher_started_at: Some(1),
            watcher_last_event_at: Some(1),
            last_pass_at: Some(1),
            last_pass_trigger: Some("sweep".into()),
            pending_count: 0,
            oldest_pending_at: None,
            restarts: 0,
            last_error: String::new(),
            last_error_at: None,
        }
    }

    #[test]
    fn a_lost_lease_makes_the_book_write_every_row_whole_again() {
        let sink = Recorded::default();
        let mut book = PresenceBook::default();
        book.publish([row("a")], &sink);
        sink.1.store(true, std::sync::atomic::Ordering::SeqCst);
        book.publish([row("a")], &sink);
        sink.1.store(false, std::sync::atomic::Ordering::SeqCst);
        let mut later = row("a");
        later.last_pass_at = Some(9);
        book.publish([later], &sink);
        assert_eq!(
            *sink.0.lock().unwrap(),
            ["set a", "set a"],
            "a set, never a touch"
        );
    }

    #[test]
    fn a_book_writes_changes_only_and_deletes_what_left() {
        let (sink, mut book) = (Recorded::default(), PresenceBook::default());
        book.publish([row("a"), row("b")], &sink);
        book.publish([row("a"), row("b")], &sink);
        let mut later = row("a");
        later.last_pass_at = Some(9);
        book.publish([later], &sink);
        book.clear(&sink);
        assert_eq!(
            *sink.0.lock().unwrap(),
            ["set a", "set b", "touch a", "delete b", "delete a"]
        );
    }

    #[test]
    fn presence_columns_split_between_urgent_and_throttled() {
        let base = AppProject {
            project: "proj".into(),
            registry_key: "proj".into(),
            db_path: "D:/repos/proj/tasks.db".into(),
            open: true,
            open_reported_at: Some(1),
            watcher_state: "running".into(),
            watcher_started_at: Some(1),
            watcher_last_event_at: Some(1),
            last_pass_at: Some(1),
            last_pass_trigger: Some("watcher".into()),
            pending_count: 1,
            oldest_pending_at: Some(1),
            restarts: 0,
            last_error: String::new(),
            last_error_at: None,
        };
        let with = |f: &dyn Fn(&mut AppProject)| {
            let mut r = base.clone();
            f(&mut r);
            r
        };
        for urgent in [
            with(&|r| r.open = false),
            with(&|r| r.open_reported_at = None),
            with(&|r| r.watcher_state = "exited".into()),
            with(&|r| r.last_error = "store open failed".into()),
            with(&|r| r.pending_count = 0),
            with(&|r| r.restarts = 1),
        ] {
            assert!(presence_urgent(&base, &urgent), "{urgent:?}");
        }
        for throttled in [
            with(&|r| r.open_reported_at = Some(2)),
            with(&|r| r.pending_count = 5),
            with(&|r| r.last_pass_at = Some(2)),
            with(&|r| r.watcher_last_event_at = Some(2)),
        ] {
            assert!(!presence_urgent(&base, &throttled), "{throttled:?}");
        }
        assert_eq!(presence_touch(&base, &base), None);
        assert_eq!(
            presence_touch(
                &base,
                &with(&|r| {
                    r.last_pass_at = Some(5);
                    r.last_pass_trigger = Some("sweep".into());
                    r.oldest_pending_at = None;
                })
            ),
            Some(AppProjectTouch {
                last_pass_at: Some(5),
                last_pass_trigger: Some("sweep".into()),
                watcher_last_event_at: None,
                pending_count: None,
                oldest_pending_at: Some(None),
            })
        );
    }
}
