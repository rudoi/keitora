//! Tolerant reader for a worktree's `WORKFLOW_STATE.json` (the `/workflow` pipeline
//! state). The file's schema drifts across projects and over time, so this extracts a
//! small normalized core and degrades gracefully on anything unexpected. **Strictly
//! read-only: Keitora never creates, writes, renames, or deletes the file.**

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

use keitora_probe_counters::{Counter, Global, Probe};
use serde::Serialize;
use serde_json::Value;

/// Canonical `/workflow` stages, in order (index + 1 = ordinal). Sourced from the
/// `/workflow` command's state schema.
const CANONICAL_STAGES: [&str; 12] = [
    "plan",
    "refine",
    "fracture",
    "singletonize",
    "loss_check",
    "sequencing",
    "implementing",
    "testing",
    "staging",
    "review_gate",
    "finalization",
    "complete",
];

/// Age past which a non-`complete` stage renders as "stale" (muted). Staleness is a
/// display hint only — it never implies the worktree is idle.
const STALE_AFTER_MS: i64 = 6 * 60 * 60 * 1000;
/// Largest state file we will read.
const MAX_FILE_BYTES: u64 = 1 << 20;

/// The normalized core of a `WORKFLOW_STATE.json`, resilient to schema drift.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct WorkflowState {
    /// Trimmed; a canonical alias is applied, otherwise kept verbatim.
    pub stage: String,
    /// `1..=12` when the stage is canonical, else `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage_ordinal: Option<u32>,
    /// The canonical stage count (12) — for a "7/12"-style fallback display.
    pub stage_total: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage_detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// `branch` is present AND differs from the worktree's current branch (false if the
    /// current branch is unknown).
    pub branch_mismatch: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complexity: Option<String>,
    /// Epoch ms parsed from the file's `last_updated`, if any. NOT used for staleness
    /// (timezones are inconsistent across projects); `file_mtime` is authoritative.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_updated: Option<i64>,
    /// Epoch ms of the file's modification time — the authoritative age signal.
    pub file_mtime: i64,
    /// Older than [`STALE_AFTER_MS`] and not `complete`. Display hint only: **stale does
    /// NOT mean idle** — liveness comes from process/agent activity, never from this.
    pub stale: bool,
    /// Serving a last-good value because the most recent read failed (malformed/partial).
    pub unreadable: bool,
}

/// Normalize a raw stage string to `(display_stage, ordinal)`. A canonical or aliased
/// value yields the canonical name + its ordinal; anything else is kept verbatim (the
/// original trimmed string) with no ordinal.
pub fn normalize_stage(raw: &str) -> (String, Option<u32>) {
    let trimmed = raw.trim();
    let key = trimmed.to_lowercase().replace(['-', ' '], "_");
    let canonical = match key.as_str() {
        "implement" | "implementation" | "in_progress" => "implementing",
        "testing_and_staging" | "test_and_stage" | "test" => "testing",
        "stage" => "staging",
        "loss" | "losscheck" => "loss_check",
        "sequence" | "sequenced" => "sequencing",
        "review" | "reviewgate" => "review_gate",
        "finalize" | "finalisation" => "finalization",
        "done" | "completed" => "complete",
        "singletonized" => "singletonize",
        "fractured" => "fracture",
        "refined" | "refinement" => "refine",
        "planning" | "planned" => "plan",
        other => other,
    };
    if let Some(idx) = CANONICAL_STAGES.iter().position(|s| *s == canonical) {
        (canonical.to_string(), Some(idx as u32 + 1))
    } else {
        (trimmed.to_string(), None)
    }
}

/// `true` when a non-`complete` stage's file is older than [`STALE_AFTER_MS`].
pub fn is_stale(stage: &str, file_mtime_ms: i64, now_ms: i64) -> bool {
    stage != "complete" && now_ms.saturating_sub(file_mtime_ms) > STALE_AFTER_MS
}

/// Parse `last_updated` from a value: RFC3339 string, epoch ms, or epoch seconds
/// (< 10^11 is treated as seconds → ×1000). Anything else → `None`.
fn parse_last_updated(v: &Value) -> Option<i64> {
    match v {
        Value::String(s) => chrono::DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|dt| dt.timestamp_millis()),
        Value::Number(n) => n
            .as_i64()
            .map(|i| if i < 100_000_000_000 { i * 1000 } else { i }),
        _ => None,
    }
}

/// Zero-pad a numeric work id to 4 digits (`37` → `"0037"`).
fn pad4(n: i64) -> String {
    format!("{n:04}")
}

/// Resolve `work_number`: explicit `work_number`, else `task_id`, else the leading 4
/// digits of `plan_directory`'s last path segment.
fn work_number(obj: &serde_json::Map<String, Value>) -> Option<String> {
    if let Some(v) = obj.get("work_number") {
        match v {
            Value::String(s) if !s.trim().is_empty() => return Some(s.trim().to_string()),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    return Some(pad4(i));
                }
            }
            _ => {}
        }
    }
    if let Some(v) = obj.get("task_id") {
        match v {
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    return Some(pad4(i));
                }
            }
            Value::String(s) => {
                if let Ok(i) = s.trim().parse::<i64>() {
                    return Some(pad4(i));
                }
            }
            _ => {}
        }
    }
    if let Some(Value::String(dir)) = obj.get("plan_directory") {
        let seg = dir.trim_end_matches(['/', '\\']);
        let seg = seg.rsplit(['/', '\\']).next().unwrap_or(seg);
        let digits: String = seg.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.len() >= 4 {
            return Some(digits[..4].to_string());
        }
    }
    None
}

/// Length of an array field, preferring `implementation_progress.<key>` then top-level.
fn nested_or_top_len(
    obj: &serde_json::Map<String, Value>,
    nested_parent: &str,
    key: &str,
) -> Option<u32> {
    if let Some(Value::Object(ip)) = obj.get(nested_parent) {
        if let Some(Value::Array(a)) = ip.get(key) {
            return Some(a.len() as u32);
        }
    }
    if let Some(Value::Array(a)) = obj.get(key) {
        return Some(a.len() as u32);
    }
    None
}

/// Parse the normalized core from already-read file text. `None` when the document is not
/// a JSON object, or the required `stage` field is missing/empty. Never panics.
pub fn parse_workflow(
    text: &str,
    file_mtime_ms: i64,
    _now_ms: i64,
    current_branch: Option<&str>,
) -> Option<WorkflowState> {
    // Strip a leading UTF-8 BOM.
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let value: Value = serde_json::from_str(text).ok()?;
    let obj = value.as_object()?;

    // `stage` is required.
    let raw_stage = obj.get("stage").and_then(Value::as_str)?.trim();
    if raw_stage.is_empty() {
        return None;
    }
    let (stage, stage_ordinal) = normalize_stage(raw_stage);

    let stage_detail = obj
        .get("stage_detail")
        .and_then(Value::as_str)
        .map(|s| s.to_string());

    let branch = match obj.get("branch") {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    };
    let branch_mismatch = match (&branch, current_branch) {
        (Some(b), Some(cur)) => b != cur,
        _ => false,
    };

    let done = nested_or_top_len(obj, "implementation_progress", "completed_stages");
    let total = match obj.get("sequenced_stages") {
        Some(Value::Array(a)) => Some(a.len() as u32),
        _ => None,
    };
    let (done, total) = match total {
        Some(0) => (None, None),
        Some(t) => (done.map(|d| d.min(t)), Some(t)),
        None => (done, None),
    };

    let str_field = |k: &str| obj.get(k).and_then(Value::as_str).map(|s| s.to_string());

    Some(WorkflowState {
        stage,
        stage_ordinal,
        stage_total: CANONICAL_STAGES.len() as u32,
        stage_detail,
        work_number: work_number(obj),
        branch,
        branch_mismatch,
        done,
        total,
        pr_url: str_field("pr_url"),
        complexity: str_field("complexity"),
        last_updated: obj.get("last_updated").and_then(parse_last_updated),
        file_mtime: file_mtime_ms,
        stale: false, // set by the caller via is_stale (needs the normalized stage)
        unreadable: false,
    })
}

/// File mtime as epoch ms, or `None`.
fn mtime_ms(path: &Path) -> Option<i64> {
    let m = std::fs::metadata(path).ok()?;
    let t = m.modified().ok()?;
    let d = t.duration_since(UNIX_EPOCH).ok()?;
    Some(d.as_millis() as i64)
}

const STATE_FILENAME: &str = "WORKFLOW_STATE.json";

/// Max directory depth below the worktree root for discovery recursion.
const MAX_DISCOVERY_DEPTH: usize = 4;
/// Hard cap on directories visited during one discovery pass.
const MAX_DIRS_VISITED: usize = 2000;
/// Directory names skipped at every depth during discovery. Besides package and VCS
/// dirs, these are build output trees (Rust, Unreal) that can hold thousands of dirs and
/// never contain a workflow file.
const EXCLUDED_DIRS: [&str; 7] = [
    "node_modules",
    "target",
    ".git",
    "Saved",
    "Intermediate",
    "Binaries",
    "DerivedDataCache",
];
/// Re-run discovery at most this often while no file matches the current branch.
const PROBE_INTERVAL: Duration = Duration::from_secs(30);
/// Re-run discovery at most this often once a file matches — only to pick up a newer
/// workflow started on the same branch. Keeps the directory walk rare when settled.
const MATCHED_PROBE_INTERVAL: Duration = Duration::from_secs(300);

/// Read a file's recorded `branch` + mtime via [`parse_workflow`], so selection and display
/// agree. `None` when the file is unreadable, has no usable `stage`, or records no branch.
fn candidate_branch(path: &Path) -> Option<(String, i64)> {
    let mtime = mtime_ms(path)?;
    let st = parse_workflow(&read_capped(path)?, mtime, 0, None)?;
    Some((st.branch?, mtime))
}

/// Locate the worktree's active `WORKFLOW_STATE.json`: the newest file (by mtime; ties
/// broken by path) whose recorded `branch` equals `current_branch`. A worktree accumulates
/// state files from finished and other work, so a file that doesn't record the current
/// branch is never shown — not even at the root.
///
/// The walk is bounded and symlink-free: depth ≤ [`MAX_DISCOVERY_DEPTH`], ≤
/// [`MAX_DIRS_VISITED`] dirs, skipping [`EXCLUDED_DIRS`] and dot-dirs. Only files named
/// exactly `WORKFLOW_STATE.json` count.
pub fn discover(worktree: &Path, current_branch: &str) -> Option<PathBuf> {
    discover_counted(worktree, current_branch, Global, || false).unwrap_or(None)
}

/// A walk given up because its stop flag was set; it saw only part of the tree, so it
/// has no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aborted;

/// [`discover`], giving up between directories once `stop` is set, so whoever owns the
/// walking thread can let it go without waiting for the whole tree.
pub fn discover_until(
    worktree: &Path,
    current_branch: &str,
    stop: &AtomicBool,
) -> Result<Option<PathBuf>, Aborted> {
    discover_counted(worktree, current_branch, Global, || {
        stop.load(Ordering::SeqCst)
    })
}

/// [`discover`], counting the walk and every directory it reads into `probe`, and
/// checking `abort` before each directory.
fn discover_counted(
    worktree: &Path,
    current_branch: &str,
    probe: impl Probe,
    abort: impl Fn() -> bool,
) -> Result<Option<PathBuf>, Aborted> {
    probe.inc(Counter::DiscoverWalk);
    let mut best: Option<(i64, PathBuf)> = None;
    let mut visited = 0usize;
    let mut queue: Vec<(PathBuf, usize)> = vec![(worktree.to_path_buf(), 0)];
    while let Some((dir, depth)) = queue.pop() {
        if abort() {
            return Err(Aborted);
        }
        if visited >= MAX_DIRS_VISITED {
            break;
        }
        visited += 1;
        probe.inc(Counter::DirRead);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if ft.is_file() {
                if name != STATE_FILENAME {
                    continue;
                }
                let path = entry.path();
                if let Some((branch, mtime)) = candidate_branch(&path) {
                    let key = (mtime, path);
                    if branch == current_branch && best.as_ref().is_none_or(|b| key > *b) {
                        best = Some(key);
                    }
                }
            } else if ft.is_dir()
                && depth < MAX_DISCOVERY_DEPTH
                && !name.starts_with('.')
                && !EXCLUDED_DIRS.iter().any(|e| *e == name)
            {
                queue.push((entry.path(), depth + 1));
            }
        }
    }
    Ok(best.map(|(_, path)| path))
}

/// Per-worktree cached discovery + last-good state.
#[derive(Default)]
pub struct WorkflowSlot {
    path: Option<PathBuf>,
    /// The branch seen on the last tick; a change forces re-discovery.
    branch: Option<String>,
    last_good: Option<WorkflowState>,
    last_mtime: i64,
    /// When discovery was last queued; `None` until the first probe, which is therefore
    /// immediate. Never backdated: `Instant` counts from boot on Windows, so
    /// `now - interval` panics when the machine has been up for less than `interval`.
    /// "Due now" is always expressed as `None`.
    last_probe: Option<Instant>,
    /// A discovery job is queued or running; no second job is queued for the slot until
    /// it is installed. The job carries its own branch.
    pending: bool,
    /// Mtime of the root `WORKFLOW_STATE.json` at its last fast-path check (`None` when
    /// it was missing or never checked), so an unchanged root file is not re-parsed.
    root_seen: Option<i64>,
}

impl WorkflowSlot {
    /// Forget the selection (it no longer matches, or vanished).
    fn clear(&mut self) {
        self.path = None;
        self.last_good = None;
        self.last_mtime = 0;
    }
}

/// A directory walk to run off the caller's thread: find the newest workflow file under
/// `path` recording `branch` (see [`discover`]), then hand the result to
/// [`install_discovery`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryJob {
    pub path: PathBuf,
    pub branch: String,
}

/// Branch bookkeeping and the due check for one worktree's discovery. The only place
/// `slot.branch` and `slot.last_probe` advance. Returns a job when a walk is due (branch
/// changed, the selection vanished, or the probe interval elapsed) and none is pending
/// yet; the walk itself is the caller's to run, followed by [`install_discovery`].
///
/// While the branch is unknown or HEAD is detached no job is queued, so the current
/// selection is held.
pub fn queue_discovery(
    slot: &mut WorkflowSlot,
    worktree: &Path,
    branch: Option<&str>,
) -> Option<DiscoveryJob> {
    let known_branch = branch.filter(|b| !super::branch::is_detached(b));
    let branch_changed = slot.branch.as_deref() != branch;
    if branch_changed {
        slot.branch = branch.map(str::to_string);
        slot.last_mtime = 0;
        slot.root_seen = None;
    }

    let cur = known_branch?;
    let vanished = slot.path.as_ref().is_some_and(|p| !p.is_file());
    let interval = if slot.path.is_some() {
        MATCHED_PROBE_INTERVAL
    } else {
        PROBE_INTERVAL
    };
    let due = slot.last_probe.is_none_or(|at| at.elapsed() >= interval);
    if !(branch_changed || vanished || due) {
        return None;
    }
    if slot.pending {
        return None;
    }
    slot.pending = true;
    slot.last_probe = Some(Instant::now());
    Some(DiscoveryJob {
        path: worktree.to_path_buf(),
        branch: cur.to_string(),
    })
}

/// Apply a finished walk for `job_branch` to the slot; returns whether the selection
/// changed (a new file, or none any more). A result for a branch the slot has since left
/// is dropped and the slot made due on the next tick rather than after the probe
/// interval; otherwise `found` becomes the selection. A branch that left and came back
/// while the walk ran still gets the result, which is valid for it.
pub fn install_discovery(
    slot: &mut WorkflowSlot,
    job_branch: &str,
    found: Option<PathBuf>,
) -> bool {
    slot.pending = false;
    if slot.branch.as_deref() != Some(job_branch) {
        slot.last_probe = None;
        return false;
    }
    if found == slot.path {
        return false;
    }
    slot.clear();
    slot.path = found;
    // The walk may have started before a root file the fast path has since adopted;
    // forget the root check so a cleared selection looks at the root file again.
    slot.root_seen = None;
    true
}

/// Give up on a slot's queued or running walk without a result (the walk panicked or
/// could not be started): nothing is pending any more and the slot is due again.
pub fn abandon_discovery(slot: &mut WorkflowSlot) {
    slot.pending = false;
    slot.last_probe = None;
}

/// Queue, walk inline, install, then read: one worktree's workflow state with discovery
/// run synchronously on the calling thread.
#[cfg(test)]
fn read_workflow_blocking(
    slot: &mut WorkflowSlot,
    worktree: &Path,
    branch: Option<&str>,
    now_ms: i64,
) -> Option<WorkflowState> {
    if let Some(job) = queue_discovery(slot, worktree, branch) {
        let found = discover(&job.path, &job.branch);
        install_discovery(slot, &job.branch, found);
    }
    read_workflow(slot, worktree, branch, now_ms)
}

/// Read (and cache) one worktree's workflow state for this tick from the slot's current
/// selection. Never walks: selection changes come from [`install_discovery`], plus one
/// fast path — with nothing selected, a root `WORKFLOW_STATE.json` recording the current
/// branch is adopted at once (checked again only when its mtime changes).
///
/// Returns `None` when nothing is selected; a last-good value (with `unreadable=true`)
/// when the latest read failed; the fresh value on success. Never panics, never retries
/// in a loop.
///
/// `branch` is the worktree's current git branch, supplied by the caller (the activity
/// engine's pure-fs branch reader); the slot's branch bookkeeping is done by
/// [`queue_discovery`]. A selection rewritten to record another branch is dropped. While
/// the branch is unknown or HEAD is detached the current selection is held. This reader
/// never spawns a subprocess.
pub fn read_workflow(
    slot: &mut WorkflowSlot,
    worktree: &Path,
    branch: Option<&str>,
    now_ms: i64,
) -> Option<WorkflowState> {
    let known_branch = branch.filter(|b| !super::branch::is_detached(b));

    if let (None, Some(cur)) = (&slot.path, known_branch) {
        let root = worktree.join(STATE_FILENAME);
        let mtime = mtime_ms(&root);
        if mtime != slot.root_seen {
            slot.root_seen = mtime;
            if mtime.is_some()
                && candidate_branch(&root).is_some_and(|(recorded, _)| recorded == cur)
            {
                slot.path = Some(root);
            }
        }
    }

    let path = slot.path.clone()?;
    let Some(mtime) = mtime_ms(&path) else {
        // File vanished between discovery and read.
        slot.clear();
        return None;
    };

    // Unchanged since the last good read → reuse, only recomputing staleness.
    if mtime == slot.last_mtime {
        if let Some(mut good) = slot.last_good.clone() {
            good.stale = is_stale(&good.stage, good.file_mtime, now_ms);
            good.unreadable = false;
            return Some(good);
        }
    }

    let parsed = read_capped(&path)
        .and_then(|text| parse_workflow(&text, mtime, now_ms, known_branch))
        .map(|mut st| {
            st.stale = is_stale(&st.stage, st.file_mtime, now_ms);
            st
        });

    match parsed {
        // Rewritten to record another branch (or none): no longer ours.
        Some(st) if known_branch.is_some() && st.branch.as_deref() != known_branch => {
            slot.clear();
            None
        }
        Some(st) => {
            slot.last_mtime = mtime;
            slot.last_good = Some(st.clone());
            Some(st)
        }
        None => {
            // Keep serving the last good value, flagged unreadable; next tick retries. A
            // value read for another branch is not served: after a branch switch the old
            // selection's stage would show until the walk for the new branch installs.
            let ours = |good: &WorkflowState| {
                known_branch.is_none() || good.branch.as_deref() == known_branch
            };
            slot.last_good.clone().filter(ours).map(|mut good| {
                good.stale = is_stale(&good.stage, good.file_mtime, now_ms);
                good.unreadable = true;
                good
            })
        }
    }
}

/// Read at most [`MAX_FILE_BYTES`] of a file as UTF-8 (lossy); `None` on I/O error or an
/// over-size file.
fn read_capped(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX_FILE_BYTES).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// `now` as epoch ms.
pub fn now_ms() -> i64 {
    keitora_tasks::now_ms()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(v: Value, mtime: i64, now: i64) -> Option<WorkflowState> {
        parse_workflow(&v.to_string(), mtime, now, None).map(|mut s| {
            s.stale = is_stale(&s.stage, s.file_mtime, now);
            s
        })
    }

    #[test]
    fn normalizes_a_full_realistic_object() {
        let v = json!({
            "version": 1,
            "stage": "implementing",
            "stage_detail": "doing the thing",
            "work_number": "0037",
            "branch": "llm/x/0037-foo",
            "plan_directory": "plans/0037-foo",
            "pr_url": "https://github.com/o/r/pull/126",
            "complexity": "large",
            "last_updated": "2026-10-03T12:00:00Z",
            "sequenced_stages": ["a", "b", "c", "d"],
            "implementation_progress": { "completed_stages": ["a", "b"] }
        });
        let s = parse(v, 1_000, 1_000).unwrap();
        assert_eq!(s.stage, "implementing");
        assert_eq!(s.stage_ordinal, Some(7));
        assert_eq!(s.stage_total, 12);
        assert_eq!(s.done, Some(2));
        assert_eq!(s.total, Some(4));
        assert_eq!(s.work_number.as_deref(), Some("0037"));
        assert_eq!(s.complexity.as_deref(), Some("large"));
        assert!(s.last_updated.is_some());
        assert!(!s.stale);
    }

    #[test]
    fn done_prefers_nested_then_top_level_then_none() {
        let nested = json!({"stage":"x","sequenced_stages":[1,2,3],"implementation_progress":{"completed_stages":[1]}});
        assert_eq!(parse(nested, 0, 0).unwrap().done, Some(1));
        let top = json!({"stage":"x","sequenced_stages":[1,2],"completed_stages":[1,2,3]});
        // done clamped to total
        assert_eq!(parse(top, 0, 0).unwrap().done, Some(2));
        let none = json!({"stage":"x"});
        assert_eq!(parse(none, 0, 0).unwrap().done, None);
        let zero = json!({"stage":"x","sequenced_stages":[],"completed_stages":[1]});
        let z = parse(zero, 0, 0).unwrap();
        assert_eq!((z.done, z.total), (None, None));
    }

    #[test]
    fn wrong_typed_fields_drop_only_themselves() {
        let v = json!({"stage":"refine","stage_detail":5,"branch":null,"done":"nope","pr_url":[1]});
        let s = parse(v, 0, 0).unwrap();
        assert_eq!(s.stage, "refine");
        assert_eq!(s.stage_detail, None);
        assert_eq!(s.branch, None);
        assert_eq!(s.pr_url, None);
    }

    #[test]
    fn missing_or_bad_stage_or_non_object_yields_none() {
        assert!(parse(json!({"stage":""}), 0, 0).is_none());
        assert!(parse(json!({"stage":5}), 0, 0).is_none());
        assert!(parse(json!({"nostage":true}), 0, 0).is_none());
        assert!(parse(json!([1, 2, 3]), 0, 0).is_none());
        assert!(parse(json!("a string"), 0, 0).is_none());
        assert!(parse(json!(42), 0, 0).is_none());
    }

    #[test]
    fn bom_and_truncated() {
        let with_bom = format!("\u{FEFF}{}", json!({"stage":"plan"}));
        assert_eq!(parse_workflow(&with_bom, 0, 0, None).unwrap().stage, "plan");
        assert!(parse_workflow("{\"stage\":\"impl", 0, 0, None).is_none());
    }

    #[test]
    fn stage_alias_table_and_ordinals() {
        for (input, canon, ord) in [
            ("implement", "implementing", Some(7)),
            ("Implement", "implementing", Some(7)),
            ("in progress", "implementing", Some(7)),
            ("testing-and-staging", "testing", Some(8)),
            ("review gate", "review_gate", Some(10)),
            ("done", "complete", Some(12)),
            ("plan", "plan", Some(1)),
            ("complete", "complete", Some(12)),
        ] {
            let (s, o) = normalize_stage(input);
            assert_eq!((s.as_str(), o), (canon, ord), "input={input}");
        }
        // Unknown / custom stages keep verbatim, no ordinal.
        assert_eq!(normalize_stage("rescoped"), ("rescoped".to_string(), None));
        assert_eq!(
            normalize_stage("ux_mockup"),
            ("ux_mockup".to_string(), None)
        );
        assert_eq!(
            normalize_stage("  Rescoped  "),
            ("Rescoped".to_string(), None)
        );
    }

    #[test]
    fn work_number_fallback_chain() {
        assert_eq!(
            parse(json!({"stage":"x","work_number":"0037"}), 0, 0)
                .unwrap()
                .work_number
                .as_deref(),
            Some("0037")
        );
        assert_eq!(
            parse(json!({"stage":"x","task_id":37}), 0, 0)
                .unwrap()
                .work_number
                .as_deref(),
            Some("0037")
        );
        assert_eq!(
            parse(json!({"stage":"x","task_id":"37"}), 0, 0)
                .unwrap()
                .work_number
                .as_deref(),
            Some("0037")
        );
        assert_eq!(
            parse(json!({"stage":"x","plan_directory":"plans/0037-foo"}), 0, 0)
                .unwrap()
                .work_number
                .as_deref(),
            Some("0037")
        );
        assert_eq!(parse(json!({"stage":"x"}), 0, 0).unwrap().work_number, None);
    }

    #[test]
    fn last_updated_parsing() {
        let p = |v: Value| parse_last_updated(&v);
        assert!(p(json!("2026-10-03T12:00:00Z")).is_some());
        assert!(p(json!("2026-10-03T12:00:00+02:00")).is_some());
        assert_eq!(p(json!(1_700_000_000_000i64)), Some(1_700_000_000_000));
        assert_eq!(p(json!(1_700_000_000i64)), Some(1_700_000_000_000));
        assert_eq!(p(json!("garbage")), None);
        assert_eq!(p(json!(true)), None);
    }

    #[test]
    fn staleness_rules() {
        let hour = 3_600_000i64;
        assert!(!is_stale("implementing", 100 * hour, 100 * hour + 5 * hour)); // 5h fresh
        assert!(is_stale("implementing", 100 * hour, 100 * hour + 7 * hour)); // 7h stale
        assert!(!is_stale("complete", 0, 1000 * hour)); // complete never stale
        assert!(!is_stale("implementing", 200 * hour, 100 * hour)); // mtime in future
    }

    #[test]
    fn branch_mismatch_only_when_both_known() {
        let v = json!({"stage":"x","branch":"feature"});
        // No current branch → no mismatch.
        assert!(
            !parse_workflow(&v.to_string(), 0, 0, None)
                .unwrap()
                .branch_mismatch
        );
        assert!(
            parse_workflow(&v.to_string(), 0, 0, Some("main"))
                .unwrap()
                .branch_mismatch
        );
        assert!(
            !parse_workflow(&v.to_string(), 0, 0, Some("feature"))
                .unwrap()
                .branch_mismatch
        );
    }

    #[test]
    fn hostile_inputs_never_panic() {
        let inputs = [
            json!({}),
            json!({"stage":"x","implementation_progress":"notobject"}),
            json!({"stage":"x","implementation_progress":{"completed_stages":"nope"}}),
            json!({"stage":"x","sequenced_stages":{}}),
            json!({"stage":"   "}),
            json!({"stage":"x","last_updated":{}}),
            json!({"stage":"x","work_number":{}}),
            json!({"stage":"x","task_id":9_999_999_999i64}),
            json!({"stage":"\u{1F600}"}),
            json!(null),
        ];
        for v in inputs {
            let _ = parse_workflow(&v.to_string(), 0, 0, None); // must not panic
        }
    }

    const HOUR: i64 = 60 * 60 * 1000;

    /// Pretend the last probe happened just past `interval` ago. `checked_sub` because
    /// `Instant` can't go before boot; `None` (never probed) is due for every interval.
    fn age_probe(slot: &mut WorkflowSlot, interval: Duration) {
        slot.last_probe = Instant::now().checked_sub(interval + Duration::from_secs(1));
    }

    #[test]
    fn discovery_finds_a_nested_match_and_skips_excluded_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let sub = root.join("plans").join("0001-a");
        write_state(&sub, "plan", "me/feat");
        // Excluded dirs, dot-dirs and backup names never count, even on a match.
        write_state(&root.join("node_modules").join("pkg"), "plan", "me/feat");
        write_state(&root.join("Binaries").join("Win64"), "plan", "me/feat");
        write_state(&root.join("DerivedDataCache"), "plan", "me/feat");
        write_state(&root.join(".hidden"), "plan", "me/feat");
        std::fs::write(
            root.join("WORKFLOW_STATE-before-rebase.json"),
            r#"{"stage":"plan","branch":"me/feat"}"#,
        )
        .unwrap();
        assert_eq!(discover(root, "me/feat"), Some(sub.join(STATE_FILENAME)));
    }

    #[test]
    fn discovery_counts_one_walk_and_every_directory_it_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let sub = root.join("plans").join("wt");
        write_state(&sub, "plan", "me/feat");
        // Skipped dirs are never read.
        write_state(&root.join("node_modules").join("pkg"), "plan", "me/feat");
        write_state(&root.join(".hidden"), "plan", "me/feat");
        let reg = keitora_probe_counters::Registry::new();
        assert_eq!(
            discover_counted(root, "me/feat", &reg, || false),
            Ok(Some(sub.join(STATE_FILENAME)))
        );
        assert_eq!(reg.counter(Counter::DiscoverWalk), 1);
        // The root, `plans` and `plans/wt`.
        assert_eq!(reg.counter(Counter::DirRead), 3);
        discover_counted(root, "me/other", &reg, || false).unwrap();
        assert_eq!(reg.counter(Counter::DiscoverWalk), 2);
        assert_eq!(reg.counter(Counter::DirRead), 6);
    }

    #[test]
    fn a_walk_gives_up_between_directories_once_stopped() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(&root.join("a").join("b"), "plan", "me/feat");
        let stop = AtomicBool::new(true);
        assert_eq!(discover_until(root, "me/feat", &stop), Err(Aborted));
        // Stopped after the root: the nested file is never reached.
        let reg = keitora_probe_counters::Registry::new();
        let checks = std::cell::Cell::new(0);
        let abort = || {
            checks.set(checks.get() + 1);
            checks.get() > 1
        };
        assert_eq!(discover_counted(root, "me/feat", &reg, abort), Err(Aborted));
        assert_eq!(reg.counter(Counter::DirRead), 1);
        stop.store(false, Ordering::SeqCst);
        assert_eq!(
            discover_until(root, "me/feat", &stop),
            Ok(Some(root.join("a").join("b").join(STATE_FILENAME)))
        );
    }

    #[test]
    fn discovery_respects_the_depth_bound() {
        let tmp = tempfile::tempdir().unwrap();
        let deep = tmp.path().join("a").join("b").join("c").join("d").join("e");
        write_state(&deep, "plan", "me/feat");
        assert_eq!(discover(tmp.path(), "me/feat"), None);
    }

    #[test]
    fn a_root_file_for_another_branch_is_not_shown() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(root, "implementing", "me/finished");
        let mut slot = WorkflowSlot::default();
        assert!(read_workflow_blocking(&mut slot, root, Some("me/parking"), now_ms()).is_none());
        // A file that records no branch never matches either.
        std::fs::write(root.join(STATE_FILENAME), r#"{"stage":"plan"}"#).unwrap();
        assert_eq!(discover(root, "me/parking"), None);
    }

    #[test]
    fn a_nested_match_beats_a_root_file_for_other_work() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(root, "review_gate", "old/work");
        write_state(&root.join("FEATURE"), "implementing", "me/feature");
        let mut slot = WorkflowSlot::default();
        let st = read_workflow_blocking(&mut slot, root, Some("me/feature"), now_ms()).unwrap();
        assert_eq!(st.stage, "implementing");
        assert!(!st.branch_mismatch);
    }

    #[test]
    fn the_newest_match_wins_and_ties_break_by_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(&root.join("A"), "complete", "feat");
        std::thread::sleep(Duration::from_millis(20));
        write_state(&root.join("B"), "plan", "feat");
        let mut slot = WorkflowSlot::default();
        let st = read_workflow_blocking(&mut slot, root, Some("feat"), now_ms()).unwrap();
        assert_eq!(st.stage, "plan");
        // Equal mtimes resolve deterministically (largest path).
        let a = root.join("A").join(STATE_FILENAME);
        let b = root.join("B").join(STATE_FILENAME);
        let t = std::fs::metadata(&b).unwrap().modified().unwrap();
        std::fs::File::options()
            .write(true)
            .open(&a)
            .unwrap()
            .set_modified(t)
            .unwrap();
        assert_eq!(discover(root, "feat"), Some(b));
    }

    #[test]
    fn a_branch_change_rediscovers_immediately() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(&root.join("A"), "implementing", "br/a");
        write_state(&root.join("B"), "testing", "br/b");
        let mut slot = WorkflowSlot::default();
        let now = now_ms();
        let a = read_workflow_blocking(&mut slot, root, Some("br/a"), now).unwrap();
        assert_eq!(a.stage, "implementing");
        let b = read_workflow_blocking(&mut slot, root, Some("br/b"), now).unwrap();
        assert_eq!(b.stage, "testing");
        assert!(read_workflow_blocking(&mut slot, root, Some("me/parking"), now).is_none());
    }

    #[test]
    fn detached_head_holds_the_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(&root.join("F"), "finalization", "me/feat");
        let mut slot = WorkflowSlot::default();
        let now = now_ms() + 100 * HOUR;
        assert!(read_workflow_blocking(&mut slot, root, Some("me/feat"), now).is_some());
        // Mid-rebase: detached, and well past every probe interval.
        age_probe(&mut slot, MATCHED_PROBE_INTERVAL);
        let st = read_workflow_blocking(&mut slot, root, Some("0123456 (detached)"), now).unwrap();
        assert_eq!(st.stage, "finalization");
        assert!(!st.branch_mismatch);
        // Never matched and detached → nothing.
        let mut fresh = WorkflowSlot::default();
        assert!(
            read_workflow_blocking(&mut fresh, root, Some("0123456 (detached)"), now).is_none()
        );
    }

    #[test]
    fn a_file_rewritten_for_another_branch_drops_out() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(root, "implementing", "me/feat");
        let mut slot = WorkflowSlot::default();
        let now = now_ms();
        assert!(read_workflow_blocking(&mut slot, root, Some("me/feat"), now).is_some());
        std::thread::sleep(Duration::from_millis(20));
        write_state(root, "plan", "me/next");
        assert!(read_workflow_blocking(&mut slot, root, Some("me/feat"), now).is_none());
    }

    #[test]
    fn a_matched_selection_rewalks_only_on_the_slow_interval() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(&root.join("OLD"), "complete", "feat");
        let mut slot = WorkflowSlot::default();
        let now = now_ms();
        let old = read_workflow_blocking(&mut slot, root, Some("feat"), now).unwrap();
        assert_eq!(old.stage, "complete");
        // A new workflow starts on the same branch.
        std::thread::sleep(Duration::from_millis(20));
        write_state(&root.join("NEW"), "plan", "feat");
        age_probe(&mut slot, PROBE_INTERVAL);
        let held = read_workflow_blocking(&mut slot, root, Some("feat"), now).unwrap();
        assert_eq!(
            held.stage, "complete",
            "no re-walk at the fast interval once matched"
        );
        age_probe(&mut slot, MATCHED_PROBE_INTERVAL);
        let new = read_workflow_blocking(&mut slot, root, Some("feat"), now).unwrap();
        assert_eq!(new.stage, "plan");
    }

    #[test]
    fn a_fresh_slot_probes_on_its_first_tick_then_waits_for_the_interval() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut slot = WorkflowSlot::default();
        assert!(slot.last_probe.is_none(), "a new slot is never backdated");
        let now = now_ms();
        // Nothing yet: the first tick still queues a probe (and records when).
        let job = queue_discovery(&mut slot, root, Some("feat")).expect("first tick probes");
        assert_eq!(
            job,
            DiscoveryJob {
                path: root.to_path_buf(),
                branch: "feat".into()
            }
        );
        assert!(slot.last_probe.is_some());
        // Pending: no second job until the first is installed.
        assert!(queue_discovery(&mut slot, root, Some("feat")).is_none());
        let found = discover(&job.path, &job.branch);
        assert_eq!(found, None);
        assert!(!install_discovery(&mut slot, &job.branch, found));
        // A nested match appears (a root file would be adopted by the fast path), but the
        // unmatched interval has not elapsed.
        write_state(&root.join("sub"), "plan", "feat");
        assert!(queue_discovery(&mut slot, root, Some("feat")).is_none());
        assert!(read_workflow(&mut slot, root, Some("feat"), now).is_none());
        age_probe(&mut slot, PROBE_INTERVAL);
        let job = queue_discovery(&mut slot, root, Some("feat")).expect("due after interval");
        let found = discover(&job.path, &job.branch);
        assert!(install_discovery(&mut slot, &job.branch, found));
        assert_eq!(
            read_workflow(&mut slot, root, Some("feat"), now)
                .unwrap()
                .stage,
            "plan"
        );
    }

    #[test]
    fn a_pending_slot_is_not_requeued_even_when_due() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut slot = WorkflowSlot::default();
        let job = queue_discovery(&mut slot, root, Some("feat")).unwrap();
        assert!(slot.pending);
        age_probe(&mut slot, MATCHED_PROBE_INTERVAL);
        assert!(queue_discovery(&mut slot, root, Some("feat")).is_none());
        install_discovery(&mut slot, &job.branch, None);
        assert!(!slot.pending);
        // Installed and still past the interval: due again.
        assert!(queue_discovery(&mut slot, root, Some("feat")).is_some());
    }

    #[test]
    fn a_branch_change_while_pending_drops_the_stale_result_and_requeues_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(&root.join("A"), "implementing", "br/a");
        write_state(&root.join("B"), "testing", "br/b");
        let mut slot = WorkflowSlot::default();
        let now = now_ms();
        let job = queue_discovery(&mut slot, root, Some("br/a")).unwrap();
        // The branch moves on while the walk for `br/a` runs.
        assert!(queue_discovery(&mut slot, root, Some("br/b")).is_none());
        let found = discover(&job.path, &job.branch);
        assert!(found.is_some());
        assert!(!install_discovery(&mut slot, &job.branch, found));
        assert!(!slot.pending);
        assert!(
            slot.last_probe.is_none(),
            "a stale result leaves the slot due"
        );
        assert!(slot.path.is_none(), "a stale result is never selected");
        // Due on the very next tick, not after the probe interval.
        let job = queue_discovery(&mut slot, root, Some("br/b")).expect("requeued at once");
        assert_eq!(job.branch, "br/b");
        let found = discover(&job.path, &job.branch);
        assert!(install_discovery(&mut slot, &job.branch, found));
        assert_eq!(
            read_workflow(&mut slot, root, Some("br/b"), now)
                .unwrap()
                .stage,
            "testing"
        );
        // Settled: not due again until the interval.
        assert!(queue_discovery(&mut slot, root, Some("br/b")).is_none());
    }

    #[test]
    fn install_reports_changed_then_unchanged_on_a_matching_branch() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let sub = root.join("plans").join("x");
        write_state(&sub, "plan", "feat");
        let mut slot = WorkflowSlot::default();
        let now = now_ms();
        let job = queue_discovery(&mut slot, root, Some("feat")).unwrap();
        let found = discover(&job.path, &job.branch);
        assert_eq!(found, Some(sub.join(STATE_FILENAME)));
        assert!(install_discovery(&mut slot, &job.branch, found.clone()));
        assert_eq!(
            read_workflow(&mut slot, root, Some("feat"), now)
                .unwrap()
                .stage,
            "plan"
        );
        age_probe(&mut slot, MATCHED_PROBE_INTERVAL);
        let job = queue_discovery(&mut slot, root, Some("feat")).unwrap();
        assert!(!install_discovery(&mut slot, &job.branch, found));
        // An unchanged install keeps the cached read.
        assert!(slot.last_good.is_some());
    }

    #[test]
    fn the_root_fast_path_adopts_a_matching_root_file_without_walking() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(root, "implementing", "feat");
        let mut slot = WorkflowSlot::default();
        let now = now_ms();
        let st = read_workflow(&mut slot, root, Some("feat"), now).expect("root adopted");
        assert_eq!(st.stage, "implementing");
        assert_eq!(slot.path, Some(root.join(STATE_FILENAME)));
        assert!(slot.last_probe.is_none(), "no discovery was queued or run");
    }

    #[test]
    fn the_root_fast_path_ignores_another_branch_and_skips_an_unchanged_root_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(root, "review_gate", "old-work");
        let mut slot = WorkflowSlot::default();
        let now = now_ms();
        assert!(read_workflow(&mut slot, root, Some("feat"), now).is_none());
        assert!(slot.path.is_none());
        let seen = slot.root_seen.expect("the root file's mtime is remembered");
        // Make the root file match without touching its mtime: a skipped check never
        // notices, which proves the file is not re-parsed while `root_seen` holds.
        let file = root.join(STATE_FILENAME);
        let t = std::fs::metadata(&file).unwrap().modified().unwrap();
        write_state(root, "plan", "feat");
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(t)
            .unwrap();
        assert_eq!(mtime_ms(&file), Some(seen));
        assert!(read_workflow(&mut slot, root, Some("feat"), now).is_none());
        assert_eq!(slot.root_seen, Some(seen));
        assert!(slot.path.is_none());
        // A new mtime is noticed and the now-matching file adopted.
        std::thread::sleep(Duration::from_millis(20));
        filetime_bump(&file);
        assert_eq!(
            read_workflow(&mut slot, root, Some("feat"), now)
                .unwrap()
                .stage,
            "plan"
        );
        assert_ne!(slot.root_seen, Some(seen));
        // A branch change forgets the check, so the root file is looked at again.
        queue_discovery(&mut slot, root, Some("other"));
        assert!(slot.root_seen.is_none());
    }

    #[test]
    fn a_newer_nested_match_replaces_the_root_selection_after_install() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(root, "complete", "feat");
        let mut slot = WorkflowSlot::default();
        let now = now_ms();
        let job = queue_discovery(&mut slot, root, Some("feat")).unwrap();
        // The fast path shows the root file while the walk is still pending.
        assert_eq!(
            read_workflow(&mut slot, root, Some("feat"), now)
                .unwrap()
                .stage,
            "complete"
        );
        std::thread::sleep(Duration::from_millis(20));
        let nested = root.join("plans").join("next");
        write_state(&nested, "plan", "feat");
        let found = discover(&job.path, &job.branch);
        assert_eq!(found, Some(nested.join(STATE_FILENAME)));
        assert!(install_discovery(&mut slot, &job.branch, found));
        assert_eq!(
            read_workflow(&mut slot, root, Some("feat"), now)
                .unwrap()
                .stage,
            "plan"
        );
    }

    #[test]
    fn an_install_that_clears_the_selection_rechecks_the_root_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut slot = WorkflowSlot::default();
        let now = now_ms();
        // The walk is queued before the root file exists, so it will find nothing.
        let job = queue_discovery(&mut slot, root, Some("feat")).unwrap();
        let found = discover(&job.path, &job.branch);
        assert_eq!(found, None);
        // Meanwhile the root file appears and the fast path adopts it.
        write_state(root, "implementing", "feat");
        assert!(read_workflow(&mut slot, root, Some("feat"), now).is_some());
        assert!(slot.root_seen.is_some());
        // The late install clears the selection; the root file is adopted again at once
        // rather than after the next walk.
        assert!(install_discovery(&mut slot, &job.branch, found));
        assert!(slot.path.is_none());
        assert!(slot.root_seen.is_none());
        assert_eq!(
            read_workflow(&mut slot, root, Some("feat"), now)
                .unwrap()
                .stage,
            "implementing"
        );
    }

    #[test]
    fn an_abandoned_walk_clears_pending_and_is_due_again() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut slot = WorkflowSlot::default();
        queue_discovery(&mut slot, root, Some("br/a")).unwrap();
        assert!(queue_discovery(&mut slot, root, Some("br/b")).is_none());
        abandon_discovery(&mut slot);
        assert!(!slot.pending);
        assert!(slot.last_probe.is_none());
        assert!(queue_discovery(&mut slot, root, Some("br/b")).is_some());
    }

    fn write_state(dir: &Path, stage: &str, branch: &str) {
        std::fs::create_dir_all(dir).unwrap();
        let state = format!(r#"{{"stage":"{stage}","branch":"{branch}"}}"#);
        std::fs::write(dir.join(STATE_FILENAME), state).unwrap();
    }

    #[test]
    fn read_workflow_serves_last_good_on_corruption_then_none_on_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let file = root.join(STATE_FILENAME);
        std::fs::write(
            &file,
            r#"{"stage":"implementing","branch":"me/feat","sequenced_stages":[1,2,3]}"#,
        )
        .unwrap();
        let mut slot = WorkflowSlot::default();
        let now = now_ms();
        let first = read_workflow_blocking(&mut slot, root, Some("me/feat"), now).unwrap();
        assert_eq!(first.stage, "implementing");
        assert!(!first.unreadable);

        // Corrupt it (and bump mtime by rewriting) → last-good with unreadable=true.
        std::fs::write(&file, "{ broken").unwrap();
        // ensure mtime differs
        filetime_bump(&file);
        let second = read_workflow_blocking(&mut slot, root, Some("me/feat"), now);
        let second = second.expect("serves last good");
        assert_eq!(second.stage, "implementing");
        assert!(second.unreadable);

        // Delete → None.
        std::fs::remove_file(&file).unwrap();
        assert!(read_workflow_blocking(&mut slot, root, Some("me/feat"), now).is_none());
    }

    #[test]
    fn an_unreadable_selection_after_a_branch_switch_serves_nothing_from_the_old_branch() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_state(&root.join("A"), "implementing", "br/a");
        let mut slot = WorkflowSlot::default();
        let now = now_ms();
        let a = read_workflow_blocking(&mut slot, root, Some("br/a"), now).unwrap();
        assert_eq!(a.stage, "implementing");
        // The old selection turns unreadable as the branch switches, before the walk for
        // the new branch has installed.
        std::fs::write(root.join("A").join(STATE_FILENAME), "{ broken").unwrap();
        assert!(queue_discovery(&mut slot, root, Some("br/b")).is_some());
        assert_eq!(read_workflow(&mut slot, root, Some("br/b"), now), None);
        // On the branch it was read for, the last good value is still served.
        let mut held = WorkflowSlot::default();
        write_state(&root.join("C"), "testing", "br/c");
        assert!(read_workflow_blocking(&mut held, root, Some("br/c"), now).is_some());
        std::fs::write(root.join("C").join(STATE_FILENAME), "{ broken").unwrap();
        filetime_bump(&root.join("C").join(STATE_FILENAME));
        let st = read_workflow(&mut held, root, Some("br/c"), now).unwrap();
        assert!(st.unreadable && st.stage == "testing");
    }

    // Nudge mtime forward so the cache re-reads (resolution can be coarse).
    fn filetime_bump(path: &Path) {
        let _ = std::fs::OpenOptions::new().write(true).open(path);
        // Re-write to force a modified-time change on platforms with coarse resolution.
        std::thread::sleep(std::time::Duration::from_millis(10));
        let cur = std::fs::read(path).unwrap_or_default();
        std::fs::write(path, cur).unwrap();
    }
}
