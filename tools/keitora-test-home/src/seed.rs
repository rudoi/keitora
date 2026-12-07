//! Seeding a Test home from a [`World`]: its layout, a git repo per project with a
//! committed `keitora.toml`, the registry, the task stores, hook rows and drives; and the
//! seeders a test calls afterwards, as a hook or a `keitora` run in the Test home would.

use std::path::{Path, PathBuf};

use keitora_surfaces::tasks::TaskStatus;
use keitora_surfaces::{SessionState, WorktreeStatus};
use keitora_surfaces::{World, WorldProject, APP_ACTOR};
use keitora_tasks::git::git_command;
use keitora_tasks::path_key::{canonical, inside, plain};
use keitora_tasks::{CliKind, UserConfig};

use crate::layout::MARKER;
use crate::TestHome;

impl TestHome {
    /// Lay out `root` and seed it with `world`: every project becomes a git repo under
    /// `repos/` with a committed `keitora.toml`; `Available` worktrees beyond the main one
    /// are `git worktree add`s, `Missing` ones are configured with no folder. The marker is
    /// written last.
    pub(crate) fn build(root: &Path, world: &World) -> Result<TestHome, String> {
        std::fs::create_dir_all(root).map_err(io)?;
        let th = TestHome {
            root: plain(&canonical(root)),
        };
        for dir in [
            th.home(),
            th.config_home().join("keitora"),
            th.transfer(),
            th.root.join("repos"),
            th.root.join("ubt"),
            th.claude_config(),
            th.codex_home(),
            th.user().join("AppData").join("Roaming"),
            th.user().join("AppData").join("Local"),
            th.bin(),
            th.herdr_home(),
            th.tmp(),
        ] {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        // An empty global git config: the user's identity, hooks and signing never apply.
        std::fs::write(th.root.join(".gitconfig"), "").map_err(io)?;

        let mut registry = UserConfig {
            default_cli: Some(CliKind::Claude),
            ..UserConfig::default()
        };
        // The git repos are the expensive, path-independent part. Seed them once into a shared
        // template and copy them here; a world with no projects has nothing to copy. The cheap,
        // path-dependent part (registry, task stores, home dirs) is written per home below.
        if !world.projects.is_empty() {
            let template = crate::template::ensure_template(world)?;
            crate::template::clone_repos_into(&th, &template, world)?;
        }
        for project in &world.projects {
            let repo = th.root.join("repos").join(&project.worktrees[0].name);
            std::fs::create_dir_all(th.home().join(&project.key)).map_err(io)?;
            registry.register(&project.key, repo);
            th.write_tasks(&project.key, world)?;
            th.write_sessions(&project.key, world)?;
        }
        // The drives go after the registry: a bind only needs the task DB.
        for d in &world.drives {
            th.bind_drive(&d.key, &d.driver, &d.driven, d.pending)?;
        }
        registry.set_project_order(world.keys());
        registry.active.clone_from(&world.active);
        registry
            .save_to(&th.registry())
            .map_err(|e| e.to_string())?;
        std::fs::write(th.root.join(MARKER), "version = 1\n").map_err(io)?;
        Ok(th)
    }

    /// Fill `dir` (an existing worktree) with the wide synthetic tree: empty directories
    /// only, so git and the diff scan see nothing to track. Each of [`WIDE_TOPS`] holds
    /// `g00`..`g09`, each `s00`..`s09`, each `a0`..`a8`: [`WIDE_DIRS_PER_WORKTREE`] folders
    /// in all, nothing deeper, no dot-dir and no name workflow discovery skips.
    pub fn fill_wide_tree(dir: &Path) -> Result<(), String> {
        for top in WIDE_TOPS {
            for g in 0..10 {
                for s in 0..10 {
                    for a in 0..9 {
                        let path = dir
                            .join(top)
                            .join(format!("g{g:02}"))
                            .join(format!("s{s:02}"))
                            .join(format!("a{a}"));
                        std::fs::create_dir_all(path).map_err(io)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn create_project(&self, project: &WorldProject) -> Result<PathBuf, String> {
        let main = &project.worktrees[0].name;
        let repo = self.root.join("repos").join(main);
        std::fs::create_dir_all(&repo).map_err(io)?;
        std::fs::create_dir_all(self.home().join(&project.key)).map_err(io)?;
        let names: Vec<String> = project
            .worktrees
            .iter()
            .map(|w| format!("{:?}", w.name))
            .collect();
        let toml = format!(
            "[project]\nname = {name:?}\nworktrees_dir = \"../{main}-wt\"\n\n\
             [tasks]\ndb_path = \"../../home/{key}/tasks.db\"\nworktrees = [{list}]\n",
            name = project.resolved_name,
            key = project.key,
            list = names.join(", "),
        );
        std::fs::write(repo.join("keitora.toml"), toml).map_err(io)?;
        if project.worktrees.iter().any(|w| w.changes) {
            write_files(&repo, SEED_FILES)?;
        }
        self.git(&repo, &["init", "-q", "-b", "main"])?;
        self.git(&repo, &["add", "-A"])?;
        self.git(&repo, &["commit", "-q", "-m", "Initial commit"])?;
        for wt in project.worktrees.iter().skip(1) {
            if wt.status == WorktreeStatus::Available {
                let path = format!("../{main}-wt/{}", wt.name);
                self.git(&repo, &["worktree", "add", "-q", "-b", &wt.name, &path])?;
                let dir = self
                    .root
                    .join("repos")
                    .join(format!("{main}-wt"))
                    .join(&wt.name);
                if wt.changes {
                    self.make_changes(&dir)?;
                }
                if wt.wide {
                    TestHome::fill_wide_tree(&dir)?;
                }
            }
        }
        if project.worktrees[0].wide {
            TestHome::fill_wide_tree(&repo)?;
        }
        Ok(repo)
    }

    /// Write each of `project`'s worktrees' workflow stage in `world` as the
    /// `WORKFLOW_STATE.json` a `/workflow` run leaves, naming the worktree's branch.
    pub(crate) fn write_workflows(
        &self,
        project: &WorldProject,
        world: &World,
        repo: &Path,
    ) -> Result<(), String> {
        let main = &project.worktrees[0].name;
        for wt in &project.worktrees {
            let Some(stage) = world.stage_of(&project.key, &wt.name) else {
                continue;
            };
            if wt.status != WorktreeStatus::Available {
                continue; // a missing worktree has no folder to hold a workflow file
            }
            let dir = if wt.name == *main {
                repo.to_path_buf()
            } else {
                repo.join("..").join(format!("{main}-wt")).join(&wt.name)
            };
            let branch = world
                .workflow_branch(&project.key, &wt.name)
                .unwrap_or_else(|| World::branch_of(project, &wt.name));
            let state = serde_json::json!({
                "stage": stage,
                "branch": branch,
            });
            std::fs::write(dir.join("WORKFLOW_STATE.json"), state.to_string()).map_err(io)?;
        }
        Ok(())
    }

    /// Write `key`'s sessions in `world` as their agents' hooks would: each lane's current
    /// task is the active task claimed by it, if any.
    fn write_sessions(&self, key: &str, world: &World) -> Result<(), String> {
        for s in world.sessions_of(key) {
            let current = world
                .tasks_of(key)
                .into_iter()
                .find(|t| {
                    t.status == TaskStatus::Active && t.assigned_to.as_deref() == Some(&s.worktree)
                })
                .map(|t| t.id);
            self.write_session(key, &s.worktree, s.state, current)?;
        }
        Ok(())
    }

    /// Write `worktree`'s session in `key`'s task DB as its agent's hook would (creating the
    /// DB if no hook has yet).
    pub fn write_hook(&self, key: &str, worktree: &str, state: SessionState) -> Result<(), String> {
        self.write_session(key, worktree, state, None)
    }

    /// Write `worktree`'s hook row into the task DB at `db`, as its agent's hook would
    /// (which finds its DB through the project's config): refused unless `db` lies in this
    /// Test home.
    pub fn write_hook_at(
        &self,
        db: &Path,
        worktree: &str,
        state: SessionState,
    ) -> Result<(), String> {
        if !inside(&self.root, db) {
            return Err(format!(
                "the task store {} lies outside the Test home",
                db.display()
            ));
        }
        // A hook keeps the worktree's active task on its row.
        keitora_tasks::LocalStore::open(&db.to_string_lossy())
            .and_then(|local| {
                let task = local.active_task_id(worktree)?;
                local.session_upsert(worktree, state.as_str(), task, None)
            })
            .map_err(|e| e.to_string())
    }

    fn write_session(
        &self,
        key: &str,
        worktree: &str,
        state: SessionState,
        current_task: Option<i64>,
    ) -> Result<(), String> {
        let db = self.task_db(key);
        keitora_tasks::LocalStore::open(&db.to_string_lossy())
            .and_then(|local| local.session_upsert(worktree, state.as_str(), current_task, None))
            .map_err(|e| e.to_string())
    }

    /// Write `key`'s tasks in `world` into its task DB as the app created them and their
    /// worktrees worked them: created in id order, dependencies added, then each claimed,
    /// finished, shelved or dispatched.
    fn write_tasks(&self, key: &str, world: &World) -> Result<(), String> {
        use futures::executor::block_on;
        use keitora_tasks::TaskBackend;
        let tasks = world.tasks_of(key);
        if tasks.is_empty() {
            return Ok(());
        }
        let err = |e: keitora_tasks::BackendError| e.to_string();
        let store = self.task_store(key)?;
        for t in &tasks {
            let made =
                block_on(store.create(APP_ACTOR, &t.title, "", t.priority.as_str(), &[], None))
                    .map_err(err)?;
            if made.id != t.id {
                return Err(format!("task {} was created as #{}", t.id, made.id));
            }
        }
        for (_, task, on) in world.deps.iter().filter(|(k, _, _)| k == key) {
            block_on(store.add_dep(*task, *on, APP_ACTOR)).map_err(err)?;
        }
        for t in &tasks {
            let to = t.assigned_to.as_deref();
            match (t.status, to) {
                (TaskStatus::Active, Some(wt)) => {
                    block_on(store.claim(t.id, wt)).map_err(err)?;
                }
                (TaskStatus::Done, Some(wt)) => {
                    block_on(store.claim(t.id, wt)).map_err(err)?;
                    block_on(store.set_done(t.id, wt)).map_err(err)?;
                }
                (TaskStatus::Backlog, _) => {
                    block_on(store.backlog(t.id, APP_ACTOR)).map_err(err)?
                }
                (TaskStatus::Open, Some(wt)) if t.dispatched => {
                    block_on(store.dispatch_reserve(t.id, APP_ACTOR, wt)).map_err(err)?;
                    block_on(store.dispatch_log_add(t.id, wt, "dispatched", "")).map_err(err)?;
                }
                (TaskStatus::Open, None) => {}
                (status, to) => {
                    return Err(format!(
                        "task {} can't be seeded as {status:?} on {to:?}",
                        t.id
                    ))
                }
            }
        }
        Ok(())
    }

    /// `key`'s task DB opened for writing: the Test home's own.
    fn task_store(&self, key: &str) -> Result<keitora_tasks::SqliteBackend, String> {
        keitora_tasks::SqliteBackend::open(&self.task_db(key).to_string_lossy())
            .map_err(|e| e.to_string())
    }

    /// Rename task `id` in `key`'s task DB, as a `keitora task` run in a shell in the
    /// Test home would.
    pub fn rename_task(&self, key: &str, id: i64, title: &str) -> Result<(), String> {
        use keitora_tasks::TaskBackend;
        let store = self.task_store(key)?;
        let upd = keitora_tasks::TaskUpdate {
            title: Some(title.to_string()),
            ..Default::default()
        };
        futures::executor::block_on(store.update(id, "shell", &upd)).map_err(|e| e.to_string())
    }

    /// `key`'s task DB opened for writing, as a hook or a CLI opens it: the Test home's own.
    fn local_store(&self, key: &str) -> Result<keitora_tasks::LocalStore, String> {
        keitora_tasks::LocalStore::open(&self.task_db(key).to_string_lossy())
            .map_err(|e| e.to_string())
    }

    /// Bind `driver` to drive `driven` in `key`'s task DB, as a CLI `keitora drive` would,
    /// then file `pending` permission prompts to run a command, as the driven agent's hook
    /// would.
    pub fn bind_drive(
        &self,
        key: &str,
        driver: &str,
        driven: &str,
        pending: u32,
    ) -> Result<(), String> {
        let local = self.local_store(key)?;
        local
            .drive_bind(driver, driven, None, false)
            .map_err(|e| e.to_string())?;
        for _ in 0..pending {
            local
                .drive_prompt_insert(&keitora_tasks::NewDrivePrompt {
                    driven: driven.into(),
                    provider: "claude".into(),
                    kind: "permission".into(),
                    tool_name: "Bash".into(),
                    tool_input: "{}".into(),
                    summary: "run a command".into(),
                    hook_pid: None,
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// File a drive request in `key`'s task DB as the driver's CLI would (the drive must be
    /// bound to `requested_by`); the row's id.
    pub fn file_request(
        &self,
        key: &str,
        kind: &str,
        worktree: &str,
        requested_by: &str,
        payload: &serde_json::Value,
    ) -> Result<i64, String> {
        self.local_store(key)?
            .drive_request_add(kind, worktree, requested_by, payload, false)
            .map(|r| r.id)
            .map_err(|e| e.to_string())
    }

    /// File a `pending` dispatch request into `key`'s task DB, as `keitora task dispatch`
    /// does (`dispatch_request_add`); its id.
    pub fn file_dispatch_request(
        &self,
        key: &str,
        task_id: i64,
        worktree: &str,
        requested_by: &str,
    ) -> Result<i64, String> {
        self.local_store(key)?
            .dispatch_request_add(task_id, worktree, requested_by)
            .map(|r| r.id)
            .map_err(|e| e.to_string())
    }

    /// Give a worktree every kind of change the diff view shows: a commit that modifies,
    /// adds, deletes and renames files, then an uncommitted edit on top and an untracked file.
    fn make_changes(&self, dir: &Path) -> Result<(), String> {
        write_files(dir, COMMITTED_EDITS)?;
        std::fs::remove_file(dir.join("docs/retired.md")).map_err(io)?;
        std::fs::rename(dir.join("src/old_panel.ts"), dir.join("src/panel.ts")).map_err(io)?;
        write_files(dir, &[("src/panel.ts", RENAMED_PANEL)])?;
        self.git(dir, &["add", "-A"])?;
        self.git(
            dir,
            &["commit", "-q", "-m", "Rework the clock and the panel"],
        )?;
        write_files(dir, UNCOMMITTED_EDITS)?;
        Ok(())
    }

    /// Run `git` in `cwd` with no user or system configuration and no inherited repo.
    pub(crate) fn git(&self, cwd: &Path, args: &[&str]) -> Result<(), String> {
        let out = git_command()
            .current_dir(cwd)
            .env("GIT_CONFIG_GLOBAL", self.root.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .args([
                "-c",
                "user.name=Keitora",
                "-c",
                "user.email=user@example.com",
            ])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .output()
            .map_err(|e| format!("running git: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
}

/// The top-level folders of a wide worktree.
pub const WIDE_TOPS: [&str; 3] = ["Content", "Plugins", "DerivedDataCache"];

/// Folders in one wide worktree: per top, 1 + 10 + 100 + 900.
pub const WIDE_DIRS_PER_WORKTREE: usize = 3 * 1011;

/// The files a project with changed worktrees starts with, in its initial commit.
const SEED_FILES: &[(&str, &str)] = &[
    (
        "src/clock.rs",
        "//! A fixed-step clock.\n\npub struct Clock {\n    steps: u64,\n}\n\nimpl Clock {\n    pub fn new() -> Self {\n        Clock { steps: 0 }\n    }\n\n    pub fn tick(&mut self) {\n        self.steps += 1;\n    }\n\n    pub fn steps(&self) -> u64 {\n        self.steps\n    }\n}\n",
    ),
    (
        "src/old_panel.ts",
        "// The settings panel's state.\nexport interface Panel {\n  open: boolean;\n  width: number;\n}\n\nexport function toggle(p: Panel): Panel {\n  return { ...p, open: !p.open };\n}\n\nexport function widen(p: Panel, by: number): Panel {\n  return { ...p, width: p.width + by };\n}\n",
    ),
    (
        "docs/retired.md",
        "# Retired notes\n\nThese notes are no longer used.\n",
    ),
];

/// The committed half of a changed worktree: a modified file and an added one (the delete and
/// the rename are done by [`TestHome::make_changes`]).
const COMMITTED_EDITS: &[(&str, &str)] = &[
    (
        "src/clock.rs",
        "//! A fixed-step clock.\n\npub struct Clock {\n    steps: u64,\n    paused: bool,\n}\n\nimpl Clock {\n    pub fn new() -> Self {\n        Clock { steps: 0, paused: false }\n    }\n\n    pub fn tick(&mut self) {\n        if !self.paused {\n            self.steps += 1;\n        }\n    }\n\n    pub fn steps(&self) -> u64 {\n        self.steps\n    }\n}\n",
    ),
    (
        "src/timer.rs",
        "//! Counts down to zero.\n\npub fn remaining(total: u32, elapsed: u32) -> u32 {\n    total.saturating_sub(elapsed)\n}\n",
    ),
];

/// The renamed panel: mostly the old file (so git pairs the rename), one function changed.
const RENAMED_PANEL: &str = "// The settings panel's state.\nexport interface Panel {\n  open: boolean;\n  width: number;\n}\n\nexport function toggle(p: Panel): Panel {\n  return { ...p, open: !p.open };\n}\n\nexport function widen(p: Panel, by: number): Panel {\n  return { ...p, width: Math.max(0, p.width + by) };\n}\n";

/// The uncommitted half: an edit on top of the committed change, and an untracked file.
const UNCOMMITTED_EDITS: &[(&str, &str)] = &[
    (
        "src/clock.rs",
        "//! A fixed-step clock.\n\npub struct Clock {\n    steps: u64,\n    paused: bool,\n}\n\nimpl Clock {\n    pub fn new() -> Self {\n        Clock { steps: 0, paused: false }\n    }\n\n    pub fn tick(&mut self) {\n        if !self.paused {\n            self.steps += 1;\n        }\n    }\n\n    pub fn pause(&mut self, paused: bool) {\n        self.paused = paused;\n    }\n\n    pub fn steps(&self) -> u64 {\n        self.steps\n    }\n}\n",
    ),
    (
        "notes/draft-plan.md",
        "# Draft\n\n- pause the clock while the panel is open\n",
    ),
];

/// Write `files` (relative path, contents) under `dir`, creating folders as needed.
fn write_files(dir: &Path, files: &[(&str, &str)]) -> Result<(), String> {
    for (rel, text) in files {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        std::fs::write(path, text).map_err(io)?;
    }
    Ok(())
}

pub(crate) fn io(e: std::io::Error) -> String {
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_tasks::Config;

    fn standard(tmp: &Path) -> TestHome {
        TestHome::create(&tmp.join("th"), &World::standard()).unwrap()
    }

    /// `git` output in `dir`, with the Test home's empty global config.
    fn git_out(sb: &TestHome, dir: &Path, args: &[&str]) -> String {
        let out = git_command()
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", sb.root().join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn a_changed_worktree_has_committed_uncommitted_and_untracked_changes() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sb = standard(tmp.path());
        let alpha = sb.root().join("repos").join("proj-wt").join("alpha");
        // One commit past main: modified, added, deleted and a rename git pairs.
        let committed = git_out(
            &sb,
            &alpha,
            &["diff", "--name-status", "-M", "main", "HEAD"],
        );
        let mut lines: Vec<&str> = committed.lines().collect();
        lines.sort_unstable();
        assert_eq!(lines.len(), 4, "{committed}");
        assert!(lines.contains(&"A	src/timer.rs"), "{committed}");
        assert!(lines.contains(&"D	docs/retired.md"), "{committed}");
        assert!(lines.contains(&"M	src/clock.rs"), "{committed}");
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with('R') && l.ends_with("src/panel.ts")),
            "{committed}"
        );
        // On top: an uncommitted edit and an untracked file.
        let status = git_out(&sb, &alpha, &["status", "--porcelain"]);
        assert!(status.contains(" M src/clock.rs"), "{status}");
        assert!(status.contains("?? notes/"), "{status}");
        // The main worktree and other projects stay clean.
        let main = sb.root().join("repos").join("proj");
        assert!(git_out(&sb, &main, &["status", "--porcelain"]).is_empty());
        let other = sb.root().join("repos").join("other-proj");
        assert!(!other.join("src").exists());
    }

    #[test]
    fn a_created_test_home_resolves_to_its_world() {
        let tmp = tempfile::TempDir::new().unwrap();
        let world = World::standard();
        let sb = standard(tmp.path());
        let sb = TestHome::open(sb.root()).unwrap();
        let registry = UserConfig::load_from(&sb.registry()).unwrap();
        assert_eq!(registry.ordered_project_names(), world.keys());
        assert_eq!(registry.active.as_deref(), Some("proj"));
        for project in &world.projects {
            let pc =
                keitora_tasks::effective_config(&registry.projects[&project.key], &sb.path_roots())
                    .unwrap();
            assert_eq!(pc.project.name, project.resolved_name);
            assert!(
                inside(sb.root(), &pc.tasks.db_path),
                "{}",
                pc.tasks.db_path.display()
            );
            let got: Vec<(String, WorktreeStatus, CliKind)> = Config::from_project(pc)
                .resolved_worktrees_with(&registry)
                .unwrap()
                .into_iter()
                .map(|w| {
                    let status = serde_json::from_value(serde_json::to_value(w.status).unwrap());
                    (w.name, status.unwrap(), w.cli)
                })
                .collect();
            let want: Vec<(String, WorktreeStatus, CliKind)> = project
                .worktrees
                .iter()
                .map(|w| (w.name.clone(), w.status, CliKind::Claude))
                .collect();
            assert_eq!(got, want, "{}", project.key);
        }
    }

    #[test]
    fn a_created_test_home_holds_the_world_s_hook_rows_in_each_task_db() {
        let tmp = tempfile::TempDir::new().unwrap();
        let world = World::standard();
        let sb = standard(tmp.path());
        let registry = UserConfig::load_from(&sb.registry()).unwrap();
        for project in &world.projects {
            let pc =
                keitora_tasks::effective_config(&registry.projects[&project.key], &sb.path_roots())
                    .unwrap();
            let want: Vec<(String, String)> = world
                .sessions_of(&project.key)
                .iter()
                .map(|s| (s.worktree.clone(), s.state.as_str().to_string()))
                .collect();
            if want.is_empty() {
                assert!(
                    !pc.tasks.db_path.exists(),
                    "{}: no rows, no DB",
                    project.key
                );
                continue;
            }
            assert_eq!(
                plain(&canonical(&pc.tasks.db_path)),
                plain(&canonical(&sb.task_db(&project.key)))
            );
            let local =
                keitora_tasks::LocalStore::open_read_only(&pc.tasks.db_path.to_string_lossy())
                    .unwrap();
            let mut got: Vec<(String, String)> = local
                .sessions_list()
                .unwrap()
                .into_iter()
                .map(|r| (r.worktree, r.state))
                .collect();
            got.sort();
            let mut want = want;
            want.sort();
            assert_eq!(got, want, "{}", project.key);
        }
    }

    #[test]
    fn a_test_home_of_a_world_with_tasks_holds_its_task_store() {
        use futures::executor::block_on;
        use keitora_tasks::TaskBackend;
        let tmp = tempfile::TempDir::new().unwrap();
        let sb = TestHome::create(&tmp.path().join("th"), &World::standard().with_tasks()).unwrap();
        let store = keitora_tasks::SqliteBackend::open_read_only(&sb.task_db("proj")).unwrap();
        let status = |id| block_on(store.get(id)).unwrap().unwrap();
        assert_eq!(status(3).task.status, "active");
        assert_eq!(status(3).task.assigned_to.as_deref(), Some("alpha"));
        assert_eq!(status(4).task.status, "done");
        assert_eq!(status(5).task.status, "backlog");
        assert_eq!(status(2).blocked_by, [1]);
        let sent = block_on(store.dispatched_reservations()).unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0].task_id, sent[0].worktree.as_str()), (6, "proj"));
        let local =
            keitora_tasks::LocalStore::open_read_only(&sb.task_db("proj").to_string_lossy())
                .unwrap();
        let alpha = local
            .sessions_list()
            .unwrap()
            .into_iter()
            .find(|r| r.worktree == "alpha")
            .unwrap();
        assert_eq!(alpha.current_task_id, Some(3), "the lane's current task");
    }

    #[test]
    fn a_created_test_home_records_each_workflow_stage_on_its_branch() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sb = standard(tmp.path());
        let alpha = sb.root().join("repos").join("proj-wt").join("alpha");
        let state: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(alpha.join("WORKFLOW_STATE.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(state["stage"], "implementing");
        assert_eq!(state["branch"], "alpha");
        assert!(!sb.root().join("repos/proj/WORKFLOW_STATE.json").exists());
        assert!(sb.ubt_log().parent().unwrap().is_dir());
        assert!(sb.ubt_log().starts_with(sb.root()));
    }

    /// A created Test home's `bin` is empty: its agents are the compiled fakes, installed
    /// apart ([`TestHome::install_fake_agents`]), never a script of its own.
    #[test]
    fn a_created_test_home_has_no_agent_until_the_fake_agents_are_installed() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sb = standard(tmp.path());
        assert!(sb.bin().is_dir());
        assert_eq!(std::fs::read_dir(sb.bin()).unwrap().count(), 0);
    }

    /// Every directory below `dir` (not `dir` itself) with its depth.
    fn dirs_below(dir: &Path, depth: usize, out: &mut Vec<(usize, String)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            assert!(entry.file_type().unwrap().is_dir(), "{:?}", entry.path());
            out.push((depth, entry.file_name().to_string_lossy().into_owned()));
            dirs_below(&entry.path(), depth + 1, out);
        }
    }

    fn scratch_dir() -> tempfile::TempDir {
        // Under the lane's scratch folder on D: when TMP points there (it does in a run).
        tempfile::TempDir::new().unwrap()
    }

    #[test]
    fn wide_tree_has_exactly_3033_directories_no_deeper_than_4() {
        let tmp = scratch_dir();
        TestHome::fill_wide_tree(tmp.path()).unwrap();
        let mut all = Vec::new();
        dirs_below(tmp.path(), 1, &mut all);
        assert_eq!(all.len(), WIDE_DIRS_PER_WORKTREE);
        assert_eq!(all.len(), 3033);
        assert_eq!(all.iter().map(|(d, _)| *d).max(), Some(4));
        assert_eq!(all.iter().filter(|(d, _)| *d == 1).count(), 3);
    }

    #[test]
    fn wide_tree_names_are_not_excluded_by_discovery() {
        // The names workflow discovery skips (a copy of its exclusion list, kept in step
        // by hand): none may appear in a wide tree, and no name is a dot-dir.
        const EXCLUDED: [&str; 5] = ["node_modules", "target", ".git", "Saved", "Intermediate"];
        let tmp = scratch_dir();
        TestHome::fill_wide_tree(tmp.path()).unwrap();
        let mut all = Vec::new();
        dirs_below(tmp.path(), 1, &mut all);
        for (_, name) in &all {
            assert!(!EXCLUDED.contains(&name.as_str()), "{name}");
            assert!(!name.starts_with('.'), "{name}");
        }
    }

    #[test]
    fn mismatched_workflow_branch_differs_from_the_worktree_branch() {
        let tmp = scratch_dir();
        let mut world = World::standard();
        world.workflows[0].branch = Some("old-work".into());
        let sb = TestHome::create(&tmp.path().join("th"), &world).unwrap();
        let alpha = sb.root().join("repos/proj-wt/alpha");
        let state: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(alpha.join("WORKFLOW_STATE.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(state["branch"], "old-work");
        let head = git_out(&sb, &alpha, &["rev-parse", "--abbrev-ref", "HEAD"]);
        assert_eq!(head.trim(), "alpha");
        assert_ne!(state["branch"].as_str().unwrap(), head.trim());
    }

    #[test]
    fn write_workflows_writes_some_branch() {
        let tmp = scratch_dir();
        let mut world = World::standard();
        world.workflows[0].branch = Some("stale".into());
        let sb = TestHome::create(&tmp.path().join("th"), &world).unwrap();
        let read = |rel: &str| -> serde_json::Value {
            let text =
                std::fs::read_to_string(sb.root().join(rel).join("WORKFLOW_STATE.json")).unwrap();
            serde_json::from_str(&text).unwrap()
        };
        assert_eq!(read("repos/proj-wt/alpha")["branch"], "stale");
        // `None` still names the worktree's own branch.
        assert_eq!(read("repos/shared-tools-wt/bravo")["branch"], "bravo");
    }

    #[test]
    fn a_hook_row_for_a_db_outside_the_test_home_is_refused() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sb = standard(tmp.path());
        let outside = tmp.path().join("other").join("tasks.db");
        let err = sb
            .write_hook_at(&outside, "alpha", SessionState::Busy)
            .unwrap_err();
        assert!(err.contains("outside the Test home"), "{err}");
        assert!(!outside.exists());
        sb.write_hook_at(&sb.task_db("proj"), "alpha", SessionState::Busy)
            .unwrap();
    }
}
