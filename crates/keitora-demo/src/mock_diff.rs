//! The mock backend's diff world: a deterministic change set per worktree and diff base,
//! built from a fixture of placeholder source files whose spans are exactly what the
//! backend's tree-sitter highlighter produces (`fixtures/diff_sources.json`, checked by a
//! test beside that highlighter).
//!
//! A change set mixes every status, a binary file, nested and compactable folders, uneven
//! del/add runs and several hunks per file. With `large`, a worktree also gets hundreds of
//! files and one very long diff, which is what the diff view virtualises.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use futures::channel::oneshot;

use keitora_surfaces::diff::{
    Compare, DiffBase, DiffBaseInfo, DiffFileSummary, DiffHunk, DiffLine, DiffLineKind, DiffStatus,
    FileDiff, Span,
};
use serde::Deserialize;

/// How many files the large change set has.
pub const LARGE_FILES: usize = 400;
/// How many lines the large change set's long file has (one hunk, every line added).
pub const LONG_FILE_LINES: usize = 20_000;
/// The long file's path in the large change set.
pub const LONG_FILE: &str = "Source/MyGame/Generated/Bindings.gen.cpp";
/// A long file under the highlight cap, so its rows carry spans (the scroll benchmark).
pub const SCHEMA_FILE: &str = "src/generated/schema.rs";
/// How many lines [`SCHEMA_FILE`] has.
pub const SCHEMA_FILE_LINES: usize = 8_000;
/// Like the engine, a file whose new side is bigger than this renders without spans.
pub const MAX_HIGHLIGHT_BYTES: usize = 512 * 1024;
/// A file the large change set marks truncated.
pub const TRUNCATED_FILE: &str = "src/generated/tables.rs";
/// A file that only differs in whitespace: absent from the summary when whitespace is hidden.
pub const WHITESPACE_FILE: &str = "src/ui/format.ts";

#[derive(Deserialize)]
struct Fixture {
    files: Vec<SourceFile>,
}

/// One placeholder source file and its highlight spans per line.
#[derive(Deserialize, Clone, Debug)]
pub struct SourceFile {
    pub path: String,
    pub lines: Vec<SourceLine>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct SourceLine {
    pub text: String,
    #[serde(default)]
    pub spans: Option<Vec<Span>>,
}

const FIXTURE: &str = include_str!("../fixtures/diff_sources.json");

/// The fixture's source files (parsed once).
pub fn sources() -> &'static [SourceFile] {
    static SOURCES: OnceLock<Vec<SourceFile>> = OnceLock::new();
    SOURCES.get_or_init(|| {
        // Compiled in and covered by tests, so a parse error is a bug.
        let f: Fixture = serde_json::from_str(FIXTURE).expect("bundled diff fixture parses");
        f.files
    })
}

/// The fixture file with `ext`'s language, falling back to the first.
fn source_for(path: &str) -> &'static SourceFile {
    let ext = path.rsplit('.').next().unwrap_or("");
    sources()
        .iter()
        .find(|s| s.path.rsplit('.').next() == Some(ext))
        .unwrap_or(&sources()[0])
}

/// A small deterministic generator (an LCG), seeded from names.
struct Rng(u64);

impl Rng {
    fn seeded(parts: &[&str]) -> Self {
        // FNV-1a over the parts, with a separator so ("ab","c") ≠ ("a","bc").
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for p in parts {
            for b in p.bytes().chain([0xff]) {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        Rng(h | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    /// A value in `lo..hi` (`hi > lo`).
    fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + (self.next() as usize) % (hi - lo)
    }
}

/// A worktree's full change set for one base and whitespace setting.
#[derive(Clone, Debug, Default)]
pub struct ChangeSet {
    /// The summary rows, in the order git would list them (unsorted).
    pub files: Vec<DiffFileSummary>,
    /// Each row's diff, by path.
    pub diffs: HashMap<String, Arc<FileDiff>>,
    /// Paths that are committed (`merge-base..HEAD`), the rest being uncommitted or untracked.
    pub committed: HashSet<String>,
}

impl ChangeSet {
    /// The committed rows only, as `diff_committed` returns them.
    pub fn committed_rows(&self) -> Vec<DiffFileSummary> {
        self.files
            .iter()
            .filter(|f| self.committed.contains(&f.path))
            .cloned()
            .collect()
    }
}

/// One file of a plan, before its diff is built.
struct PlanFile {
    path: String,
    old_path: Option<String>,
    status: DiffStatus,
    binary: bool,
    committed: bool,
    /// Hunks to build for a modified file.
    hunks: usize,
    truncated: bool,
    /// Lines for an added, untracked or deleted file (0: the source's own length).
    length: usize,
}

impl PlanFile {
    fn new(path: &str, status: DiffStatus) -> Self {
        PlanFile {
            path: path.to_string(),
            old_path: None,
            status,
            binary: false,
            committed: status != DiffStatus::Untracked,
            hunks: 2,
            truncated: false,
            length: 0,
        }
    }
}

/// The paths of the normal change set (relative to the worktree), before shuffling.
fn normal_plan(rng: &mut Rng) -> Vec<PlanFile> {
    use DiffStatus::*;
    let mut files = vec![
        PlanFile::new("src/engine/tick.rs", Modified),
        PlanFile::new("src/engine/physics/step.rs", Modified),
        PlanFile::new("src/ui/store.ts", Modified),
        PlanFile::new("src/ui/panels/settings/view.ts", Added),
        PlanFile::new("Source/MyGame/Private/MyPlayerController.cpp", Modified),
        PlanFile::new("native/ring.c", Deleted),
        PlanFile::new("docs/notes.md", Modified),
        PlanFile::new("docs/plans/old/frame/plan.md", Added),
        PlanFile::new("assets/icon.png", Modified),
        PlanFile::new("README.md", Modified),
        PlanFile::new("scratch/todo.md", Untracked),
    ];
    let mut same = PlanFile::new("src/engine/clock.rs", Renamed);
    same.old_path = Some("src/engine/timer.rs".into());
    same.hunks = 1;
    files.push(same);
    let mut moved = PlanFile::new("src/ui/widgets/store.ts", Renamed);
    moved.old_path = Some("src/ui/legacy/store.ts".into());
    moved.hunks = 0;
    files.push(moved);
    files[8].binary = true;
    // A few uncommitted edits, so the committed list is a strict subset.
    for f in files.iter_mut() {
        if f.status == Modified && rng.range(0, 3) == 0 {
            f.committed = false;
        }
    }
    files[0].hunks = 3;
    files
}

/// Drop a deterministic part of the normal plan, about one file in four, so worktrees and
/// bases differ from one another. The first file always stays, so a set is never empty.
fn thinned(plan: Vec<PlanFile>, rng: &mut Rng) -> Vec<PlanFile> {
    plan.into_iter()
        .enumerate()
        .filter(|(i, _)| *i == 0 || rng.range(0, 4) != 0)
        .map(|(_, f)| f)
        .collect()
}

/// The large change set: hundreds of files across nested folders, one long diff, and
/// one truncated file.
fn large_plan(rng: &mut Rng) -> Vec<PlanFile> {
    const EXTS: [&str; 5] = ["rs", "ts", "cpp", "c", "md"];
    let mut files = thinned(normal_plan(rng), rng);
    let mut long = PlanFile::new(LONG_FILE, DiffStatus::Added);
    long.length = LONG_FILE_LINES;
    files.push(long);
    let mut schema = PlanFile::new(SCHEMA_FILE, DiffStatus::Added);
    schema.length = SCHEMA_FILE_LINES;
    files.push(schema);
    let mut cut = PlanFile::new(TRUNCATED_FILE, DiffStatus::Modified);
    cut.truncated = true;
    files.push(cut);
    let mut i = 0;
    while files.len() < LARGE_FILES {
        let module = i % 12;
        let sub = (i / 12) % 5;
        let ext = EXTS[i % EXTS.len()];
        let path = format!("src/mod{module}/part{sub}/file{i}.{ext}");
        let status = match rng.range(0, 10) {
            0 => DiffStatus::Added,
            1 => DiffStatus::Deleted,
            2 => DiffStatus::Untracked,
            _ => DiffStatus::Modified,
        };
        let mut f = PlanFile::new(&path, status);
        f.hunks = rng.range(1, 4);
        files.push(f);
        i += 1;
    }
    files
}

/// The change set for a worktree under a base (`variant`: the resolved base's label, so a
/// base change shows a different set). `large` adds the large set's files.
pub fn change_set(
    project: &str,
    worktree: &str,
    variant: &str,
    large: bool,
    ignore_ws: bool,
) -> ChangeSet {
    let mut rng = Rng::seeded(&[project, worktree, variant]);
    let mut plan = if large {
        large_plan(&mut rng)
    } else {
        let normal = normal_plan(&mut rng);
        thinned(normal, &mut rng)
    };
    if !ignore_ws {
        let mut ws = PlanFile::new(WHITESPACE_FILE, DiffStatus::Modified);
        ws.hunks = 1;
        plan.push(ws);
    }
    let mut set = ChangeSet::default();
    for f in plan {
        let mut diff = build_diff(&f, &mut rng, f.path == WHITESPACE_FILE);
        if f.truncated || new_side_bytes(&diff) > MAX_HIGHLIGHT_BYTES {
            strip_spans(&mut diff);
        }
        let (added, deleted) = count(&diff);
        if f.committed {
            set.committed.insert(f.path.clone());
        }
        set.files.push(DiffFileSummary {
            path: f.path.clone(),
            old_path: f.old_path.clone(),
            status: f.status,
            added,
            deleted,
            binary: f.binary,
        });
        set.diffs.insert(f.path, Arc::new(diff));
    }
    set
}

/// The size of a diff's new side, as the engine would read it from the working tree.
fn new_side_bytes(d: &FileDiff) -> usize {
    d.hunks
        .iter()
        .flat_map(|h| &h.lines)
        .filter(|l| l.kind != DiffLineKind::Del)
        .map(|l| l.text.len() + 1)
        .sum()
}

fn strip_spans(d: &mut FileDiff) {
    for l in d.hunks.iter_mut().flat_map(|h| &mut h.lines) {
        l.spans = None;
    }
}

fn count(d: &FileDiff) -> (u32, u32) {
    let mut a = 0;
    let mut r = 0;
    for l in d.hunks.iter().flat_map(|h| &h.lines) {
        match l.kind {
            DiffLineKind::Add => a += 1,
            DiffLineKind::Del => r += 1,
            DiffLineKind::Context => {}
        }
    }
    (a, r)
}

fn line(
    src: &SourceLine,
    kind: DiffLineKind,
    old_no: Option<u32>,
    new_no: Option<u32>,
) -> DiffLine {
    DiffLine {
        kind,
        old_no,
        new_no,
        text: src.text.clone(),
        spans: src.spans.clone(),
    }
}

/// `n` lines of `src`, cycling past its end.
fn cycled(src: &SourceFile, n: usize) -> impl Iterator<Item = &SourceLine> {
    src.lines.iter().cycle().take(n)
}

fn build_diff(f: &PlanFile, rng: &mut Rng, whitespace: bool) -> FileDiff {
    if f.binary {
        return FileDiff {
            binary: true,
            truncated: false,
            hunks: Vec::new(),
        };
    }
    let src = source_for(&f.path);
    let len = if f.length > 0 {
        f.length
    } else {
        src.lines.len()
    };
    let whole = |kind: DiffLineKind| {
        let lines: Vec<DiffLine> = cycled(src, len)
            .enumerate()
            .map(|(i, l)| {
                let no = Some(i as u32 + 1);
                match kind {
                    DiffLineKind::Del => line(l, kind, no, None),
                    _ => line(l, kind, None, no),
                }
            })
            .collect();
        let n = lines.len() as u32;
        let header = match kind {
            DiffLineKind::Del => format!("@@ -1,{n} +0,0 @@"),
            _ => format!("@@ -0,0 +1,{n} @@"),
        };
        let (old_lines, new_lines) = match kind {
            DiffLineKind::Del => (n, 0),
            _ => (0, n),
        };
        FileDiff {
            binary: false,
            truncated: f.truncated,
            hunks: vec![DiffHunk {
                old_start: u32::from(kind == DiffLineKind::Del),
                old_lines,
                new_start: u32::from(kind != DiffLineKind::Del),
                new_lines,
                header,
                lines,
            }],
        }
    };
    match f.status {
        DiffStatus::Added | DiffStatus::Untracked => whole(DiffLineKind::Add),
        DiffStatus::Deleted => whole(DiffLineKind::Del),
        DiffStatus::Modified | DiffStatus::Renamed => FileDiff {
            binary: false,
            truncated: f.truncated,
            hunks: modified_hunks(src, f.hunks, rng, whitespace),
        },
    }
}

/// `count` hunks over `src` read as the new version: each has up to three context lines
/// either side of a change of `d` deletions (other lines of the file, standing in for the
/// old text) and `a` additions (the new lines), so runs are uneven.
fn modified_hunks(
    src: &SourceFile,
    count: usize,
    rng: &mut Rng,
    whitespace: bool,
) -> Vec<DiffHunk> {
    let n = src.lines.len();
    if count == 0 || n < 8 {
        return Vec::new();
    }
    let stride = n / count;
    let mut hunks = Vec::with_capacity(count);
    // Old line number minus new line number, as changes shift them apart.
    let mut shift: i64 = 0;
    // The first new-side line after the previous hunk, plus one unchanged line between.
    let mut free = 0;
    for h in 0..count {
        let lo = (h * stride).max(free);
        let start = lo + rng.range(0, (stride / 3).max(1));
        let ctx_before = 3.min(start - lo);
        let adds = if whitespace { 1 } else { rng.range(0, 4) };
        let dels = if whitespace {
            1
        } else {
            rng.range(usize::from(adds == 0), 4)
        };
        let change = start + ctx_before;
        let ctx_after = 3.min(n.saturating_sub(change + adds));
        if change + adds + ctx_after > n || change + adds > (h + 1) * stride + stride {
            break;
        }
        let new_start = (start + 1) as u32;
        let old_start = (start as i64 + 1 + shift) as u32;
        let mut lines = Vec::new();
        let (mut o, mut nn) = (old_start, new_start);
        for l in &src.lines[start..change] {
            lines.push(line(l, DiffLineKind::Context, Some(o), Some(nn)));
            o += 1;
            nn += 1;
        }
        for k in 0..dels {
            let del = if whitespace {
                // The new line with its indentation changed (no spans: the text moved).
                DiffLine {
                    kind: DiffLineKind::Del,
                    old_no: Some(o),
                    new_no: None,
                    text: format!("  {}", src.lines[change].text),
                    spans: None,
                }
            } else {
                line(
                    &src.lines[(change + n / 2 + k) % n],
                    DiffLineKind::Del,
                    Some(o),
                    None,
                )
            };
            lines.push(del);
            o += 1;
        }
        for l in &src.lines[change..change + adds] {
            lines.push(line(l, DiffLineKind::Add, None, Some(nn)));
            nn += 1;
        }
        for l in &src.lines[change + adds..change + adds + ctx_after] {
            lines.push(line(l, DiffLineKind::Context, Some(o), Some(nn)));
            o += 1;
            nn += 1;
        }
        let old_lines = o - old_start;
        let new_lines = nn - new_start;
        free = change + adds + ctx_after + 1;
        shift += dels as i64 - adds as i64;
        let context = src.lines[..start]
            .iter()
            .rev()
            .find(|l| {
                l.text.contains("fn ") || l.text.contains("class ") || l.text.contains("void ")
            })
            .map(|l| format!(" {}", l.text.trim()))
            .unwrap_or_default();
        hunks.push(DiffHunk {
            old_start,
            old_lines,
            new_start,
            new_lines,
            header: format!("@@ -{old_start},{old_lines} +{new_start},{new_lines} @@{context}"),
            lines,
        });
    }
    hunks
}

/// Refs the mock's repositories know: the mainline, a develop branch, and every worktree's
/// branch (and its `origin/` twin).
pub fn ref_known(name: &str, worktrees: &[String]) -> bool {
    matches!(name, "main" | "origin/main" | "develop" | "origin/develop")
        || worktrees
            .iter()
            .any(|w| name == w || name.strip_prefix("origin/") == Some(w.as_str()))
}

/// Resolve a configured base the way the live backend does, with its error texts.
pub fn resolve_base(spec: &DiffBase, worktree: &str, worktrees: &[String]) -> DiffBaseInfo {
    let found = |ref_name: &str, compare| DiffBaseInfo {
        ref_name: ref_name.to_string(),
        compare,
        error: None,
    };
    match spec {
        DiffBase::Auto => found("origin/main", Compare::MergeBase),
        DiffBase::Ref { name } if ref_known(name, worktrees) => found(name, Compare::Tip),
        DiffBase::Ref { name } => DiffBaseInfo {
            error: Some(format!("base ref '{name}' not found")),
            ..found(name, Compare::Tip)
        },
        DiffBase::ForkPoint { parent } if ref_known(parent, worktrees) => {
            found(parent, Compare::MergeBase)
        }
        DiffBase::ForkPoint { parent } => DiffBaseInfo {
            error: Some(format!("fork-point parent '{parent}' not found")),
            ..found(parent, Compare::MergeBase)
        },
        DiffBase::Upstream if worktree == "main" => DiffBaseInfo {
            error: Some("no upstream is configured for this branch".into()),
            ..found("", Compare::MergeBase)
        },
        DiffBase::Upstream => found(&format!("origin/{worktree}"), Compare::MergeBase),
    }
}

/// A diff read the mock can hold back or fail, for race and error tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiffRead {
    Summary,
    Committed,
    File,
    Base,
    Revision,
}

/// `(registry key, worktree)`.
pub type WorktreeKey = (String, String);

/// The mock's diff state: per-worktree overrides and edits, built change sets, watcher
/// holds, and the read knobs.
#[derive(Default)]
pub struct DiffWorld {
    /// Per-worktree base overrides (absent: the project default, which is Auto).
    pub bases: BTreeMap<WorktreeKey, DiffBase>,
    /// Edits `touch_diff` made, which re-seed the change set.
    pub edits: BTreeMap<WorktreeKey, u32>,
    /// Bumped by every edit and base change; part of the revision token.
    pub revs: BTreeMap<WorktreeKey, u64>,
    /// Built change sets, by worktree, variant and whitespace setting.
    cache: HashMap<(WorktreeKey, String, bool), Arc<ChangeSet>>,
    /// Live watcher holds.
    pub watchers: BTreeMap<WorktreeKey, u32>,
    /// Reads held back until released, with the senders that release them.
    pub held: BTreeMap<DiffRead, Vec<oneshot::Sender<()>>>,
    pub holding: BTreeSet<DiffRead>,
    /// Armed failures per read.
    pub fail: BTreeMap<DiffRead, u32>,
    /// Reads made, per kind.
    pub reads: BTreeMap<DiffRead, u32>,
}

impl DiffWorld {
    /// The worktree's resolved base.
    pub fn base(&self, wk: &WorktreeKey, worktrees: &[String]) -> DiffBaseInfo {
        let spec = self.bases.get(wk).cloned().unwrap_or_default();
        resolve_base(&spec, &wk.1, worktrees)
    }

    /// The worktree's change set under its current base and edits; `None` when the base
    /// doesn't resolve (the engine then returns nothing).
    pub fn change_set(
        &mut self,
        wk: &WorktreeKey,
        worktrees: &[String],
        large: bool,
        ignore_ws: bool,
    ) -> Option<Arc<ChangeSet>> {
        let base = self.base(wk, worktrees);
        if base.error.is_some() {
            return None;
        }
        let edits = self.edits.get(wk).copied().unwrap_or(0);
        let variant = format!("{}#{edits}", base.label());
        let key = (wk.clone(), variant, ignore_ws);
        // A worktree keeps only its current variant's sets (both whitespace settings), so
        // edits don't pile old change sets up.
        if !self.cache.contains_key(&key) {
            self.cache.retain(|(w, v, _), _| w != &key.0 || v == &key.1);
        }
        let set = self
            .cache
            .entry(key)
            .or_insert_with_key(|(wk, variant, ws)| {
                Arc::new(change_set(&wk.0, &wk.1, variant, large, *ws))
            });
        Some(set.clone())
    }

    /// The revision token: moves with every edit and base change.
    pub fn revision(&self, wk: &WorktreeKey) -> String {
        let rev = self.revs.get(wk).copied().unwrap_or(0);
        format!("{rev}:{}", wk.1)
    }

    pub fn bump(&mut self, wk: &WorktreeKey) {
        *self.revs.entry(wk.clone()).or_insert(0) += 1;
    }

    /// Count a read, and say whether it fails (an armed failure is used up) and whether
    /// it is held (then a receiver that resolves on release).
    pub fn begin_read(&mut self, kind: DiffRead) -> (bool, Option<oneshot::Receiver<()>>) {
        *self.reads.entry(kind).or_insert(0) += 1;
        let fail = match self.fail.get_mut(&kind) {
            Some(n) if *n > 0 => {
                *n -= 1;
                true
            }
            _ => false,
        };
        let hold = self.holding.contains(&kind).then(|| {
            let (tx, rx) = oneshot::channel();
            self.held.entry(kind).or_default().push(tx);
            rx
        });
        (fail, hold)
    }

    /// Stop holding `kind` and deliver every held read of it, in call order.
    pub fn release(&mut self, kind: DiffRead) {
        self.holding.remove(&kind);
        for tx in self.held.remove(&kind).unwrap_or_default() {
            let _ = tx.send(());
        }
    }
}

#[cfg(test)]
#[path = "mock_diff_tests.rs"]
mod tests;
