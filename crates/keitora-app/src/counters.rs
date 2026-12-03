//! Render counters: every group, rail and terminal pane render, for the perf runs (`--features perf`)
//! and the render-count tests; and the attention notifications the app posted, for the
//! home's session run. Plain builds compile them out, so a render costs no atomic
//! increment there.

#[cfg(any(test, feature = "perf"))]
mod imp {
    use std::sync::atomic::{AtomicU64, Ordering};

    static GROUP_RENDERS: AtomicU64 = AtomicU64::new(0);
    static RAIL_RENDERS: AtomicU64 = AtomicU64::new(0);
    static PANE_RENDERS: AtomicU64 = AtomicU64::new(0);

    pub fn group_rendered() {
        GROUP_RENDERS.fetch_add(1, Ordering::Relaxed);
    }

    pub fn rail_rendered() {
        RAIL_RENDERS.fetch_add(1, Ordering::Relaxed);
    }

    pub fn pane_rendered() {
        PANE_RENDERS.fetch_add(1, Ordering::Relaxed);
    }

    /// Terminal pane renders since the process started (no perf run reads it yet).
    #[cfg(test)]
    pub fn pane_renders() -> u64 {
        PANE_RENDERS.load(Ordering::Relaxed)
    }

    /// Group view renders since the process started.
    pub fn group_renders() -> u64 {
        GROUP_RENDERS.load(Ordering::Relaxed)
    }

    /// Rail (root view) renders since the process started: one per drawn frame that had
    /// any view to re-render.
    pub fn rail_renders() -> u64 {
        RAIL_RENDERS.load(Ordering::Relaxed)
    }

    /// One OS notification the app posted (what it asked the platform to show, not that
    /// the OS showed it).
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Posted {
        pub tag: String,
        pub title: String,
        /// For a project that isn't the active one.
        pub background: bool,
    }

    static POSTED: std::sync::Mutex<Vec<Posted>> = std::sync::Mutex::new(Vec::new());

    pub fn notification_posted(p: Posted) {
        POSTED.lock().unwrap_or_else(|e| e.into_inner()).push(p);
    }

    /// Every post with `tag`, oldest first. Tests run in parallel and share the record,
    /// so a reader only ever asks for a tag of its own.
    pub fn notifications_posted(tag: &str) -> Vec<Posted> {
        let posted = POSTED.lock().unwrap_or_else(|e| e.into_inner());
        posted.iter().filter(|p| p.tag == tag).cloned().collect()
    }
}

#[cfg(any(test, feature = "perf"))]
pub use imp::*;

#[cfg(not(any(test, feature = "perf")))]
#[inline(always)]
pub fn group_rendered() {}

#[cfg(not(any(test, feature = "perf")))]
#[inline(always)]
pub fn rail_rendered() {}

#[cfg(not(any(test, feature = "perf")))]
#[inline(always)]
pub fn pane_rendered() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_count_up() {
        let (g, r, p) = (group_renders(), rail_renders(), pane_renders());
        group_rendered();
        rail_rendered();
        pane_rendered();
        assert!(group_renders() > g && rail_renders() > r && pane_renders() > p);
    }

    #[test]
    fn posts_are_kept_by_tag() {
        let post = |tag: &str, n: usize| Posted {
            tag: tag.into(),
            title: format!("t{n}"),
            background: n == 0,
        };
        notification_posted(post("counters-test-a", 0));
        notification_posted(post("counters-test-b", 0));
        notification_posted(post("counters-test-a", 1));
        assert_eq!(
            notifications_posted("counters-test-a"),
            [post("counters-test-a", 0), post("counters-test-a", 1)]
        );
        assert_eq!(notifications_posted("counters-test-b").len(), 1);
        assert!(notifications_posted("counters-test-none").is_empty());
    }
}
