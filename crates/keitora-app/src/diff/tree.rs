//! The diff view's changed-file tree, ported from `src/lib/diffRows.ts` (`buildFileTree`,
//! `flattenTree`, `treeFiles`, `treeDirPaths`, `treeAncestorKeys`) with its tests, plus the
//! selection and collapse rules `DiffView.tsx` keeps in effects ([`TreeState`]).
//!
//! Nodes refer to files by their index in the summary they were built from, so building
//! and flattening never clone a row.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use keitora_surfaces::diff::DiffFileSummary;

/// A folder in the tree. For a compacted chain, `name` is the joined chain (`docs/old/x`),
/// `path` its **deepest** directory (for tooltips) and `key` its **topmost** directory: the
/// collapse key, which stays put when a refresh lengthens or shortens the chain at its deep
/// end. The counts cover the whole subtree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirNode {
    pub name: String,
    pub path: String,
    pub key: String,
    pub children: Vec<TreeNode>,
    pub file_count: u32,
    pub added: u32,
    pub deleted: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeNode {
    Dir(DirNode),
    /// A file: its basename (for sorting) and its index in the summary.
    File {
        name: String,
        file: usize,
    },
}

impl TreeNode {
    fn name(&self) -> &str {
        match self {
            TreeNode::Dir(d) => &d.name,
            TreeNode::File { name, .. } => name,
        }
    }
}

/// A visible row of the flattened tree; depth 0 is the root's direct children.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeRow<'a> {
    Dir { node: &'a DirNode, depth: usize },
    File { file: usize, depth: usize },
}

impl DirNode {
    fn new(name: &str, path: String) -> Self {
        DirNode {
            name: name.to_string(),
            key: path.clone(),
            path,
            children: Vec::new(),
            file_count: 0,
            added: 0,
            deleted: 0,
        }
    }
}

/// Case-insensitive natural order ("file2" < "file10"), like a file explorer, with a
/// deterministic tie-break so names differing only by case keep a stable order.
///
/// An approximation of the earlier TypeScript app's `Intl.Collator(numeric, sensitivity: base)`: digit
/// runs compare by value, everything else by lowercased code point. It does not fold accents.
pub fn compare_names(a: &str, b: &str) -> Ordering {
    natural(a, b).then_with(|| a.cmp(b))
}

fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let n = digit_run(&mut x);
                let m = digit_run(&mut y);
                let (n, m) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
                let ord = n.len().cmp(&m.len()).then_with(|| n.cmp(m));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(c), Some(d)) => {
                let ord = c.to_lowercase().cmp(d.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                x.next();
                y.next();
            }
        }
    }
}

fn digit_run(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut s = String::new();
    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
        s.push(c);
        it.next();
    }
    s
}

/// Build the changed-file tree: nest files under their folders, then (bottom-up) sum each
/// folder's file count and ± lines, compact chains of single folders with no files of their
/// own into one row (never the root), and sort each folder folders-first, A→Z. The root has
/// an empty `path`; its children are the top-level rows.
pub fn build_file_tree(files: &[DiffFileSummary]) -> DirNode {
    let mut root = DirNode::new("", String::new());
    // Folder path → the child-index path from the root, so an insert is O(depth).
    let mut dirs: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, file) in files.iter().enumerate() {
        let mut segs: Vec<&str> = file.path.split('/').filter(|s| !s.is_empty()).collect();
        let name = segs.pop().unwrap_or(&file.path).to_string();
        let mut route: Vec<usize> = Vec::new();
        let mut path = String::new();
        for seg in segs {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(seg);
            route = match dirs.get(&path) {
                Some(r) => r.clone(),
                None => {
                    let parent = dir_at(&mut root, &route);
                    parent
                        .children
                        .push(TreeNode::Dir(DirNode::new(seg, path.clone())));
                    let mut r = route.clone();
                    r.push(parent.children.len() - 1);
                    dirs.insert(path.clone(), r.clone());
                    r
                }
            };
        }
        dir_at(&mut root, &route)
            .children
            .push(TreeNode::File { name, file: i });
    }
    finalize(&mut root, files);
    root
}

fn dir_at<'a>(root: &'a mut DirNode, route: &[usize]) -> &'a mut DirNode {
    let mut d = root;
    for &i in route {
        d = match &mut d.children[i] {
            TreeNode::Dir(next) => next,
            TreeNode::File { .. } => unreachable!("a route only names folders"),
        };
    }
    d
}

/// Aggregate, compact and sort `dir`'s subtree in place.
fn finalize(dir: &mut DirNode, files: &[DiffFileSummary]) {
    dir.file_count = 0;
    dir.added = 0;
    dir.deleted = 0;
    let children = std::mem::take(&mut dir.children);
    for child in children {
        match child {
            TreeNode::File { name, file } => {
                dir.file_count += 1;
                dir.added += files[file].added;
                dir.deleted += files[file].deleted;
                dir.children.push(TreeNode::File { name, file });
            }
            TreeNode::Dir(mut sub) => {
                finalize(&mut sub, files);
                // A folder whose only child is a folder merges with it. `finalize(sub)`
                // already compacted the grandchildren, so this fires at most once. The merged
                // node keeps `sub`'s key (the topmost folder) so collapse state survives the
                // chain changing length.
                if sub.children.len() == 1 && matches!(sub.children[0], TreeNode::Dir(_)) {
                    let Some(TreeNode::Dir(only)) = sub.children.pop() else {
                        unreachable!("checked above")
                    };
                    sub = DirNode {
                        name: format!("{}/{}", sub.name, only.name),
                        key: sub.key,
                        ..only
                    };
                }
                dir.file_count += sub.file_count;
                dir.added += sub.added;
                dir.deleted += sub.deleted;
                dir.children.push(TreeNode::Dir(sub));
            }
        }
    }
    dir.children.sort_by(|a, b| match (a, b) {
        (TreeNode::Dir(_), TreeNode::File { .. }) => Ordering::Less,
        (TreeNode::File { .. }, TreeNode::Dir(_)) => Ordering::Greater,
        _ => compare_names(a.name(), b.name()),
    });
}

/// The visible rows of `root`, skipping the descendants of any folder whose key is in
/// `collapsed` (the collapsed folder's own row stays).
pub fn flatten_tree<'a>(root: &'a DirNode, collapsed: &HashSet<String>) -> Vec<TreeRow<'a>> {
    fn walk<'a>(
        dir: &'a DirNode,
        depth: usize,
        collapsed: &HashSet<String>,
        out: &mut Vec<TreeRow<'a>>,
    ) {
        for c in &dir.children {
            match c {
                TreeNode::Dir(d) => {
                    out.push(TreeRow::Dir { node: d, depth });
                    if !collapsed.contains(&d.key) {
                        walk(d, depth + 1, collapsed, out);
                    }
                }
                TreeNode::File { file, .. } => out.push(TreeRow::File { file: *file, depth }),
            }
        }
    }
    let mut out = Vec::new();
    walk(root, 0, collapsed, &mut out);
    out
}

/// Every file (summary index) in display order, whatever is collapsed.
pub fn tree_files(root: &DirNode) -> Vec<usize> {
    fn walk(dir: &DirNode, out: &mut Vec<usize>) {
        for c in &dir.children {
            match c {
                TreeNode::Dir(d) => walk(d, out),
                TreeNode::File { file, .. } => out.push(*file),
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

/// Every folder's collapse key in display order, for "collapse all".
pub fn tree_dir_keys(root: &DirNode) -> Vec<String> {
    fn walk(dir: &DirNode, out: &mut Vec<String>) {
        for c in &dir.children {
            if let TreeNode::Dir(d) = c {
                out.push(d.key.clone());
                walk(d, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

/// The collapse keys of the folders between the root and the file at `path`, so the view can
/// reveal it. Empty for a top-level or absent file.
pub fn tree_ancestor_keys(root: &DirNode, files: &[DiffFileSummary], path: &str) -> Vec<String> {
    fn walk(dir: &DirNode, files: &[DiffFileSummary], path: &str, keys: &mut Vec<String>) -> bool {
        for c in &dir.children {
            match c {
                TreeNode::File { file, .. } => {
                    if files[*file].path == path {
                        return true;
                    }
                }
                TreeNode::Dir(d) => {
                    if path.len() > d.path.len()
                        && path.starts_with(d.path.as_str())
                        && path.as_bytes()[d.path.len()] == b'/'
                        && walk(d, files, path, keys)
                    {
                        keys.push(d.key.clone());
                        return true;
                    }
                }
            }
        }
        false
    }
    let mut keys = Vec::new();
    walk(root, files, path, &mut keys);
    keys
}

/// The tree's selection and collapse state, with the rules `DiffView.tsx` runs in effects
/// whenever the summary changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeState {
    pub selected: Option<String>,
    pub collapsed: HashSet<String>,
}

impl TreeState {
    /// Fold a new summary in: drop collapse keys whose folders are gone (so the set can't
    /// grow over a long session or resurrect a stale collapse), and keep a valid selection —
    /// the first file in display order when nothing (or a vanished file) is selected, with
    /// its ancestor folders expanded so its row shows. Returns whether the selection changed.
    pub fn reconcile(&mut self, tree: &DirNode, files: &[DiffFileSummary]) -> bool {
        let live: HashSet<String> = tree_dir_keys(tree).into_iter().collect();
        self.collapsed.retain(|k| live.contains(k));
        let ordered = tree_files(tree);
        let Some(&first) = ordered.first() else {
            return false;
        };
        let present = self
            .selected
            .as_deref()
            .is_some_and(|s| ordered.iter().any(|&i| files[i].path == s));
        if present {
            return false;
        }
        let next = files[first].path.clone();
        for k in tree_ancestor_keys(tree, files, &next) {
            self.collapsed.remove(&k);
        }
        self.selected = Some(next);
        true
    }

    pub fn toggle(&mut self, key: &str) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key.to_string());
        }
    }

    pub fn collapse_all(&mut self, tree: &DirNode) {
        self.collapsed = tree_dir_keys(tree).into_iter().collect();
    }

    pub fn expand_all(&mut self) {
        self.collapsed.clear();
    }
}

/// The rename label a tree row shows before the new name: the old basename when the file
/// moved within its folder, the whole old path when the folder changed (so a move between
/// same-named files doesn't read "r.ts → r.ts").
pub fn rename_label(file: &DiffFileSummary) -> Option<&str> {
    let old = file.old_path.as_deref()?;
    let dir = |p: &str| p.rfind('/').map_or(0, |i| i + 1);
    let (od, nd) = (dir(old), dir(&file.path));
    Some(if old[..od] == file.path[..nd] {
        &old[od..]
    } else {
        old
    })
}

/// A path's basename.
pub fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::diff::DiffStatus;

    fn f(path: &str, added: u32, deleted: u32) -> DiffFileSummary {
        DiffFileSummary {
            path: path.into(),
            old_path: None,
            status: DiffStatus::Modified,
            added,
            deleted,
            binary: false,
        }
    }

    fn files(paths: &[&str]) -> Vec<DiffFileSummary> {
        paths.iter().map(|p| f(p, 0, 0)).collect()
    }

    fn set(keys: &[&str]) -> HashSet<String> {
        keys.iter().map(|k| k.to_string()).collect()
    }

    /// Indent per depth, folders end in "/".
    fn render(rows: &[TreeRow<'_>], files: &[DiffFileSummary]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                TreeRow::Dir { node, depth } => format!("{}{}/", "  ".repeat(*depth), node.name),
                TreeRow::File { file, depth } => {
                    format!("{}{}", "  ".repeat(*depth), basename(&files[*file].path))
                }
            })
            .collect()
    }

    fn top_dir(root: &DirNode) -> &DirNode {
        match &root.children[0] {
            TreeNode::Dir(d) => d,
            TreeNode::File { .. } => panic!("expected a folder"),
        }
    }

    #[test]
    fn nests_folders_under_their_parents_regardless_of_gits_path_order() {
        let fs = files(&[
            "README.md",
            "docs/plans/old/frame-phase-analysis/plan.md",
            "docs/frame-lifecycle.md",
            "src/analysis/capture.rs",
            "src/cli.rs",
            "src/report/mod.rs",
        ]);
        let root = build_file_tree(&fs);
        assert_eq!(
            render(&flatten_tree(&root, &set(&[])), &fs),
            [
                "docs/",
                "  plans/old/frame-phase-analysis/",
                "    plan.md",
                "  frame-lifecycle.md",
                "src/",
                "  analysis/",
                "    capture.rs",
                "  report/",
                "    mod.rs",
                "  cli.rs",
                "README.md",
            ]
        );
    }

    #[test]
    fn compacts_single_folder_chains_but_stops_at_files_or_two_children() {
        let fs = files(&["a/b/c/x.ts", "a/b/c/y.ts", "a/b/d/z.ts"]);
        let root = build_file_tree(&fs);
        assert_eq!(
            render(&flatten_tree(&root, &set(&[])), &fs),
            ["a/b/", "  c/", "    x.ts", "    y.ts", "  d/", "    z.ts"]
        );
        // The merged node keeps its topmost folder as the collapse key.
        assert_eq!(top_dir(&root).key, "a");
    }

    #[test]
    fn never_compacts_the_root() {
        let fs = files(&["only/deep/file.rs"]);
        let root = build_file_tree(&fs);
        assert_eq!(root.path, "");
        assert_eq!(
            render(&flatten_tree(&root, &set(&[])), &fs),
            ["only/deep/", "  file.rs"]
        );
    }

    #[test]
    fn sorts_folders_first_then_files_case_insensitive_with_natural_numbers() {
        let fs = files(&[
            "b.ts",
            "Zeta/x.ts",
            "alpha/x.ts",
            "file10.ts",
            "File2.ts",
            "a.ts",
        ]);
        let root = build_file_tree(&fs);
        assert_eq!(
            render(&flatten_tree(&root, &set(&[])), &fs),
            [
                "alpha/",
                "  x.ts",
                "Zeta/",
                "  x.ts",
                "a.ts",
                "b.ts",
                "File2.ts",
                "file10.ts",
            ]
        );
    }

    #[test]
    fn natural_order_ties_break_deterministically() {
        assert_eq!(compare_names("Foo", "foo"), "Foo".cmp("foo"));
        assert_eq!(compare_names("x2", "x02"), Ordering::Greater);
        assert_eq!(compare_names("a9", "a10"), Ordering::Less);
        assert_eq!(compare_names("a", "a1"), Ordering::Less);
        assert_eq!(compare_names("same", "same"), Ordering::Equal);
    }

    #[test]
    fn aggregates_file_count_and_lines_across_the_subtree() {
        let fs = vec![
            f("src/a.rs", 10, 2),
            f("src/x/b.rs", 5, 1),
            f("top.md", 1, 0),
        ];
        let root = build_file_tree(&fs);
        let src = top_dir(&root);
        assert_eq!(
            (src.name.as_str(), src.file_count, src.added, src.deleted),
            ("src", 2, 15, 3)
        );
        assert_eq!((root.file_count, root.added, root.deleted), (3, 16, 3));
    }

    #[test]
    fn collapsing_a_folder_hides_only_its_descendants() {
        let fs = files(&["src/a.rs", "src/x/b.rs", "top.md"]);
        let root = build_file_tree(&fs);
        assert_eq!(
            render(&flatten_tree(&root, &set(&["src"])), &fs),
            ["src/", "top.md"]
        );
        assert_eq!(
            render(&flatten_tree(&root, &set(&["src/x"])), &fs),
            ["src/", "  x/", "  a.rs", "top.md"]
        );
    }

    #[test]
    fn places_a_renamed_file_under_its_new_path() {
        let mut r = f("new/dir/r.ts", 0, 0);
        r.old_path = Some("old/r.ts".into());
        let fs = vec![r];
        let root = build_file_tree(&fs);
        assert_eq!(tree_files(&root), [0]);
        assert_eq!(tree_dir_keys(&root), ["new"]);
    }

    #[test]
    fn tree_files_lists_display_order_and_dir_keys_every_folder() {
        let fs = files(&["z.md", "src/b.rs", "src/a.rs", "docs/x/y.md"]);
        let root = build_file_tree(&fs);
        let paths: Vec<&str> = tree_files(&root)
            .into_iter()
            .map(|i| fs[i].path.as_str())
            .collect();
        assert_eq!(paths, ["docs/x/y.md", "src/a.rs", "src/b.rs", "z.md"]);
        assert_eq!(tree_dir_keys(&root), ["docs", "src"]);
    }

    #[test]
    fn keeps_a_folders_collapse_key_when_a_merged_chain_lengthens() {
        let before = build_file_tree(&files(&["a/a.ts", "a/b/x.ts"]));
        assert_eq!(top_dir(&before).key, "a");
        // Revert a.ts: 'a' now holds only 'b' and compacts to 'a/b', keeping key 'a' so a
        // collapsed 'a' doesn't pop open on the refresh.
        let fs = files(&["a/b/x.ts"]);
        let after = build_file_tree(&fs);
        let row = top_dir(&after);
        assert_eq!(
            (row.name.as_str(), row.key.as_str(), row.path.as_str()),
            ("a/b", "a", "a/b")
        );
        assert_eq!(
            flatten_tree(&after, &set(&["a"])),
            [TreeRow::Dir {
                node: row,
                depth: 0
            }]
        );
    }

    #[test]
    fn ancestor_keys_reveal_a_file() {
        let fs = files(&["docs/deep/nested/y.md", "top.md", "docsx/z.md"]);
        let root = build_file_tree(&fs);
        assert_eq!(
            tree_ancestor_keys(&root, &fs, "docs/deep/nested/y.md"),
            ["docs"]
        );
        assert!(tree_ancestor_keys(&root, &fs, "top.md").is_empty());
        assert!(tree_ancestor_keys(&root, &fs, "nope.md").is_empty());
        // A sibling folder sharing a prefix isn't an ancestor.
        assert_eq!(tree_ancestor_keys(&root, &fs, "docsx/z.md"), ["docsx"]);
    }

    #[test]
    fn handles_an_empty_change_set() {
        let root = build_file_tree(&[]);
        assert!(flatten_tree(&root, &set(&[])).is_empty());
        assert_eq!(root.file_count, 0);
    }

    #[test]
    fn reconcile_selects_the_first_file_and_reveals_it() {
        let fs = files(&["src/deep/a.rs", "z.md"]);
        let tree = build_file_tree(&fs);
        let mut st = TreeState::default();
        st.collapse_all(&tree);
        assert!(st.reconcile(&tree, &fs));
        assert_eq!(st.selected.as_deref(), Some("src/deep/a.rs"));
        assert!(st.collapsed.is_empty(), "its folder opens");
        // A present selection is kept.
        st.selected = Some("z.md".into());
        assert!(!st.reconcile(&tree, &fs));
        assert_eq!(st.selected.as_deref(), Some("z.md"));
    }

    #[test]
    fn reconcile_moves_off_a_vanished_file_and_prunes_dead_keys() {
        let fs = files(&["a/x.rs", "b/y.rs"]);
        let tree = build_file_tree(&fs);
        let mut st = TreeState {
            selected: Some("gone.rs".into()),
            collapsed: set(&["b", "old"]),
        };
        assert!(st.reconcile(&tree, &fs));
        assert_eq!(st.selected.as_deref(), Some("a/x.rs"));
        assert_eq!(st.collapsed, set(&["b"]));
    }

    #[test]
    fn reconcile_with_no_files_keeps_the_selection() {
        let tree = build_file_tree(&[]);
        let mut st = TreeState {
            selected: Some("x".into()),
            collapsed: set(&["d"]),
        };
        assert!(!st.reconcile(&tree, &[]));
        assert_eq!(st.selected.as_deref(), Some("x"));
        assert!(st.collapsed.is_empty());
    }

    #[test]
    fn toggle_collapse_and_expand_all() {
        let fs = files(&["a/x.rs", "b/c/y.rs"]);
        let tree = build_file_tree(&fs);
        let mut st = TreeState::default();
        st.toggle("a");
        assert!(st.collapsed.contains("a"));
        st.toggle("a");
        assert!(st.collapsed.is_empty());
        st.collapse_all(&tree);
        assert_eq!(st.collapsed, set(&["a", "b"]));
        st.expand_all();
        assert!(st.collapsed.is_empty());
    }

    #[test]
    fn rename_labels_show_the_old_folder_only_when_it_changed() {
        let mut same = f("src/new.ts", 0, 0);
        same.old_path = Some("src/old.ts".into());
        assert_eq!(rename_label(&same), Some("old.ts"));
        let mut moved = f("b/r.ts", 0, 0);
        moved.old_path = Some("a/r.ts".into());
        assert_eq!(rename_label(&moved), Some("a/r.ts"));
        let mut top = f("r2.ts", 0, 0);
        top.old_path = Some("r.ts".into());
        assert_eq!(rename_label(&top), Some("r.ts"));
        assert_eq!(rename_label(&f("x", 0, 0)), None);
    }
}
