//! Seed each [`World`]'s git repos once into a shared template dir, then copy + repair per
//! test. Building the git repos (`git init/add/commit/worktree add`) is the expensive part of a
//! Test home, and it is path-independent: the committed `keitora.toml` holds only relative
//! paths. So the repos are seeded once per distinct world into `<temp>/keitora-th-template/<key>`
//! and every later home for that world is a directory copy plus one `git worktree repair` per
//! project (which rewrites the moved worktrees' absolute git links) — no per-test `git init`.
//!
//! The template is cross-process on purpose: under nextest every test is its own process, so a
//! `OnceLock` would re-seed in each. The key folds the world, the seeding source and the git
//! version together, so any change to how a home is seeded builds a fresh template rather than
//! copying a stale one.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use keitora_surfaces::World;
use keitora_tasks::git::git_command;
use keitora_tasks::path_key::{canonical, plain};

use crate::seed::io;
use crate::TestHome;

/// The marker a finished template carries; its presence means the template is complete and
/// safe to copy. Written inside the staging dir before it is renamed into place, so a template
/// dir never exists half-built.
const READY: &str = ".ready";

/// A short, stable key for `world`'s seeded repos. Folds in the seeding source (so editing how
/// repos are built busts the template) and the git version (so a git upgrade re-seeds).
fn template_key(world: &World) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    // Only the git repos go in the template, and they are a pure function of the projects and the
    // per-worktree workflow files (`create_project` + `write_workflows` read nothing else). Tasks,
    // sessions, drives and the active project are written per home, so a world that differs only in
    // those — e.g. `World::standard()` vs `World::standard().with_tasks()` — shares one seeded
    // template. `World` is `Debug` but not `Serialize`; its derived `Debug` is a faithful,
    // deterministic rendering (only `Vec`/`Option`/`bool` fields), which is all the key needs.
    format!("{:?}", world.projects).hash(&mut h);
    format!("{:?}", world.workflows).hash(&mut h);
    include_str!("seed.rs").hash(&mut h);
    include_str!("template.rs").hash(&mut h);
    git_version().hash(&mut h);
    format!("{:016x}", h.finish())
}

/// `git --version`'s output, read once. Part of the template key.
fn git_version() -> &'static str {
    static V: OnceLock<String> = OnceLock::new();
    V.get_or_init(|| {
        git_command()
            .arg("--version")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    })
}

/// The template dir for `world`: `<temp>/keitora-th-template/<key>`.
fn template_dir(world: &World) -> PathBuf {
    std::env::temp_dir()
        .join("keitora-th-template")
        .join(template_key(world))
}

/// The template for `world`, built if it is not there yet. Seeds the git repos into a unique
/// staging dir, marks it ready, then atomically renames it into place; if another process won
/// the race the staging dir is discarded and the finished template is used. Returns the
/// template root (the repos live at `<root>/repos`).
pub(crate) fn ensure_template(world: &World) -> Result<PathBuf, String> {
    let dir = template_dir(world);
    if dir.join(READY).is_file() {
        return Ok(dir);
    }
    let parent = dir.parent().expect("the template dir has a parent");
    std::fs::create_dir_all(parent).map_err(io)?;
    // A staging dir beside the final one (same filesystem, so the rename is atomic), unique per
    // builder so two racers never stage into the same place: the pid separates processes, and a
    // per-process counter separates threads (a clock is too coarse — threads started together read
    // the same nanos and would otherwise collide).
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let staging = parent.join(format!(
        ".staging-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    // A crash or panic mid-seed can leak a staging dir, and a later process the OS hands the same
    // PID (with SEQ back at 0) would compute the same path — so start from a clean slate rather than
    // seed over whatever stale files are there, which would cache a corrupt template.
    let _ = std::fs::remove_dir_all(&staging);
    let built = seed_template(&staging, world);
    if let Err(e) = built {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    std::fs::write(staging.join(READY), "").map_err(io)?;
    match std::fs::rename(&staging, &dir) {
        Ok(()) => Ok(dir),
        Err(e) => {
            // Lost the race (the final dir already exists) or a cross-device rename: drop our
            // staging copy. If the final template is ready, use it; otherwise surface the error.
            let _ = std::fs::remove_dir_all(&staging);
            if dir.join(READY).is_file() {
                Ok(dir)
            } else {
                Err(format!("renaming the Test-home template into place: {e}"))
            }
        }
    }
}

/// Seed only the git repos of `world` into `root` (a fresh staging dir): `<root>/repos/<proj>` per
/// project, with committed `keitora.toml`, worktrees and workflow files — the path-independent
/// work [`TestHome::build`] would otherwise redo every time. The registry, task stores, home dirs
/// and marker are *not* written here; they are path-dependent and stay per-home.
fn seed_template(root: &Path, world: &World) -> Result<(), String> {
    std::fs::create_dir_all(root.join("repos")).map_err(io)?;
    // git runs against this staging root's empty global config, exactly as a real build's does.
    std::fs::write(root.join(".gitconfig"), "").map_err(io)?;
    let th = TestHome {
        root: plain(&canonical(root)),
    };
    for project in &world.projects {
        let repo = th.create_project(project)?;
        th.write_workflows(project, world, &repo)?;
    }
    Ok(())
}

/// Copy `template/repos` into `dest_root/repos`, then re-link each project's moved worktrees with
/// `git worktree repair` (the robust, cross-platform fix for absolute git links after a move —
/// hand-rewriting the pointer files is slash- and layout-sensitive). `self` is the destination
/// home, so its `.gitconfig` and root are used.
pub(crate) fn clone_repos_into(
    th: &TestHome,
    template: &Path,
    world: &World,
) -> Result<(), String> {
    copy_dir(&template.join("repos"), &th.root.join("repos"))?;
    for project in &world.projects {
        let main = &project.worktrees[0].name;
        let repo = th.root.join("repos").join(main);
        // Only linked worktrees carry absolute git links; the main repo works at any path (git
        // finds its `.git` from the cwd). Repair every available non-main worktree in one call.
        let wt_paths: Vec<PathBuf> = project
            .worktrees
            .iter()
            .skip(1)
            .filter(|w| w.status == keitora_surfaces::WorktreeStatus::Available)
            .map(|w| {
                th.root
                    .join("repos")
                    .join(format!("{main}-wt"))
                    .join(&w.name)
            })
            .collect();
        if wt_paths.is_empty() {
            continue;
        }
        let mut args = vec!["worktree".to_string(), "repair".to_string()];
        args.extend(wt_paths.iter().map(|p| p.to_string_lossy().into_owned()));
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        th.git(&repo, &argv)?;
    }
    Ok(())
}

/// Recursively copy `src` to `dst`, files and directories. Git repos hold only regular files and
/// dirs (the worktree `.git` is a regular file), so no symlink handling is needed.
fn copy_dir(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(io)?;
    for entry in std::fs::read_dir(src).map_err(io)? {
        let entry = entry.map_err(io)?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry.file_type().map_err(io)?.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            std::fs::copy(&from, &to).map_err(io)?;
        }
    }
    Ok(())
}

/// Nanoseconds since the epoch, used by the tests to key a process-unique world.
#[cfg(test)]
fn nanos_since_epoch() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `git` output in `dir` with the home's empty global config, as the seed tests read it.
    fn git_out(th: &TestHome, dir: &Path, args: &[&str]) -> String {
        let out = git_command()
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", th.root().join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {:?}", out);
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// The key tracks the repos (projects + workflows), not the whole world: worlds whose repos are
    /// identical share one seeded template; changing the projects changes it.
    #[test]
    fn templates_key_on_the_repos_not_the_whole_world() {
        let base = World::standard();
        // Same projects and workflows, extra task/session state only: one shared template.
        assert_eq!(
            template_dir(&base),
            template_dir(&World::standard().with_tasks()),
            "worlds with the same repos share a template"
        );
        // A different set of projects seeds a different template.
        let mut fewer = World::standard();
        fewer.projects.truncate(1);
        assert_ne!(
            template_dir(&base),
            template_dir(&fewer),
            "changing the projects changes the template"
        );
        assert!(template_dir(&base).starts_with(std::env::temp_dir()));
    }

    /// Two homes built for one world have identical git state per worktree (the copy + repair
    /// reproduces the seed), and each home's worktrees resolve inside *that* home — not the
    /// template or the other home.
    #[test]
    fn two_homes_of_a_world_match_and_stay_inside_themselves() {
        let world = World::standard();
        let one = TestHome::temp(&world);
        let two = TestHome::temp(&world);
        for rel in ["proj", "proj-wt/alpha"] {
            let a = one.root().join("repos").join(rel);
            let b = two.root().join("repos").join(rel);
            assert_eq!(
                git_out(&one, &a, &["log", "--oneline"]),
                git_out(&two, &b, &["log", "--oneline"]),
                "{rel}: same history"
            );
            assert_eq!(
                git_out(&one, &a, &["status", "--porcelain"]),
                git_out(&two, &b, &["status", "--porcelain"]),
                "{rel}: same working state"
            );
        }
        // Every worktree the repair re-linked resolves under its own home's root.
        for list in [
            git_out(&one, &one.root().join("repos/proj"), &["worktree", "list"]),
            git_out(&two, &two.root().join("repos/proj"), &["worktree", "list"]),
        ] {
            assert!(
                !list.contains("keitora-th-template"),
                "no template path: {list}"
            );
        }
        for (home, rel) in [(&one, "repos/proj"), (&two, "repos/proj")] {
            let out = git_out(home, &home.root().join(rel), &["worktree", "list"]);
            for line in out.lines() {
                let path = line.split_whitespace().next().unwrap();
                assert!(
                    Path::new(path).starts_with(home.root()),
                    "{path} not inside {}",
                    home.root().display()
                );
            }
        }
    }

    /// A linked worktree in a template-built home is a working git worktree: its `.git` file
    /// points inside the home (the repair ran), not at the shared template.
    #[test]
    fn a_copied_worktree_is_relinked_into_its_home() {
        let th = TestHome::temp(&World::standard());
        let dotgit = th.root().join("repos/proj-wt/alpha/.git");
        let link = std::fs::read_to_string(&dotgit).expect("the worktree has a .git file");
        let target = link.trim().strip_prefix("gitdir:").unwrap().trim();
        assert!(
            Path::new(target).starts_with(th.root()),
            "worktree still links to the template: {target}"
        );
        assert!(!target.contains("keitora-th-template"), "{target}");
    }

    /// The point of the whole module: the git repos are seeded once and copied thereafter. A
    /// sentinel dropped into the template survives later homes of the same world — a rebuild would
    /// have staged a fresh dir and renamed it over this one, taking the sentinel with it.
    #[test]
    fn the_template_is_seeded_once_then_only_copied() {
        let mut world = World::standard();
        // Uniquify a project (not `active`): the key tracks the repos, so this is what gives the
        // run its own template rather than colliding with the shared `standard` one.
        world.projects[0].resolved_name =
            format!("seedonce-{}-{}", std::process::id(), nanos_since_epoch());
        let _ = std::fs::remove_dir_all(template_dir(&world));

        let _first = TestHome::temp(&world);
        let sentinel = template_dir(&world).join(".sentinel");
        std::fs::write(&sentinel, "").unwrap();
        let _second = TestHome::temp(&world);
        let _third = TestHome::temp(&world);
        assert!(
            sentinel.is_file(),
            "the template was rebuilt instead of copied"
        );
        // This world is unique to the run, so its template would otherwise orphan; clean it up.
        let _ = std::fs::remove_dir_all(template_dir(&world));
    }

    /// Many callers racing on one world (threads here; processes under nextest, the same way)
    /// converge on one ready template, and a home copied from it is usable.
    #[test]
    fn concurrent_ensure_template_converges() {
        // A world unique to this test process (uniquified via a project, which the key tracks — not
        // `active`), so the race is ours alone and clearing its template never disturbs another
        // process's in-use copy of the shared `standard` template.
        let mut world = World::standard();
        world.projects[0].resolved_name =
            format!("probe-{}-{}", std::process::id(), nanos_since_epoch());
        let _ = std::fs::remove_dir_all(template_dir(&world));

        let threads: Vec<_> = (0..6)
            .map(|_| {
                let w = world.clone();
                std::thread::spawn(move || ensure_template(&w))
            })
            .collect();
        let dirs: Vec<PathBuf> = threads
            .into_iter()
            .map(|t| t.join().unwrap().expect("ensure_template"))
            .collect();
        let first = &dirs[0];
        assert!(dirs.iter().all(|d| d == first), "all converge: {dirs:?}");
        assert!(first.join(READY).is_file(), "the template is ready");

        // A home copied from the converged template is a valid, usable Test home.
        let home = TestHome::temp(&world);
        git_out(&home, &home.root().join("repos/proj-wt/alpha"), &["status"]);
        // This world is unique to the run, so its template would otherwise orphan; clean it up.
        let _ = std::fs::remove_dir_all(template_dir(&world));
    }
}
