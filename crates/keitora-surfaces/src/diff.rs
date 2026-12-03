//! The diff view's wire types, shaped exactly like the JSON the core's diff engine
//! (`keitora_core::diff`) produces, so the live backend can hand them over unchanged.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Token class names, indexed by a span's class id ([`Span::cls`]). Must stay in the order of
/// `keitora_core::diff::highlight::CLASSES`.
pub const TOKEN_CLASSES: [&str; 12] = [
    "keyword",
    "string",
    "comment",
    "number",
    "type",
    "function",
    "constant",
    "operator",
    "punctuation",
    "property",
    "variable",
    "namespace",
];

/// Per-file change kind.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum DiffStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
}

impl DiffStatus {
    /// The tree row's badge letter.
    pub fn letter(self) -> &'static str {
        match self {
            DiffStatus::Added => "A",
            DiffStatus::Modified => "M",
            DiffStatus::Deleted => "D",
            DiffStatus::Renamed => "R",
            DiffStatus::Untracked => "U",
        }
    }
}

/// One changed file in the summary (the cheap, tree-populating payload).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiffFileSummary {
    pub path: String,
    /// The pre-rename path, for renames and copies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: DiffStatus,
    pub added: u32,
    pub deleted: u32,
    pub binary: bool,
}

/// One highlighted run of a line: `len` code points of class `cls` (`None`: plain text).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub len: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cls: Option<u8>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DiffLineKind {
    Context,
    Add,
    Del,
}

/// One diff line.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub kind: DiffLineKind,
    /// 1-based line number on the old side (absent for additions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_no: Option<u32>,
    /// 1-based line number on the new side (absent for deletions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_no: Option<u32>,
    pub text: String,
    /// Highlight spans covering `text` in order; absent when the file isn't highlighted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spans: Option<Vec<Span>>,
}

/// One `@@ … @@` hunk with its lines.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiffHunk {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub header: String,
    pub lines: Vec<DiffLine>,
}

/// One file's structured diff.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    pub binary: bool,
    /// The diff went over the backend's size cap and was cut short.
    pub truncated: bool,
    pub hunks: Vec<DiffHunk>,
}

/// What the diff compares the working tree against (`keitora_tasks::DiffBase`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DiffBase {
    /// `origin/main` → `main` → `origin/HEAD`, compared at the merge-base.
    #[default]
    Auto,
    /// The tip of `name`.
    Ref { name: String },
    /// The branch's `@{upstream}`, at the merge-base.
    Upstream,
    /// The merge-base of `parent` and `HEAD`.
    ForkPoint { parent: String },
}

/// How `HEAD` is compared against the resolved base ref.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Compare {
    MergeBase,
    Tip,
}

/// A worktree's resolved diff base, for the header label and the error banner.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiffBaseInfo {
    pub ref_name: String,
    pub compare: Compare,
    /// Set when a configured ref could not be resolved; the diff is then empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl DiffBaseInfo {
    /// The header's short label: `origin/main`, or `main (tip)` for a tip compare.
    pub fn label(&self) -> String {
        match self.compare {
            Compare::Tip => format!("{} (tip)", self.ref_name),
            Compare::MergeBase => self.ref_name.clone(),
        }
    }
}

/// The header label for a base that may not have loaded yet (`main` until it has).
pub fn base_label(info: Option<&DiffBaseInfo>) -> String {
    info.map_or_else(|| "main".to_string(), DiffBaseInfo::label)
}

/// What a file-diff read needs besides the worktree: the row's path, its pre-rename path,
/// whitespace handling and whether it is untracked (the backend then skips a probe).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FileDiffQuery {
    pub path: String,
    pub old_path: Option<String>,
    pub ignore_ws: bool,
    pub untracked: bool,
}

impl FileDiffQuery {
    /// The query for a summary row.
    pub fn for_row(row: &DiffFileSummary, ignore_ws: bool) -> Self {
        FileDiffQuery {
            path: row.path.clone(),
            old_path: row.old_path.clone(),
            ignore_ws,
            untracked: row.status == DiffStatus::Untracked,
        }
    }
}

/// Holds a worktree's diff watcher for as long as it lives: the backend counts holders and
/// watches the worktree's files while there is one. Dropping it releases the hold, at once.
#[must_use = "dropping the guard stops watching"]
pub struct DiffWatch {
    release: Option<Box<dyn FnOnce() + Send>>,
}

impl DiffWatch {
    /// A guard that runs `release` when dropped.
    pub fn new(release: impl FnOnce() + Send + 'static) -> Self {
        DiffWatch {
            release: Some(Box::new(release)),
        }
    }

    /// A guard with nothing to release.
    pub fn none() -> Self {
        DiffWatch { release: None }
    }
}

impl Drop for DiffWatch {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

impl fmt::Debug for DiffWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiffWatch")
            .field("held", &self.release.is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn token_classes_stay_index_aligned_with_the_backend() {
        // The wire carries a bare class index; this order must match the core engine's
        // `diff::highlight::CLASSES`, or every token is mis-coloured.
        assert_eq!(
            TOKEN_CLASSES,
            [
                "keyword",
                "string",
                "comment",
                "number",
                "type",
                "function",
                "constant",
                "operator",
                "punctuation",
                "property",
                "variable",
                "namespace",
            ]
        );
    }

    #[test]
    fn a_file_diff_reads_the_engine_wire() {
        let d: FileDiff = serde_json::from_value(json!({
            "binary": false, "truncated": true,
            "hunks": [{
                "oldStart": 1, "oldLines": 2, "newStart": 1, "newLines": 3,
                "header": "@@ -1,2 +1,3 @@",
                "lines": [
                    {"kind": "context", "oldNo": 1, "newNo": 1, "text": "fn x",
                     "spans": [{"len": 2, "cls": 0}, {"len": 2}]},
                    {"kind": "del", "oldNo": 2, "text": "a"},
                    {"kind": "add", "newNo": 2, "text": "b"}
                ]
            }]
        }))
        .unwrap();
        assert!(d.truncated);
        let lines = &d.hunks[0].lines;
        assert_eq!(
            lines[0].spans.as_ref().unwrap()[1],
            Span { len: 2, cls: None }
        );
        assert_eq!(lines[1].kind, DiffLineKind::Del);
        assert_eq!(lines[1].new_no, None);
        assert_eq!(lines[2].spans, None);
    }

    #[test]
    fn a_summary_row_round_trips_camel_case() {
        let row: DiffFileSummary = serde_json::from_value(json!({
            "path": "new/r.ts", "oldPath": "old/r.ts", "status": "renamed",
            "added": 3, "deleted": 1, "binary": false
        }))
        .unwrap();
        assert_eq!(row.status, DiffStatus::Renamed);
        assert_eq!(row.status.letter(), "R");
        let back = serde_json::to_value(&row).unwrap();
        assert_eq!(back["oldPath"], "old/r.ts");
        let plain = DiffFileSummary {
            old_path: None,
            ..row
        };
        assert!(serde_json::to_value(&plain)
            .unwrap()
            .get("oldPath")
            .is_none());
    }

    #[test]
    fn diff_base_uses_the_config_tagging() {
        assert_eq!(
            serde_json::to_value(DiffBase::ForkPoint {
                parent: "develop".into()
            })
            .unwrap(),
            json!({"kind": "forkPoint", "parent": "develop"})
        );
        assert_eq!(
            serde_json::from_value::<DiffBase>(json!({"kind": "ref", "name": "origin/x"})).unwrap(),
            DiffBase::Ref {
                name: "origin/x".into()
            }
        );
        assert_eq!(
            serde_json::to_value(DiffBase::Auto).unwrap(),
            json!({"kind": "auto"})
        );
    }

    #[test]
    fn base_labels_mark_tip_compares() {
        let tip = DiffBaseInfo {
            ref_name: "main".into(),
            compare: Compare::Tip,
            error: None,
        };
        assert_eq!(base_label(Some(&tip)), "main (tip)");
        let mb: DiffBaseInfo = serde_json::from_value(json!({
            "refName": "origin/main", "compare": "mergeBase"
        }))
        .unwrap();
        assert_eq!(base_label(Some(&mb)), "origin/main");
        assert_eq!(base_label(None), "main");
    }

    #[test]
    fn a_query_follows_its_row() {
        let row = DiffFileSummary {
            path: "a.rs".into(),
            old_path: Some("b.rs".into()),
            status: DiffStatus::Untracked,
            added: 1,
            deleted: 0,
            binary: false,
        };
        let q = FileDiffQuery::for_row(&row, true);
        assert!(q.untracked && q.ignore_ws);
        assert_eq!(q.old_path.as_deref(), Some("b.rs"));
    }

    #[test]
    fn a_diff_watch_releases_once_when_dropped() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;
        let n = Arc::new(AtomicU32::new(0));
        let c = n.clone();
        let w = DiffWatch::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
        assert!(format!("{w:?}").contains("true"));
        drop(w);
        assert_eq!(n.load(Ordering::SeqCst), 1);
        drop(DiffWatch::none());
    }
}
