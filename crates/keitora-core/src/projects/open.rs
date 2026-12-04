//! Hand a worktree to the OS: resolve its folder from the registry, or start a shell
//! (PowerShell on Windows) rooted there. Opening the folder in the file manager is the
//! host's job.
//!
//! A worktree is named by registry key + worktree name, never by path; the directory is
//! resolved here from the project registry, so a caller can't point either affordance at
//! an arbitrary location.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use keitora_tasks::{ProjectConfig, UserConfig};

/// Start a new shell window whose working directory is the worktree's root.
pub fn open_worktree_shell(project: &str, worktree: &str) -> Result<(), String> {
    let dir = resolve_worktree_dir(project, worktree)?;
    spawn_shell(&dir).map_err(|e| format!("Could not start a shell: {e}"))
}

/// The root folder of `worktree` in the project registered as `project`, which must
/// exist.
pub fn resolve_worktree_dir(project: &str, worktree: &str) -> Result<PathBuf, String> {
    let user = UserConfig::load().map_err(|e| e.to_string())?;
    resolve_worktree_dir_in(&user, project, worktree)
}

/// [`resolve_worktree_dir`] against an already-loaded registry `user`.
pub fn resolve_worktree_dir_in(
    user: &UserConfig,
    project: &str,
    worktree: &str,
) -> Result<PathBuf, String> {
    let pref = user
        .projects
        .get(project)
        .ok_or_else(|| format!("Project {project} is not registered"))?;
    let config = keitora_tasks::effective_config(pref).map_err(|e| e.to_string())?;
    let dir = configured_worktree_path(&config, worktree)?;
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    Ok(dir)
}

/// Refuse a worktree name that isn't a single folder name: empty, `.`, `..`, anything with
/// a path separator or a drive (`:`), or anything absolute or rooted. A name is joined onto
/// the worktrees root, so any of these could reach outside it.
pub fn check_worktree_name(name: &str) -> Result<(), String> {
    let path = Path::new(name);
    let bad = name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', ':'])
        || path.is_absolute()
        || path.has_root();
    if bad {
        return Err(format!("{name:?} is not a worktree name"));
    }
    Ok(())
}

/// The directory of a worktree the project actually configures. `worktree_path` alone
/// would join any name onto the worktrees root, so a name that isn't a plain folder name
/// is refused first (even one the registry lists), then any the project doesn't know.
/// Every diff and open path resolves a worktree through this.
pub fn configured_worktree_path(config: &ProjectConfig, worktree: &str) -> Result<PathBuf, String> {
    check_worktree_name(worktree)?;
    let known = worktree == config.main_worktree()
        || config
            .worktree_entries()
            .iter()
            .any(|entry| entry.name == worktree);
    if !known {
        return Err(format!("Worktree {worktree} is not configured"));
    }
    Ok(config.worktree_path(worktree))
}

/// Start a shell window rooted at `dir`.
fn spawn_shell(dir: &Path) -> std::io::Result<()> {
    spawn_shell_with(dir, &[], &[])
}

/// Start a shell window rooted at `dir`, with `envs` added to its environment and the
/// variables named in `remove` taken out (a host with its own Keitora home hands that
/// home to the shell, and keeps its own server connection out of it). On macOS the shell
/// is Terminal.app, launched by the OS, which inherits neither.
#[cfg(windows)]
pub fn spawn_shell_with(
    dir: &Path,
    envs: &[(&str, &OsStr)],
    remove: &[&str],
) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // The app has no console of its own; give the shell a fresh window.
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    // Prefer PowerShell 7 when installed, else the in-box Windows PowerShell.
    let mut last_err = None;
    for exe in ["pwsh.exe", "powershell.exe"] {
        match Command::new(exe)
            .arg("-NoLogo")
            .arg("-NoExit")
            .current_dir(dir)
            .envs(envs.iter().copied())
            .env_clear_some(remove)
            .env_clear_some(remove)
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn()
        {
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => last_err = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("no PowerShell found")))
}

#[cfg(target_os = "macos")]
pub fn spawn_shell_with(
    dir: &Path,
    envs: &[(&str, &OsStr)],
    remove: &[&str],
) -> std::io::Result<()> {
    Command::new("open")
        .envs(envs.iter().copied())
        .env_clear_some(remove)
        .arg("-a")
        .arg("Terminal")
        .arg(dir)
        .spawn()
        .map(|_| ())
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn spawn_shell_with(
    dir: &Path,
    envs: &[(&str, &OsStr)],
    remove: &[&str],
) -> std::io::Result<()> {
    Command::new("x-terminal-emulator")
        .current_dir(dir)
        .envs(envs.iter().copied())
        .env_clear_some(remove)
        .spawn()
        .map(|_| ())
}

/// Remove a list of variables from a command's environment.
trait EnvClearSome {
    fn env_clear_some(&mut self, names: &[&str]) -> &mut Self;
}

impl EnvClearSome for Command {
    fn env_clear_some(&mut self, names: &[&str]) -> &mut Self {
        for name in names {
            self.env_remove(name);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::{configured_worktree_path, resolve_worktree_dir_in};
    use keitora_tasks::{ProjectConfig, WorktreeEntry};
    use std::path::PathBuf;

    fn config_with(entries: Vec<WorktreeEntry>) -> ProjectConfig {
        let mut c = ProjectConfig::scaffold(&PathBuf::from("/repos/proj"));
        c.root = PathBuf::from("/repos/proj");
        c.effective_worktrees = Some(entries);
        c
    }

    #[test]
    fn main_worktree_resolves_to_the_project_root() {
        let c = config_with(vec![]);
        assert_eq!(
            configured_worktree_path(&c, "proj").unwrap(),
            PathBuf::from("/repos/proj")
        );
    }

    #[test]
    fn configured_worktree_resolves_to_its_stored_path() {
        let c = config_with(vec![WorktreeEntry::new("alpha", "/repos/proj-wt/alpha")]);
        assert_eq!(
            configured_worktree_path(&c, "alpha").unwrap(),
            PathBuf::from("/repos/proj-wt/alpha")
        );
    }

    #[test]
    fn a_name_that_is_not_one_folder_is_refused_even_when_listed() {
        let bad = [
            "",
            ".",
            "..",
            "../elsewhere",
            "alpha/../bravo",
            r"alpha\..\bravo",
            "/repos/elsewhere",
            r"C:\elsewhere",
            "C:elsewhere",
            r"\\srv\share",
        ];
        // A registry that lists them anyway: the name check still wins.
        let listed = bad
            .iter()
            .map(|n| WorktreeEntry::new(*n, "/repos/elsewhere"))
            .collect();
        let c = config_with(listed);
        for name in bad {
            assert!(
                configured_worktree_path(&c, name).is_err(),
                "{name:?} was accepted"
            );
        }
        assert!(super::check_worktree_name("alpha").is_ok());
        assert!(super::check_worktree_name("feature-x.2").is_ok());
    }

    #[test]
    fn unknown_worktree_is_rejected() {
        let c = config_with(vec![WorktreeEntry::new("alpha", "/repos/proj-wt/alpha")]);
        assert!(configured_worktree_path(&c, "bravo").is_err());
        assert!(configured_worktree_path(&c, "../elsewhere").is_err());
    }

    #[test]
    fn resolution_uses_the_given_registry() {
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        let mut user = keitora_tasks::UserConfig::default();
        user.register("key", root.clone());
        assert_eq!(
            std::fs::canonicalize(resolve_worktree_dir_in(&user, "key", "proj").unwrap()).unwrap(),
            std::fs::canonicalize(&root).unwrap()
        );
        assert_eq!(
            resolve_worktree_dir_in(&user, "other", "proj").unwrap_err(),
            "Project other is not registered"
        );
        assert!(resolve_worktree_dir_in(&user, "key", "bravo").is_err());
    }
}
