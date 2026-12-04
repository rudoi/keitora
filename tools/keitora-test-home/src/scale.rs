//! The scale world's extras: the free-space rule for seeding it, the summary `create` checks
//! it against, and the churn generator that writes hook and task changes into a Test home
//! at a fixed rate.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use keitora_surfaces::{SessionState, World, SCALE_WORKTREE_COUNTS};
use keitora_tasks::path_key::{canonical, plain};
use keitora_tasks::UserConfig;

use crate::TestHome;

/// The free space a scale home needs on its volume before anything is created.
pub const SCALE_MIN_FREE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// The environment variable that names the scale home's root when no `DIR` is given.
pub const SCALE_HOME_ENV: &str = "KEITORA_SCALE_HOME_DIR";

/// The volume holding a path and its free bytes: `(volume, free)`.
pub type FreeSpace = (String, u64);

/// The volume holding `root` (the longest mount point that prefixes it, looking through the
/// not yet created tail of the path) and its free bytes.
pub fn free_space_of(root: &Path) -> Result<FreeSpace, String> {
    let mut existing = root;
    while !existing.exists() {
        existing = existing
            .parent()
            .ok_or_else(|| format!("{} has no existing parent folder", root.display()))?;
    }
    let target = plain(&canonical(existing));
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let key = |p: &Path| {
        let s = p.to_string_lossy().replace('\\', "/");
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    let want = key(&target);
    disks
        .list()
        .iter()
        .filter(|d| {
            let mount = key(d.mount_point());
            let mount = mount.trim_end_matches('/');
            want == mount || want.starts_with(&format!("{mount}/"))
        })
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| (d.mount_point().display().to_string(), d.available_space()))
        .ok_or_else(|| format!("no volume found for {}", root.display()))
}

/// Refuse (naming the volume and both numbers) unless the volume holding `root` has `min`
/// bytes free according to `free`, which tests replace with a fake.
pub fn check_free_space(
    root: &Path,
    min: u64,
    free: &dyn Fn(&Path) -> Result<FreeSpace, String>,
) -> Result<(), String> {
    let (volume, bytes) = free(root)?;
    if bytes >= min {
        return Ok(());
    }
    Err(format!(
        "not enough free space for a scale home on {volume}: {bytes} bytes free, {min} needed"
    ))
}

/// What a built scale home holds, counted from its registry and folders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScaleSummary {
    pub projects: usize,
    pub worktrees: usize,
    pub wide: usize,
    /// Worktrees with no workflow file.
    pub absent: usize,
    /// Worktrees whose workflow file names their own branch.
    pub matching: usize,
    /// Worktrees whose workflow file names another branch.
    pub mismatched: usize,
}

impl ScaleSummary {
    fn zero() -> ScaleSummary {
        ScaleSummary {
            projects: 0,
            worktrees: 0,
            wide: 0,
            absent: 0,
            matching: 0,
            mismatched: 0,
        }
    }

    /// What the scale world must hold: 11 projects, 62 worktrees, 12 wide, 16 / 31 / 15.
    pub fn expected() -> ScaleSummary {
        let world = World::scale();
        let mut s = ScaleSummary {
            projects: world.projects.len(),
            ..ScaleSummary::zero()
        };
        for p in &world.projects {
            for w in &p.worktrees {
                s.worktrees += 1;
                s.wide += usize::from(w.wide);
                match world.workflow_branch(&p.key, &w.name) {
                    None => s.absent += 1,
                    Some(b) if b == World::branch_of(p, &w.name) => s.matching += 1,
                    Some(_) => s.mismatched += 1,
                }
            }
        }
        s
    }
}

impl std::fmt::Display for ScaleSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} projects, {} worktrees, {} wide worktrees, workflow {} absent / {} matching / {} mismatched",
            self.projects, self.worktrees, self.wide, self.absent, self.matching, self.mismatched
        )
    }
}

/// One churn tick: a hook write for a worktree, or a rename of a project's task 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChurnAction {
    Hook {
        key: String,
        worktree: String,
        state: SessionState,
    },
    Rename {
        key: String,
        title: String,
    },
}

/// When tick `i` is due, from the start of a churn at `per_sec` ticks a second. A pure
/// function of `i`: a slow write never makes later ticks catch up.
pub fn churn_offset(i: u64, per_sec: u32) -> Duration {
    Duration::from_nanos((u128::from(i) * 1_000_000_000 / u128::from(per_sec)) as u64)
}

/// The counts a churn ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChurnTotals {
    pub writes: u64,
    pub renames: u64,
}

impl TestHome {
    /// What tick `i` of a churn does: the project is `i % 11`, the worktree `(i / 11) %`
    /// that project's count, the state `[Busy, Idle, Waiting][(i / 62) % 3]`; every fifth
    /// tick (`i % 5 == 4`) renames the project's task 1 instead.
    pub fn churn_tick(i: u64) -> ChurnAction {
        let projects = SCALE_WORKTREE_COUNTS.len() as u64;
        let p = (i % projects) as usize;
        let key = format!("proj-{:02}", p + 1);
        if i % 5 == 4 {
            return ChurnAction::Rename {
                key,
                title: format!("Write the parser {i}"),
            };
        }
        let w = ((i / projects) % SCALE_WORKTREE_COUNTS[p] as u64) as usize;
        let worktree = if w == 0 {
            key.clone()
        } else {
            format!("wt-{w}")
        };
        let total: u64 = SCALE_WORKTREE_COUNTS.iter().map(|c| *c as u64).sum();
        let state = [
            SessionState::Busy,
            SessionState::Idle,
            SessionState::Waiting,
        ][((i / total) % 3) as usize];
        ChurnAction::Hook {
            key,
            worktree,
            state,
        }
    }

    /// Do tick `i`'s write in this Test home (only under `home/<key>/tasks.db`).
    pub fn churn_apply(&self, i: u64) -> Result<ChurnAction, String> {
        let action = TestHome::churn_tick(i);
        match &action {
            ChurnAction::Hook {
                key,
                worktree,
                state,
            } => self.write_hook(key, worktree, *state)?,
            ChurnAction::Rename { key, title } => self.rename_task(key, 1, title)?,
        }
        Ok(action)
    }

    /// Churn at `per_sec` writes a second for `seconds` (`0`: until killed), each tick due
    /// at `start + i / per_sec` from one fixed `Instant`.
    pub fn churn(&self, per_sec: u32, seconds: u64) -> Result<ChurnTotals, String> {
        let start = Instant::now();
        let mut totals = ChurnTotals {
            writes: 0,
            renames: 0,
        };
        let ticks = seconds.saturating_mul(u64::from(per_sec));
        let mut i = 0u64;
        while seconds == 0 || i < ticks {
            let due = start + churn_offset(i, per_sec);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            match self.churn_apply(i)? {
                ChurnAction::Hook { .. } => totals.writes += 1,
                ChurnAction::Rename { .. } => totals.renames += 1,
            }
            i += 1;
        }
        Ok(totals)
    }

    /// The registry's project keys, in its order.
    pub fn registry_keys(&self) -> Result<Vec<String>, String> {
        let registry = UserConfig::load_from(&self.registry()).map_err(|e| e.to_string())?;
        Ok(registry.ordered_project_names())
    }

    /// Count what this Test home holds as a scale home: registered projects, worktree
    /// folders, wide ones (the deepest wide folder exists) and the workflow files' branches
    /// against each worktree's own.
    pub fn scale_summary(&self) -> Result<ScaleSummary, String> {
        let registry = UserConfig::load_from(&self.registry()).map_err(|e| e.to_string())?;
        let world = World::scale();
        let mut s = ScaleSummary {
            projects: registry.ordered_project_names().len(),
            ..ScaleSummary::zero()
        };
        for p in &world.projects {
            let main = &p.worktrees[0].name;
            for (w, wt) in p.worktrees.iter().enumerate() {
                let dir: PathBuf = if w == 0 {
                    self.root.join("repos").join(main)
                } else {
                    self.root
                        .join("repos")
                        .join(format!("{main}-wt"))
                        .join(&wt.name)
                };
                if !dir.is_dir() {
                    continue;
                }
                s.worktrees += 1;
                if dir.join("Content/g09/s09/a8").is_dir() {
                    s.wide += 1;
                }
                match std::fs::read_to_string(dir.join("WORKFLOW_STATE.json")) {
                    Err(_) => s.absent += 1,
                    Ok(text) => {
                        let v: serde_json::Value =
                            serde_json::from_str(&text).map_err(|e| e.to_string())?;
                        if v["branch"].as_str() == Some(World::branch_of(p, &wt.name).as_str()) {
                            s.matching += 1;
                        } else {
                            s.mismatched += 1;
                        }
                    }
                }
            }
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::WorldProject;

    #[test]
    fn churn_tick_schedule_and_action_mapping() {
        let hook = |i| match TestHome::churn_tick(i) {
            ChurnAction::Hook {
                key,
                worktree,
                state,
            } => (key, worktree, state),
            other => panic!("tick {i}: {other:?}"),
        };
        assert_eq!(
            hook(0),
            ("proj-01".into(), "proj-01".into(), SessionState::Busy)
        );
        assert_eq!(
            hook(1),
            ("proj-02".into(), "proj-02".into(), SessionState::Busy)
        );
        // Past one lap of the 11 projects: the next worktree of each.
        assert_eq!(
            hook(11),
            ("proj-01".into(), "wt-1".into(), SessionState::Busy)
        );
        // Past all 62 worktrees: the next state. Tick 62 is project 8 (62 % 11 = 7),
        // worktree (62 / 11) % 7 = 5.
        assert_eq!(
            hook(62),
            ("proj-08".into(), "wt-5".into(), SessionState::Idle)
        );
        assert_eq!(hook(125).2, SessionState::Waiting);
        assert_eq!(hook(186).2, SessionState::Busy);
        // Every project is reached.
        let keys: std::collections::HashSet<String> = (0..11)
            .map(|i| match TestHome::churn_tick(i) {
                ChurnAction::Hook { key, .. } | ChurnAction::Rename { key, .. } => key,
            })
            .collect();
        assert_eq!(keys.len(), 11);
    }

    #[test]
    fn churn_tick_renames_every_fifth_tick() {
        for i in 0..200u64 {
            let rename = matches!(TestHome::churn_tick(i), ChurnAction::Rename { .. });
            assert_eq!(rename, i % 5 == 4, "tick {i}");
        }
        assert_eq!(
            TestHome::churn_tick(4),
            ChurnAction::Rename {
                key: "proj-05".into(),
                title: "Write the parser 4".into()
            }
        );
    }

    #[test]
    fn churn_schedule_is_not_backdated() {
        for per_sec in [1, 4, 7, 50] {
            assert_eq!(churn_offset(0, per_sec), Duration::ZERO);
            assert_eq!(
                churn_offset(u64::from(per_sec), per_sec),
                Duration::from_secs(1)
            );
            let mut last = Duration::ZERO;
            for i in 1..500 {
                let at = churn_offset(i, per_sec);
                assert!(at > last, "tick {i} at {per_sec}/s");
                last = at;
            }
        }
        // Ticks are due at fixed offsets from the start, whatever came before.
        assert_eq!(churn_offset(3, 4), Duration::from_millis(750));
    }

    /// A scale home cut down to its first five projects of two worktrees each (a few
    /// git repos, no wide trees).
    fn reduced_world() -> World {
        let mut w = World::scale();
        w.projects.truncate(5);
        w.projects = w
            .projects
            .iter()
            .map(|p| WorldProject {
                worktrees: p
                    .worktrees
                    .iter()
                    .take(2)
                    .map(|wt| keitora_surfaces::WorldWorktree {
                        wide: false,
                        ..wt.clone()
                    })
                    .collect(),
                ..p.clone()
            })
            .collect();
        let keys = w.keys();
        w.tasks.retain(|t| keys.contains(&t.key));
        w.deps.retain(|(k, ..)| keys.contains(k));
        let projects = w.projects.clone();
        w.workflows.retain(|f| {
            projects
                .iter()
                .any(|p| p.key == f.key && p.worktrees.iter().any(|wt| wt.name == f.worktree))
        });
        w
    }

    #[test]
    #[allow(clippy::disallowed_methods)] // compares against the OS folder, read-only
    fn churn_writes_only_under_the_test_home() {
        let real = dirs::config_dir().map(|d| d.join("keitora").join("keitora.toml"));
        let stamp = |p: &Option<PathBuf>| {
            p.as_ref()
                .and_then(|p| std::fs::metadata(p).ok())
                .map(|m| (m.len(), m.modified().ok()))
        };
        let before = stamp(&real);
        let tmp = tempfile::TempDir::new().unwrap();
        let th = TestHome::create(&tmp.path().join("th"), &reduced_world()).unwrap();
        for i in 0..5 {
            th.churn_apply(i).unwrap();
        }
        // Tick 0 wrote a hook row, tick 4 renamed project 5's task 1, in the home's own DBs.
        let local =
            keitora_tasks::LocalStore::open_read_only(&th.task_db("proj-01").to_string_lossy())
                .unwrap();
        let rows = local.sessions_list().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].worktree, "proj-01");
        use futures::executor::block_on;
        use keitora_tasks::TaskBackend;
        let store = keitora_tasks::SqliteBackend::open_read_only(&th.task_db("proj-05")).unwrap();
        let t = block_on(store.get(1)).unwrap().unwrap();
        assert_eq!(t.task.title, "Write the parser 4");
        assert!(th.task_db("proj-01").starts_with(th.root()));
        assert_eq!(before, stamp(&real), "the real registry is untouched");
    }

    #[test]
    fn free_space_check_names_the_volume_and_both_numbers() {
        let fake =
            |bytes| move |_: &Path| -> Result<FreeSpace, String> { Ok(("V:/".into(), bytes)) };
        let root = Path::new("D:/scratch/scale-home");
        assert!(check_free_space(root, 100, &fake(100)).is_ok());
        let err = check_free_space(root, 100, &fake(99)).unwrap_err();
        assert!(
            err.contains("V:/") && err.contains("99") && err.contains("100"),
            "{err}"
        );
    }

    #[test]
    fn the_real_free_space_source_finds_a_volume_for_a_missing_folder() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (volume, _free) = free_space_of(&tmp.path().join("not").join("yet")).unwrap();
        assert!(!volume.is_empty());
    }

    /// The whole scale world on disk (36k folders, 62 checkouts): slow, so run on demand
    /// with `--ignored`.
    #[test]
    #[ignore = "builds the full scale world"]
    fn the_full_scale_world_holds_what_it_promises() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = TestHome::create(&tmp.path().join("th"), &World::scale()).unwrap();
        assert_eq!(th.scale_summary().unwrap(), ScaleSummary::expected());
    }

    #[test]
    fn the_expected_summary_is_11_62_12_16_31_15() {
        let s = ScaleSummary::expected();
        assert_eq!(
            (
                s.projects,
                s.worktrees,
                s.wide,
                s.absent,
                s.matching,
                s.mismatched
            ),
            (11, 62, 12, 16, 31, 15)
        );
    }
}
