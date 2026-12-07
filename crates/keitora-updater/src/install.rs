//! Installing a verified update.
//!
//! Nothing installs while the app runs. Applying an update only **stages** a command (the
//! verified installer with its arguments on Windows; on macOS, swapping in the bundle already
//! extracted and checked beside the installed one, then reopening it) in a [`Pending`] slot
//! shared with `main`. Quitting for the update **commits** it; only a
//! committed command is run, by `main` once the app's event loop has returned (Windows: the
//! installer's own running-app check then finds us gone and `/R` relaunches after our instance
//! lock is released). A quit that isn't for the update leaves the staged command unrun.
//!
//! The command is run by an [`InstallerRunner`]: [`SpawnDetached`] in a release, [`DryRun`]
//! (prints it, runs nothing) for development, a recording runner in tests.
//!
//! Guards: a development build never installs, and on Windows the running exe must be the
//! installed app (its folder holds the installer's `uninstall.exe`), so an update can only
//! ever replace the app's own install, never a build tree.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use crate::UpdateError;

/// The app's executable, as installed.
pub const APP_EXE: &str = if cfg!(windows) {
    "keitora-app.exe"
} else {
    "keitora-app"
};
/// What the NSIS installer leaves next to the app.
pub const UNINSTALLER: &str = "uninstall.exe";
/// cargo-packager's NSIS flags: passive (progress only), relaunch the app when done, and leave
/// the user's shortcuts as they are.
pub const NSIS_ARGS: [&str; 3] = ["/P", "/R", "/NS"];

/// A program to start once the app has gone (macOS: after swapping a bundle in).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// A staged bundle to swap into place first.
    pub swap: Option<BundleSwap>,
}

/// Swap `staged` (an extracted, checked bundle) into `installed`'s place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleSwap {
    pub installed: PathBuf,
    pub staged: PathBuf,
}

/// The lock file that holds the updates folder for one instance.
pub const LOCK_FILE: &str = ".lock";

impl InstallCommand {
    /// Run the NSIS installer at `installer` for an in-place update.
    pub fn nsis(installer: &Path) -> InstallCommand {
        InstallCommand {
            program: installer.to_path_buf(),
            args: NSIS_ARGS.iter().map(OsString::from).collect(),
            swap: None,
        }
    }

    /// Open the app bundle at `bundle` as a new instance (macOS).
    pub fn reopen(bundle: &Path) -> InstallCommand {
        InstallCommand {
            program: PathBuf::from("open"),
            args: vec!["-n".into(), bundle.as_os_str().to_owned()],
            swap: None,
        }
    }

    /// Swap `staged` into `installed`'s place, then open it as a new instance (macOS).
    pub fn reopen_after_swap(installed: &Path, staged: &Path) -> InstallCommand {
        InstallCommand {
            swap: Some(BundleSwap {
                installed: installed.to_path_buf(),
                staged: staged.to_path_buf(),
            }),
            ..InstallCommand::reopen(installed)
        }
    }
}

impl std::fmt::Display for InstallCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(s) = &self.swap {
            write!(f, "(after swapping {:?} into {:?}) ", s.staged, s.installed)?;
        }
        write!(f, "{:?}", self.program)?;
        for a in &self.args {
            write!(f, " {a:?}")?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Staged {
    command: InstallCommand,
    committed: bool,
}

/// The install the updater has staged, shared between the updater and `main`.
#[derive(Clone, Debug, Default)]
pub struct Pending(Arc<Mutex<Option<Staged>>>);

impl Pending {
    /// Stage `command` (replacing anything staged before); it runs only once committed.
    pub fn stage(&self, command: InstallCommand) {
        *self.0.lock().expect("pending install") = Some(Staged {
            command,
            committed: false,
        });
    }

    /// Drop the staged install, committed or not (the quit for it failed).
    pub fn clear(&self) {
        *self.0.lock().expect("pending install") = None;
    }

    /// Whether an install is staged.
    pub fn is_staged(&self) -> bool {
        self.0.lock().expect("pending install").is_some()
    }

    /// The bundle a staged macOS swap would put in place (it is already extracted and checked
    /// there); `None` when nothing is staged or the staged install is a program of its own (a
    /// Windows installer).
    pub fn staged_bundle(&self) -> Option<PathBuf> {
        self.0
            .lock()
            .expect("pending install")
            .as_ref()
            .and_then(|s| s.command.swap.as_ref())
            .map(|swap| swap.staged.clone())
    }

    /// Commit the staged install (the app is quitting for it). False when nothing is staged.
    pub fn commit(&self) -> bool {
        match self.0.lock().expect("pending install").as_mut() {
            Some(s) => {
                s.committed = true;
                true
            }
            None => false,
        }
    }

    /// Take the committed install, leaving the slot empty; `None` when nothing was committed
    /// (a staged one stays unrun).
    pub fn take_committed(&self) -> Option<InstallCommand> {
        let mut slot = self.0.lock().expect("pending install");
        if slot.as_ref().is_some_and(|s| s.committed) {
            slot.take().map(|s| s.command)
        } else {
            None
        }
    }

    /// Run the committed install, if any, through `runner`. True when one ran.
    pub fn run_committed(&self, runner: &dyn InstallerRunner) -> Result<bool, UpdateError> {
        match self.take_committed() {
            Some(cmd) => runner.run(&cmd).map(|()| true),
            None => Ok(false),
        }
    }
}

/// Starts an [`InstallCommand`].
pub trait InstallerRunner: Send + Sync {
    fn run(&self, command: &InstallCommand) -> Result<(), UpdateError>;
}

/// Starts the command detached from this process, so it outlives the app's exit. On Windows it
/// leaves this process's console and group and, when the job allows, its job.
pub struct SpawnDetached;

impl InstallerRunner for SpawnDetached {
    fn run(&self, command: &InstallCommand) -> Result<(), UpdateError> {
        if let Some(s) = &command.swap {
            crate::bundle::swap(&s.installed, &s.staged)?;
        }
        spawn_detached(|| {
            let mut c = Command::new(&command.program);
            c.args(&command.args);
            c
        })
        .map_err(|e| UpdateError::Io(format!("starting {}: {e}", command.program.display())))
    }
}

/// Start the command `make` builds detached from this process, so it outlives the app's exit:
/// on Windows out of this process's console and group and, when the job allows, its job (else
/// inside the job).
pub fn spawn_detached(make: impl Fn() -> Command) -> std::io::Result<()> {
    let spawn = |flags: u32| {
        let mut c = make();
        set_flags(&mut c, flags);
        c.spawn()
    };
    match spawn(DETACHED | BREAKAWAY) {
        Ok(_) => Ok(()),
        // The job this process runs in forbids breaking away: start it inside the job.
        Err(_) if BREAKAWAY != 0 => spawn(DETACHED).map(drop),
        Err(e) => Err(e),
    }
}

#[cfg(windows)]
const DETACHED: u32 = 0x0000_0008 /* DETACHED_PROCESS */ | 0x0000_0200 /* CREATE_NEW_PROCESS_GROUP */;
#[cfg(windows)]
const BREAKAWAY: u32 = 0x0100_0000; // CREATE_BREAKAWAY_FROM_JOB
#[cfg(not(windows))]
const DETACHED: u32 = 0;
#[cfg(not(windows))]
const BREAKAWAY: u32 = 0;

#[cfg(windows)]
fn set_flags(c: &mut Command, flags: u32) {
    use std::os::windows::process::CommandExt;
    c.creation_flags(flags);
}
#[cfg(not(windows))]
fn set_flags(_: &mut Command, _: u32) {}

/// Prints the command to stderr and runs nothing (`--update-dry-run`).
pub struct DryRun;

impl InstallerRunner for DryRun {
    fn run(&self, command: &InstallCommand) -> Result<(), UpdateError> {
        eprintln!("update dry run: would start {command}");
        Ok(())
    }
}

/// Whether this build may install updates at all.
pub fn check_release_build() -> Result<(), UpdateError> {
    if cfg!(debug_assertions) {
        Err(UpdateError::DevBuild)
    } else {
        Ok(())
    }
}

/// Whether `exe` is the installed app (Windows): it is the app's executable, in a
/// folder that holds the installer's uninstaller.
pub fn check_installed_exe(exe: &Path) -> Result<(), UpdateError> {
    let named = exe
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case(APP_EXE));
    let installed = exe
        .parent()
        .is_some_and(|dir| dir.join(UNINSTALLER).is_file());
    if named && installed {
        Ok(())
    } else {
        Err(UpdateError::NotInstalled)
    }
}

/// Why another instance's updates folder can't be held.
pub fn lock_dir_busy_message() -> String {
    format!(
        "another {} is using the updates folder",
        keitora_surfaces::brand::APP_NAME
    )
}

/// Hold the updates folder `dir` for this instance (creating it): the returned file keeps it
/// held until dropped. Another instance holding it is refused, so two instances never clean
/// or download into one folder.
pub fn lock_dir(dir: &Path) -> Result<fs::File, UpdateError> {
    let io = |e: std::io::Error| UpdateError::Io(e.to_string());
    fs::create_dir_all(dir).map_err(io)?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))
        .map_err(io)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => Err(UpdateError::Io(lock_dir_busy_message())),
        Err(fs::TryLockError::Error(e)) => Err(io(e)),
    }
}

/// Remove what an earlier run left in the updates folder (installers that ran, parts of
/// downloads that never finished), as far as it can: a file still in use (the installer that
/// just relaunched the app) stays until a later start. Call it holding the folder.
pub fn clean(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name() == LOCK_FILE {
            continue;
        }
        let path = entry.path();
        let _ = match entry.file_type() {
            Ok(t) if t.is_dir() => fs::remove_dir_all(&path),
            _ => fs::remove_file(&path),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::RecordingRunner;

    fn cmd(name: &str) -> InstallCommand {
        InstallCommand::nsis(Path::new(name))
    }

    #[test]
    fn the_installer_runs_passive_with_relaunch_keeping_shortcuts() {
        let c = cmd("C:/x/updates/Keitora_0.2.0_x64-setup.exe");
        assert_eq!(
            c.program,
            Path::new("C:/x/updates/Keitora_0.2.0_x64-setup.exe")
        );
        assert_eq!(c.args, ["/P", "/R", "/NS"]);
        let r = InstallCommand::reopen(Path::new("/Applications/Keitora.app"));
        assert_eq!(r.program, Path::new("open"));
        assert_eq!(r.args, ["-n", "/Applications/Keitora.app"]);
    }

    #[test]
    fn only_a_committed_install_runs_and_only_once() {
        let (pending, runner) = (Pending::default(), RecordingRunner::default());
        assert!(!pending.commit(), "nothing staged");
        assert!(!pending.run_committed(&runner).unwrap());
        pending.stage(cmd("a.exe"));
        // A quit that isn't for the update: the staged install stays unrun.
        assert!(!pending.run_committed(&runner).unwrap());
        assert!(pending.is_staged());
        assert!(pending.commit());
        assert!(pending.run_committed(&runner).unwrap());
        assert!(!pending.run_committed(&runner).unwrap());
        assert_eq!(runner.runs(), [cmd("a.exe")]);
        assert!(!pending.is_staged());
    }

    #[test]
    fn staging_again_replaces_and_uncommits() {
        let (pending, runner) = (Pending::default(), RecordingRunner::default());
        pending.stage(cmd("old.exe"));
        pending.commit();
        pending.stage(cmd("new.exe"));
        assert!(!pending.run_committed(&runner).unwrap());
        pending.commit();
        pending.run_committed(&runner).unwrap();
        assert_eq!(runner.runs(), [cmd("new.exe")]);
    }

    #[test]
    fn a_failing_runner_s_error_comes_back() {
        let pending = Pending::default();
        pending.stage(cmd("a.exe"));
        pending.commit();
        let runner = RecordingRunner::failing();
        assert!(matches!(
            pending.run_committed(&runner),
            Err(UpdateError::Io(_))
        ));
    }

    #[test]
    fn the_dry_run_starts_nothing() {
        // A program that doesn't exist: running it for real would fail.
        DryRun.run(&cmd("Z:/nowhere/setup.exe")).unwrap();
    }

    #[test]
    fn a_missing_program_fails_to_spawn() {
        let e = SpawnDetached
            .run(&cmd("Z:/nowhere/keitora-test-missing-installer.exe"))
            .unwrap_err();
        assert!(matches!(e, UpdateError::Io(_)), "{e:?}");
    }

    #[test]
    fn only_the_installed_app_updates() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join(APP_EXE);
        fs::write(&exe, b"").unwrap();
        // A build tree: no uninstaller.
        assert_eq!(check_installed_exe(&exe), Err(UpdateError::NotInstalled));
        fs::write(tmp.path().join(UNINSTALLER), b"").unwrap();
        check_installed_exe(&exe).unwrap();
    }

    #[test]
    fn the_installer_refuses_every_name_but_keitora_app() {
        assert_eq!(APP_EXE.trim_end_matches(".exe"), "keitora-app");
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(UNINSTALLER), b"").unwrap();
        // Other programs in the installed folder: older exe names, the CLI, look-alikes.
        for other in [
            "Keitora.exe",
            "keitora-app.exe.old",
            "keitora.exe",
            "keitora",
            "keitora-app-old.exe",
            "old-keitora-app.exe",
            "other.exe",
        ] {
            assert_eq!(
                check_installed_exe(&tmp.path().join(other)),
                Err(UpdateError::NotInstalled),
                "{other}"
            );
        }
        check_installed_exe(&tmp.path().join(APP_EXE)).unwrap();
        check_installed_exe(&tmp.path().join(APP_EXE.to_uppercase())).unwrap();
    }

    #[test]
    fn a_debug_build_never_installs() {
        assert_eq!(check_release_build().is_err(), cfg!(debug_assertions));
        assert_eq!(
            UpdateError::DevBuild.to_string(),
            "Updates can't be installed from a development build."
        );
    }

    #[test]
    fn cleanup_empties_the_updates_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("updates");
        clean(&dir);
        let _held = lock_dir(&dir).unwrap();
        fs::create_dir_all(dir.join("staged.app/Contents")).unwrap();
        fs::write(dir.join("Keitora_0.2.0_x64-setup.exe"), b"x").unwrap();
        fs::write(dir.join("Keitora_0.3.0_x64-setup.exe.part"), b"x").unwrap();
        clean(&dir);
        // Only the lock is left.
        let left: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, [LOCK_FILE]);
        // Its siblings are untouched.
        fs::write(tmp.path().join("state.json"), b"{}").unwrap();
        clean(&dir);
        assert!(tmp.path().join("state.json").exists());
    }

    #[test]
    fn one_instance_holds_the_updates_folder_at_a_time() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("updates");
        let held = lock_dir(&dir).unwrap();
        assert!(matches!(lock_dir(&dir), Err(UpdateError::Io(_))));
        drop(held);
        lock_dir(&dir).unwrap();
    }

    #[test]
    fn a_dry_run_and_a_display_show_the_swap() {
        let c = InstallCommand::reopen_after_swap(
            Path::new("/Applications/Keitora.app"),
            Path::new("/Applications/.Keitora.app.update"),
        );
        assert_eq!(c.args, ["-n", "/Applications/Keitora.app"]);
        let shown = c.to_string();
        assert!(shown.contains(".Keitora.app.update"), "{shown}");
        DryRun.run(&c).unwrap();
        // Nothing was swapped: neither path exists.
        assert!(!Path::new("/Applications/.Keitora.app.update").exists());
    }

    #[test]
    fn the_staged_bundle_is_the_swap_s_staged_path_and_an_installer_has_none() {
        let pending = Pending::default();
        let staged = Path::new("/Applications/.Keitora.app.update");
        pending.stage(InstallCommand::reopen_after_swap(
            Path::new("/Applications/Keitora.app"),
            staged,
        ));
        assert_eq!(pending.staged_bundle().as_deref(), Some(staged));
        // Reading it changes nothing: still staged, uncommitted.
        assert!(pending.is_staged());
        assert_eq!(pending.take_committed(), None);
        assert_eq!(pending.staged_bundle().as_deref(), Some(staged));
        // Committed, it is still the same bundle.
        assert!(pending.commit());
        assert_eq!(pending.staged_bundle().as_deref(), Some(staged));
        // A Windows installer, or a plain reopen, stages no bundle.
        pending.stage(cmd("C:/x/updates/Keitora_0.2.0_x64-setup.exe"));
        assert_eq!(pending.staged_bundle(), None);
        pending.stage(InstallCommand::reopen(Path::new(
            "/Applications/Keitora.app",
        )));
        assert_eq!(pending.staged_bundle(), None);
    }

    #[test]
    fn nothing_staged_has_no_staged_bundle() {
        let pending = Pending::default();
        assert_eq!(pending.staged_bundle(), None);
        pending.stage(InstallCommand::reopen_after_swap(
            Path::new("/Applications/Keitora.app"),
            Path::new("/Applications/.Keitora.app.update"),
        ));
        pending.clear();
        assert_eq!(pending.staged_bundle(), None);
    }

    #[test]
    fn a_cleared_install_never_runs() {
        let (pending, runner) = (Pending::default(), RecordingRunner::default());
        pending.stage(cmd("a.exe"));
        pending.commit();
        pending.clear();
        assert!(!pending.is_staged());
        assert!(!pending.run_committed(&runner).unwrap());
        assert!(runner.runs().is_empty());
    }

    #[test]
    fn a_failed_swap_starts_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        // Nothing to swap in: the swap fails before any program starts.
        let c = InstallCommand::reopen_after_swap(
            &tmp.path().join("Keitora.app"),
            &tmp.path().join(".Keitora.app.update"),
        );
        assert!(SpawnDetached.run(&c).is_err());
    }
}
