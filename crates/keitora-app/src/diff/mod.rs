//! The full-window diff view for one worktree (`DiffView.tsx`): the changed-file tree on the
//! left, the selected file's diff on the right, inline or side by side, with a whitespace
//! toggle and the diff-base picker.
//!
//! Data flow, as React's:
//! - On open it holds the worktree's watcher (a guard, released when the view drops), reads
//!   the committed rows (fast) and the full summary, and the resolved base. The committed
//!   rows show until the full summary arrives; after that the full summary stays.
//! - Liveness: `WorktreesChanged` re-reads the summary at once; a 2 s tick reads the cheap
//!   revision and re-reads the summary only when it moved (always on the first tick, and
//!   when the probe fails). Ticks never overlap, and the revision is recorded only after a
//!   successful load.
//! - Summary and committed results carry the generation they were asked under (whitespace
//!   setting, base nonce) and are dropped when it no longer matches. File diffs carry a
//!   request id; only the latest one's answer lands. The previous file's rows stay up while
//!   the next loads.
//! - A base change (the picker, or `DiffBaseChanged` for this project) re-reads the base,
//!   the summary and the committed rows, and reloads the open file.

mod picker;
mod render;
mod rows;
#[cfg(test)]
mod tests;
mod tree;

use std::sync::Arc;
use std::time::Duration;

use crate::diff::rows::{inline_rows, side_by_side_rows, InlineRow, SbsRow};
use crate::diff::tree::{build_file_tree, flatten_tree, DirNode, TreeRow, TreeState};
use gpui_kit::{
    px, App, Context, EventEmitter, FocusHandle, Focusable, ListAlignment, ListOffset, ListState,
    Task, UniformListScrollHandle, Window,
};
use keitora_surfaces::diff::{
    DiffBase, DiffBaseInfo, DiffFileSummary, DiffStatus, FileDiff, FileDiffQuery,
};
use keitora_surfaces::{BackendError, Diff, DiffWatch, Event, EventReceiver};

use crate::state_file::StateFile;

pub use picker::bind_keys;
#[cfg(test)]
pub use picker::Entry;

/// Test text for an element, built only where tests or screenshots read it, so a release
/// render allocates nothing for it. It ends a builder chain (the element is erased).
pub(crate) trait Tt: gpui_kit::IntoElement + Sized {
    fn tt<S: Into<gpui_kit::SharedString>>(self, text: impl FnOnce() -> S) -> gpui_kit::AnyElement;
}

impl<E: gpui_kit::IntoElement> Tt for E {
    #[cfg(any(test, feature = "screenshot"))]
    fn tt<S: Into<gpui_kit::SharedString>>(self, text: impl FnOnce() -> S) -> gpui_kit::AnyElement {
        use gpui_kit::base::TestTextExt;
        use gpui_kit::IntoElement as _;
        self.test_text(text()).into_any_element()
    }

    #[cfg(not(any(test, feature = "screenshot")))]
    fn tt<S: Into<gpui_kit::SharedString>>(self, _: impl FnOnce() -> S) -> gpui_kit::AnyElement {
        self.into_any_element()
    }
}

/// How often the open view probes the revision (`useLiveResource`'s `intervalMs`).
pub const POLL: Duration = Duration::from_secs(2);
/// The diff body's overdraw: React's 24-row overscan at its 19 px rows.
const OVERDRAW: f32 = 456.0;

/// What the view tells the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffEvent {
    /// Esc or the close button.
    Close,
}

/// The diff body's rows, in the mode they were built for.
#[derive(Clone, Debug, Default)]
pub enum Rows {
    #[default]
    None,
    Inline(Vec<InlineRow>),
    Sbs(Vec<SbsRow>),
}

impl Rows {
    pub fn len(&self) -> usize {
        match self {
            Rows::None => 0,
            Rows::Inline(r) => r.len(),
            Rows::Sbs(r) => r.len(),
        }
    }
}

/// A visible tree row, owned (the tree's borrowed rows can't be stored beside it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeLine {
    Dir {
        key: String,
        name: String,
        file_count: u32,
        added: u32,
        deleted: u32,
        depth: usize,
    },
    /// A file: its index in the shown rows.
    File { file: usize, depth: usize },
}

/// What the open file's diff was asked with; a change means a reload (React's `selShape`
/// effect deps).
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileAsk {
    query: FileDiffQuery,
    shape: (DiffStatus, u32, u32),
    base_nonce: u64,
}

/// The generation a summary or committed read was asked under.
type Gen = (bool, u64);

pub struct DiffView {
    diff: Arc<dyn Diff>,
    key: String,
    worktree: String,
    state: StateFile,
    sbs: bool,
    hide_ws: bool,
    committed: Option<Vec<DiffFileSummary>>,
    summary: Option<Vec<DiffFileSummary>>,
    summary_error: Option<String>,
    base: Option<DiffBaseInfo>,
    base_nonce: u64,
    /// The rows the tree shows (the full summary, else the committed rows).
    files: Vec<DiffFileSummary>,
    /// The shown rows' added and deleted lines, for the header.
    totals: (u32, u32),
    tree: DirNode,
    tree_state: TreeState,
    tree_lines: Vec<TreeLine>,
    file: Option<Arc<FileDiff>>,
    /// The path the shown diff belongs to.
    file_path: Option<String>,
    file_error: Option<String>,
    file_loading: bool,
    file_req: u64,
    file_ask: Option<FileAsk>,
    rows: Rows,
    list: ListState,
    tree_scroll: UniformListScrollHandle,
    last_revision: Option<String>,
    tick_busy: bool,
    /// Every summary read gets the next ticket; a result older than the newest one applied
    /// is dropped (React's newest-settled gate). Reads are never cancelled, so a stream of
    /// worktree events can't starve the summary.
    summary_ticket: u64,
    summary_applied: u64,
    picker: picker::Picker,
    focus: FocusHandle,
    committed_task: Option<Task<()>>,
    base_task: Option<Task<()>>,
    file_task: Option<Task<()>>,
    tick_task: Option<Task<()>>,
    _poll: Task<()>,
    _events: Task<()>,
    /// Declared last: released after every read task above is dropped.
    _watch: DiffWatch,
}

impl EventEmitter<DiffEvent> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DiffView {
    /// The diff view for `worktree` of project `key` (registry key), following `events` (the
    /// world's stream). The toggles start from the state file (both on when nothing is
    /// stored).
    pub fn new(
        diff: Arc<dyn Diff>,
        mut events: EventReceiver,
        key: &str,
        worktree: &str,
        state: StateFile,
        cx: &mut Context<Self>,
    ) -> Self {
        let watch = diff.diff_watch(key, worktree);
        let events = cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(ev) = events.next().await {
                if this.update(cx, |v, cx| v.backend_event(ev, cx)).is_err() {
                    break;
                }
            }
        });
        let poll = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(POLL).await;
            if this.update(cx, |v, cx| v.tick(cx)).is_err() {
                break;
            }
        });
        let (sbs, hide_ws) = (state.load_diff_sbs(), state.load_diff_hide_ws());
        let mut view = DiffView {
            diff,
            key: key.to_string(),
            worktree: worktree.to_string(),
            state,
            sbs,
            hide_ws,
            committed: None,
            summary: None,
            summary_error: None,
            base: None,
            base_nonce: 0,
            files: Vec::new(),
            totals: (0, 0),
            tree: build_file_tree(&[]),
            tree_state: TreeState::default(),
            tree_lines: Vec::new(),
            file: None,
            file_path: None,
            file_error: None,
            file_loading: false,
            file_req: 0,
            file_ask: None,
            rows: Rows::None,
            list: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            tree_scroll: UniformListScrollHandle::new(),
            last_revision: None,
            tick_busy: false,
            summary_ticket: 0,
            summary_applied: 0,
            picker: picker::Picker::default(),
            focus: cx.focus_handle(),
            committed_task: None,
            base_task: None,
            file_task: None,
            tick_task: None,
            _poll: poll,
            _events: events,
            _watch: watch,
        };
        view.load_committed(cx);
        view.load_summary(cx);
        view.load_base(cx);
        view
    }

    // ── Reads ────────────────────────────────────────────────────────────────

    fn generation(&self) -> Gen {
        (self.hide_ws, self.base_nonce)
    }

    fn load_committed(&mut self, cx: &mut Context<Self>) {
        let gen = self.generation();
        let fut = self
            .diff
            .diff_committed(&self.key, &self.worktree, self.hide_ws);
        self.committed_task = Some(cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |v, cx| v.apply_committed(gen, res, cx));
        }));
    }

    /// Re-read the full summary now. An earlier read still in flight keeps running; the
    /// ticket decides which result stands.
    fn load_summary(&mut self, cx: &mut Context<Self>) {
        let gen = self.generation();
        let ticket = self.next_ticket();
        let fut = self
            .diff
            .diff_summary(&self.key, &self.worktree, self.hide_ws);
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |v, cx| v.apply_summary(gen, ticket, res, None, cx));
        })
        .detach();
    }

    fn next_ticket(&mut self) -> u64 {
        self.summary_ticket += 1;
        self.summary_ticket
    }

    fn load_base(&mut self, cx: &mut Context<Self>) {
        let fut = self.diff.diff_base(&self.key, &self.worktree);
        self.base_task = Some(cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |v, cx| {
                v.base = res.ok();
                cx.notify();
            });
        }));
    }

    /// The 2 s liveness tick: probe the revision and re-read the summary only when it moved.
    /// A tick that finds the previous one still running is skipped.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.tick_busy {
            return;
        }
        self.tick_busy = true;
        let diff = self.diff.clone();
        let (key, worktree) = (self.key.clone(), self.worktree.clone());
        self.tick_task = Some(cx.spawn(async move |this, cx| {
            let rev = diff.diff_revision(&key, &worktree).await.ok();
            let ask = this.update(cx, |v, _| {
                let moved = rev.is_none() || v.last_revision != rev;
                moved.then(|| (v.generation(), v.next_ticket(), v.hide_ws))
            });
            let Ok(Some((gen, ticket, hide_ws))) = ask else {
                let _ = this.update(cx, |v, _| v.tick_busy = false);
                return;
            };
            let res = diff.diff_summary(&key, &worktree, hide_ws).await;
            let _ = this.update(cx, |v, cx| {
                v.tick_busy = false;
                v.apply_summary(gen, ticket, res, rev, cx);
            });
        }));
    }

    fn backend_event(&mut self, ev: Event, cx: &mut Context<Self>) {
        match ev {
            Event::WorktreesChanged => self.load_summary(cx),
            Event::DiffBaseChanged { key } if key == self.key => self.base_changed(cx),
            _ => {}
        }
    }

    fn apply_committed(
        &mut self,
        gen: Gen,
        res: Result<Vec<DiffFileSummary>, BackendError>,
        cx: &mut Context<Self>,
    ) {
        // Non-fatal when it fails: the full summary is the source of truth.
        if gen != self.generation() {
            return;
        }
        if let Ok(rows) = res {
            self.committed = Some(rows);
            // Once the full summary is in, the committed rows no longer show.
            if self.summary.is_none() {
                self.rebuild(cx);
            }
        }
    }

    fn apply_summary(
        &mut self,
        gen: Gen,
        ticket: u64,
        res: Result<Vec<DiffFileSummary>, BackendError>,
        revision: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if gen != self.generation() || ticket < self.summary_applied {
            return;
        }
        self.summary_applied = ticket;
        match res {
            Ok(rows) => {
                self.summary_error = None;
                if revision.is_some() {
                    self.last_revision = revision;
                }
                if self.summary.as_ref() != Some(&rows) {
                    self.summary = Some(rows);
                    self.rebuild(cx);
                }
            }
            Err(e) => self.summary_error = Some(e.message().to_string()),
        }
        cx.notify();
    }

    /// The shown rows changed (or may have): rebuild the tree only when they really did,
    /// keep a valid selection, and load the selected file's diff if its ask moved.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let shown = self
            .summary
            .as_deref()
            .or(self.committed.as_deref())
            .unwrap_or(&[]);
        if shown != self.files.as_slice() || self.tree_lines.is_empty() && !shown.is_empty() {
            self.files = shown.to_vec();
            self.totals = self
                .files
                .iter()
                .fold((0, 0), |(a, d), f| (a + f.added, d + f.deleted));
            self.tree = build_file_tree(&self.files);
            self.tree_state.reconcile(&self.tree, &self.files);
            self.relines();
        }
        self.ensure_file(cx);
        cx.notify();
    }

    fn relines(&mut self) {
        self.tree_lines = flatten_tree(&self.tree, &self.tree_state.collapsed)
            .into_iter()
            .map(|r| match r {
                TreeRow::Dir { node, depth } => TreeLine::Dir {
                    key: node.key.clone(),
                    name: node.name.clone(),
                    file_count: node.file_count,
                    added: node.added,
                    deleted: node.deleted,
                    depth,
                },
                TreeRow::File { file, depth } => TreeLine::File { file, depth },
            })
            .collect();
    }

    /// The selected row.
    pub fn selected_file(&self) -> Option<&DiffFileSummary> {
        let sel = self.tree_state.selected.as_deref()?;
        self.files.iter().find(|f| f.path == sel)
    }

    /// Load the selected file's diff when what it would be asked with changed. A selection
    /// whose row isn't in the list yet waits for it.
    fn ensure_file(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_file() else {
            if self.tree_state.selected.is_none() {
                self.file = None;
                self.file_path = None;
                self.rows = Rows::None;
                self.list.reset(0);
            }
            return;
        };
        let ask = FileAsk {
            query: FileDiffQuery::for_row(row, self.hide_ws),
            shape: (row.status, row.added, row.deleted),
            base_nonce: self.base_nonce,
        };
        if self.file_ask.as_ref() == Some(&ask) {
            return;
        }
        self.file_req += 1;
        let req = self.file_req;
        self.file_loading = true;
        self.file_error = None;
        let fut = self.diff.file_diff(&self.key, &self.worktree, &ask.query);
        let path = ask.query.path.clone();
        self.file_ask = Some(ask);
        self.file_task = Some(cx.spawn(async move |this, cx| {
            let res = fut.await;
            let _ = this.update(cx, |v, cx| {
                if req != v.file_req {
                    return;
                }
                v.file_loading = false;
                match res {
                    Ok(d) => v.show_file(path, d),
                    Err(e) => v.file_error = Some(e.message().to_string()),
                }
                cx.notify();
            });
        }));
    }

    /// Show a loaded diff: a new file starts at the top; the same file's refresh keeps the
    /// scroll position.
    fn show_file(&mut self, path: String, diff: Arc<FileDiff>) {
        let same = self.file_path.as_deref() == Some(path.as_str());
        let top = same.then(|| self.list.logical_scroll_top());
        self.file = Some(diff);
        self.file_path = Some(path);
        self.rebuild_rows(top);
    }

    fn rebuild_rows(&mut self, keep: Option<ListOffset>) {
        self.rows = match (&self.file, self.sbs) {
            (None, _) => Rows::None,
            (Some(d), true) => Rows::Sbs(side_by_side_rows(d)),
            (Some(d), false) => Rows::Inline(inline_rows(d)),
        };
        self.list.reset(self.rows.len());
        if let Some(top) = keep {
            if top.item_ix < self.rows.len() {
                self.list.scroll_to(top);
            }
        }
    }

    // ── Actions ──────────────────────────────────────────────────────────────

    pub fn select(&mut self, path: &str, cx: &mut Context<Self>) {
        self.tree_state.selected = Some(path.to_string());
        self.ensure_file(cx);
        cx.notify();
    }

    pub fn toggle_dir(&mut self, key: &str, cx: &mut Context<Self>) {
        self.tree_state.toggle(key);
        self.relines();
        cx.notify();
    }

    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.tree_state.collapse_all(&self.tree);
        self.relines();
        cx.notify();
    }

    pub fn expand_all(&mut self, cx: &mut Context<Self>) {
        self.tree_state.expand_all();
        self.relines();
        cx.notify();
    }

    pub fn set_sbs(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.sbs == on {
            return;
        }
        self.sbs = on;
        if let Err(e) = self.state.save_diff_sbs(on) {
            eprintln!("keitora-app: could not save the diff mode: {e}");
        }
        self.rebuild_rows(None);
        cx.notify();
    }

    pub fn set_hide_ws(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.hide_ws == on {
            return;
        }
        self.hide_ws = on;
        if let Err(e) = self.state.save_diff_hide_ws(on) {
            eprintln!("keitora-app: could not save the whitespace setting: {e}");
        }
        self.load_committed(cx);
        self.load_summary(cx);
        self.ensure_file(cx);
        cx.notify();
    }

    /// Write a new base override (or clear it). The backend's `DiffBaseChanged` then
    /// refreshes the view (once). A failure toasts and keeps the old base.
    pub fn apply_base(&mut self, base: Option<DiffBase>, cx: &mut Context<Self>) {
        let fut = self.diff.set_diff_base(&self.key, &self.worktree, base);
        cx.spawn(async move |_, cx| match fut.await {
            Ok(()) => {}
            Err(e) => {
                let _ = cx.update(|cx| {
                    crate::toast::failure(cx, Some("Could not change the diff base"), &e)
                });
            }
        })
        .detach();
    }

    /// The base changed: re-read it, the summary and the committed rows now, and reload
    /// the open file against it.
    fn base_changed(&mut self, cx: &mut Context<Self>) {
        self.base_nonce += 1;
        self.load_base(cx);
        self.load_summary(cx);
        self.load_committed(cx);
        self.ensure_file(cx);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(DiffEvent::Close);
    }

    // ── Reads for the render and tests ───────────────────────────────────────

    pub fn key(&self) -> &str {
        &self.key
    }

    /// The worktree whose diff this is.
    pub fn worktree(&self) -> &str {
        &self.worktree
    }

    /// Neither the committed rows nor the full summary yet, and no error.
    pub fn summary_loading(&self) -> bool {
        self.summary.is_none() && self.committed.is_none() && self.summary_error.is_none()
    }

    /// The full scan still runs behind the committed rows.
    pub fn scanning(&self) -> bool {
        self.summary.is_none() && self.committed.is_some() && self.summary_error.is_none()
    }

    /// The tree and the selected file's diff have loaded (screenshots wait for this).
    #[cfg(any(test, feature = "screenshot", feature = "perf"))]
    pub fn settled(&self) -> bool {
        self.summary.is_some()
            && self.base.is_some()
            && !self.file_loading
            && (self.files.is_empty() || self.file.is_some() || self.file_error.is_some())
    }

    #[cfg(any(test, feature = "perf"))]
    pub fn files(&self) -> &[DiffFileSummary] {
        &self.files
    }

    #[cfg(any(test, feature = "perf"))]
    pub fn tree_lines(&self) -> &[TreeLine] {
        &self.tree_lines
    }

    #[cfg(test)]
    pub fn rows(&self) -> &Rows {
        &self.rows
    }

    #[cfg(test)]
    pub fn file(&self) -> Option<&Arc<FileDiff>> {
        self.file.as_ref()
    }

    #[cfg(any(test, feature = "perf"))]
    pub fn file_path(&self) -> Option<&str> {
        self.file_path.as_deref()
    }

    #[cfg(test)]
    pub fn hide_ws(&self) -> bool {
        self.hide_ws
    }

    #[cfg(test)]
    pub fn base(&self) -> Option<&DiffBaseInfo> {
        self.base.as_ref()
    }

    /// Focus the view (the shell does this when it opens it).
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// The diff body's list (the perf run scrolls it).
    #[cfg(any(test, feature = "perf"))]
    pub fn list_state(&self) -> &ListState {
        &self.list
    }
}
