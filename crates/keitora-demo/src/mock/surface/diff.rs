//! The Demo's Diff Surface.

use std::sync::Arc;

use keitora_surfaces::diff::{DiffBase, DiffBaseInfo, DiffFileSummary, FileDiff, FileDiffQuery};
use keitora_surfaces::{BackendFuture, Diff, DiffWatch, Event};

use crate::mock::{Action, Demo};
use crate::mock_diff::DiffRead;

impl Diff for Demo {
    fn diff_summary(
        &self,
        key: &str,
        worktree: &str,
        ignore_ws: bool,
    ) -> BackendFuture<Vec<DiffFileSummary>> {
        let (k, w) = (key.to_string(), worktree.to_string());
        self.diff_read(DiffRead::Summary, move |st| {
            Ok(st
                .diff_set(&k, &w, ignore_ws)?
                .map(|c| c.files.clone())
                .unwrap_or_default())
        })
    }

    fn diff_committed(
        &self,
        key: &str,
        worktree: &str,
        ignore_ws: bool,
    ) -> BackendFuture<Vec<DiffFileSummary>> {
        let (k, w) = (key.to_string(), worktree.to_string());
        self.diff_read(DiffRead::Committed, move |st| {
            Ok(st
                .diff_set(&k, &w, ignore_ws)?
                .map(|c| c.committed_rows())
                .unwrap_or_default())
        })
    }

    fn file_diff(
        &self,
        key: &str,
        worktree: &str,
        query: &FileDiffQuery,
    ) -> BackendFuture<Arc<FileDiff>> {
        let (k, w, q) = (key.to_string(), worktree.to_string(), query.clone());
        self.diff_read(DiffRead::File, move |st| {
            let set = st.diff_set(&k, &w, q.ignore_ws)?;
            // A path the change set doesn't have (reverted since the summary) has no
            // textual changes, as the engine reports it.
            Ok(set
                .and_then(|c| c.diffs.get(&q.path).cloned())
                .unwrap_or_default())
        })
    }

    fn diff_revision(&self, key: &str, worktree: &str) -> BackendFuture<String> {
        let (k, w) = (key.to_string(), worktree.to_string());
        self.diff_read(DiffRead::Revision, move |st| {
            st.diff_target(&k, &w)?;
            Ok(st.diff.revision(&(k, w)))
        })
    }

    fn diff_base(&self, key: &str, worktree: &str) -> BackendFuture<DiffBaseInfo> {
        let (k, w) = (key.to_string(), worktree.to_string());
        self.diff_read(DiffRead::Base, move |st| {
            let (names, _) = st.diff_target(&k, &w)?;
            Ok(st.diff.base(&(k, w), &names))
        })
    }

    fn set_diff_base(
        &self,
        key: &str,
        worktree: &str,
        base: Option<DiffBase>,
    ) -> BackendFuture<()> {
        let action = Action::SetDiffBase {
            key: key.to_string(),
            worktree: worktree.to_string(),
            base: base.clone(),
        };
        let (k, w) = (key.to_string(), worktree.to_string());
        self.act(action, move |st| {
            st.diff_target(&k, &w)?;
            let wk = (k.clone(), w);
            match base {
                Some(b) => st.diff.bases.insert(wk.clone(), b),
                None => st.diff.bases.remove(&wk),
            };
            st.diff.bump(&wk);
            st.events.push(Event::DiffBaseChanged { key: k });
            Ok(())
        })
    }

    fn diff_watch(&self, key: &str, worktree: &str) -> DiffWatch {
        let wk = (key.to_string(), worktree.to_string());
        *self
            .inner
            .lock()
            .diff
            .watchers
            .entry(wk.clone())
            .or_insert(0) += 1;
        let weak = Arc::downgrade(&self.inner);
        DiffWatch::new(move || {
            if let Some(inner) = weak.upgrade() {
                let mut st = inner.lock();
                if let Some(n) = st.diff.watchers.get_mut(&wk) {
                    *n = n.saturating_sub(1);
                    if *n == 0 {
                        st.diff.watchers.remove(&wk);
                    }
                }
            }
        })
    }
}
