//! The managed `keitora` CLI copy on PATH, under the installed Keitora's identity.
//!
//! On Windows the installed Keitora keeps a copy of the CLI it ships in
//! `%LOCALAPPDATA%\Keitora\bin\keitora.exe`, a folder on the user's PATH, and refreshes it
//! when it lags the shipped CLI. The installer keeps that folder when it replaces one
//! install with another. So a build carrying the installed Keitora's identity takes over that
//! copy: the health monitor probes the `keitora` on PATH ([`CliProbe`]), the shared
//! `version_skew` check offers the refresh when PATH's `keitora` is that copy and it is stale
//! or older, and [`refresh`] replaces it.
//!
//! On a Mac nothing is copied and nothing goes stale: the panes' `PATH` starts with a folder
//! in the run's own data folder that links to the shipped CLI ([`pane_cli_dir_for_data`]).
//!
//! The app has no managed copy ([`managed_dir`] is `None` for it): the `keitora` on its
//! PATH belongs to the installed Keitora, and a second writer would leave that copy stale.
//!
//! The copy itself is `keitora_core::run::tools::mirror_file`: it copies to a temp file beside the
//! target, then renames it into place. A running `keitora.exe` can't be replaced but can be
//! renamed, so the old copy is moved aside first and swept on a later refresh. On any failure
//! the old copy is put back. Nothing outside the resolved folder is ever written.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use keitora_core::health::PathCli;
use keitora_core::hooks::claude::exe_is_untrusted_for_bundled_cli;
use keitora_core::hooks::cli_install::{refresh_managed_copy_if_stale, Refresh};
use keitora_core::locks::lock;
use keitora_core::run::tools::{mirror_is_stale, same_file_name};
use keitora_surfaces::brand;

/// The managed copy's file name in its folder.
pub(crate) const MANAGED_NAME: &str = "keitora.exe";
/// How often the `keitora` on PATH is probed again.
pub(crate) const PROBE_EVERY: Duration = Duration::from_secs(10 * 60);
/// The managed copy's folder: `<base>\<app name>\bin` under the OS local app-data folder
/// `base`, the installed Keitora's install folder. `None` off Windows (where the managed entry is a link to the shipped CLI and never goes
/// stale), and without a `base`: the Run settings give one only for a run on the user's real
/// home ([`crate::real::HostEnv::managed_cli_base`]), so a run on a given home never touches
/// the CLI on PATH.
pub(crate) fn managed_dir(windows: bool, base: Option<PathBuf>) -> Option<PathBuf> {
    if !windows {
        return None;
    }
    let base = base.filter(|p| p.is_absolute())?;
    Some(base.join(brand::APP_NAME).join("bin"))
}

/// What `version_skew` reads of the `keitora` at `on_path`: its version (`None` when it
/// gave none), the shipped CLI's (`bundled_version`), whether it is the managed copy at
/// `managed` (and so refreshable), and whether that copy is stale against `bundled`.
pub(crate) fn probe(
    on_path: &Path,
    bundled: &Path,
    bundled_version: Option<String>,
    managed: &Path,
    version: &dyn Fn(&Path) -> Option<String>,
) -> Option<PathCli> {
    let found = version(on_path)?;
    let is_managed = same_file_name(on_path, managed);
    let managed_stale =
        is_managed && !same_file_name(bundled, managed) && mirror_is_stale(bundled, managed);
    Some(PathCli {
        path: on_path.to_string_lossy().into_owned(),
        version: found,
        dev_build: exe_is_untrusted_for_bundled_cli(on_path),
        bundled_version,
        managed_stale,
        refreshable: is_managed,
    })
}

/// Replace the managed copy in `dir` with `bundled`, only when the `keitora` on PATH
/// (`on_path`) is that copy and it is stale. A folder that is a link (a symlink or a
/// junction) is left alone, so the temp file, the moved-aside copy and the sweep stay in
/// the resolved folder.
pub(crate) fn refresh(on_path: Option<&Path>, dir: &Path, bundled: &Path) -> Refresh {
    if let Ok(meta) = std::fs::symlink_metadata(dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Refresh::Failed(format!(
                "{} is not a plain folder; leaving it as it is",
                dir.display()
            ));
        }
    }
    let target = dir.join(MANAGED_NAME);
    refresh_managed_copy_if_stale(on_path, Some(&target), Some(bundled))
}

/// The managed folder to put first on a real-projects pane's `PATH`, after mirroring the
/// shipped CLI `bundled` into it as `keitora.exe` when the copy there is missing or stale: a
/// pane-spawn mirror, with no prompt. A copy that is already fresh is left alone.
/// When the mirror fails, a copy already there is kept and used;
/// with none, the failure is logged and `None` leaves the panes' `PATH` as it was, so they still
/// open. A folder (or its parent) that is a link (a symlink or a junction) is refused.
// Only the Windows home host mirrors; the tests run it everywhere.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn mirror_for_panes(dir: &Path, bundled: &Path) -> Option<PathBuf> {
    for p in [Some(dir), dir.parent()].into_iter().flatten() {
        if let Ok(meta) = std::fs::symlink_metadata(p) {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                eprintln!(
                    "keitora-app: {} is not a plain folder; the panes get no keitora CLI folder",
                    p.display()
                );
                return None;
            }
        }
    }
    let target = dir.join(MANAGED_NAME);
    if !mirror_is_stale(bundled, &target) {
        return target.is_file().then(|| dir.to_path_buf());
    }
    match keitora_core::run::tools::mirror_file(bundled, &target) {
        Ok(()) => Some(dir.to_path_buf()),
        Err(_) if target.is_file() => Some(dir.to_path_buf()),
        Err(e) => {
            eprintln!("keitora-app: couldn't copy the keitora CLI for the panes: {e}");
            None
        }
    }
}

/// [`mirror_for_panes`] for this build: in a build that ships its CLI (see [`managed_dir`]
/// under `base`); `None` without one, so the panes' `PATH` is unchanged. Windows only, as is
/// the home host that calls it.
#[cfg(windows)]
pub fn pane_cli_dir(base: Option<PathBuf>) -> Option<PathBuf> {
    let dir = managed_dir(cfg!(windows), base)?;
    let bundled = crate::hooks::shipped_cli()?;
    mirror_for_panes(&dir, &bundled)
}

/// The folder in a run's data folder whose `keitora` links to the shipped CLI, on Unix.
#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const PANE_BIN: &str = "pane-bin";

/// The folder to put first on a pane's `PATH` on Unix: `<data_dir>/pane-bin`, this user's
/// alone, whose `keitora` is a link to `bundled` (made, or pointed again after the app moved).
/// `None`, with the reason logged, when the folder is a link or no folder, or when its
/// `keitora` is something other than a link: neither is touched.
#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn pane_cli_dir_in(data_dir: &Path, bundled: &Path) -> Option<PathBuf> {
    match link_for_panes(data_dir, bundled) {
        Ok(dir) => Some(dir),
        Err(e) => {
            eprintln!("keitora-app: the panes get no keitora CLI folder: {e}");
            None
        }
    }
}

#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn link_for_panes(data_dir: &Path, bundled: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let dir = data_dir.join(PANE_BIN);
    let at = |e: std::io::Error| format!("{}: {e}", dir.display());
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
            return Err(format!("{} is not a plain folder", dir.display()));
        }
        // Only its owner may do this.
        Ok(_) => std::fs::set_permissions(&dir, PermissionsExt::from_mode(0o700)).map_err(at)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(at)?,
        Err(e) => return Err(at(e)),
    }
    let link = dir.join("keitora");
    if std::fs::read_link(&link).is_ok_and(|to| to == bundled) {
        return Ok(dir);
    }
    keitora_core::hooks::cli_install::install_symlink(bundled, &link)?;
    Ok(dir)
}

/// [`pane_cli_dir_in`] for this build's shipped CLI; `None` without one (a dev or
/// translocated build), so the panes' `PATH` is unchanged and nothing is made.
#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn pane_cli_dir_for_data(data_dir: &Path) -> Option<PathBuf> {
    pane_cli_dir_in(data_dir, &crate::hooks::shipped_cli()?)
}

/// A binary's `--version`.
pub(crate) type VersionFn = Arc<dyn Fn(&Path) -> Option<String> + Send + Sync>;
/// The `keitora` on PATH, looked up again on every probe.
pub(crate) type OnPathFn = Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>;

/// The managed copy's folder and the lookups the probe and the refresh run on (tests
/// inject them).
pub(crate) struct CliParts {
    /// See [`managed_dir`].
    pub dir: PathBuf,
    /// The CLI shipped beside the app.
    pub bundled: PathBuf,
    pub on_path: OnPathFn,
    pub version: VersionFn,
    /// Runs a probe off the caller's thread.
    pub spawn: fn(Box<dyn FnOnce() + Send>),
    /// Between probes.
    pub every: Duration,
}

impl CliParts {
    /// The real ones on the machine `host` describes: only on Windows, on the user's real
    /// home, in a build that ships its CLI.
    pub(crate) fn production(host: &crate::real::HostEnv) -> Option<CliParts> {
        let dir = managed_dir(cfg!(windows), host.managed_cli_base.clone())?;
        let bundled = crate::hooks::shipped_cli()?;
        let on_path_env = host.spawn.clone();
        let login = host.login_tools().cloned();
        let version_env = host.spawn.clone();
        Some(CliParts {
            dir,
            bundled,
            on_path: Arc::new(move || crate::real::keitora_on_path(&on_path_env, login.as_ref())),
            version: Arc::new(move |bin| real_version(bin, &version_env)),
            spawn: |job| {
                std::thread::spawn(job);
            },
            every: PROBE_EVERY,
        })
    }
}

/// `bin --version`, without the herdr variables a child would inherit from `env`.
fn real_version(bin: &Path, env: &keitora_core::run::SpawnEnv) -> Option<String> {
    let proc_ = crate::settings::StrippedProc::over(keitora_core::deps::RealProc, env);
    keitora_core::deps::binary_version_with(&proc_, bin, env.names().map(Into::into))
        .ok()
        .map(|(v, _)| v.to_string())
}

/// The `keitora` on PATH as last probed, refreshed off the caller's thread every period
/// and right after a refresh.
pub(crate) struct CliProbe {
    parts: CliParts,
    result: Arc<Mutex<Option<PathCli>>>,
    /// The shipped CLI's version, kept once found (it doesn't change while the app runs).
    bundled_version: Arc<Mutex<Option<String>>>,
    running: Arc<AtomicBool>,
    last: Option<Instant>,
}

impl CliProbe {
    pub(crate) fn new(parts: CliParts) -> CliProbe {
        CliProbe {
            parts,
            result: Arc::default(),
            bundled_version: Arc::default(),
            running: Arc::default(),
            last: None,
        }
    }

    /// Start a probe at `now` when one is due and none is running.
    pub(crate) fn poll(&mut self, now: Instant) {
        let due = self
            .last
            .is_none_or(|l| now.saturating_duration_since(l) >= self.parts.every);
        if !due || self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        self.last = Some(now);
        let on_path = Arc::clone(&self.parts.on_path);
        let version = Arc::clone(&self.parts.version);
        let bundled = self.parts.bundled.clone();
        let managed = self.parts.dir.join(MANAGED_NAME);
        let (result, kept, running) = (
            Arc::clone(&self.result),
            Arc::clone(&self.bundled_version),
            Arc::clone(&self.running),
        );
        (self.parts.spawn)(Box::new(move || {
            let found = on_path().and_then(|p| {
                let bundled_version = {
                    let mut k = lock(&kept);
                    if k.is_none() {
                        *k = version(&bundled);
                    }
                    k.clone()
                };
                probe(&p, &bundled, bundled_version, &managed, &*version)
            });
            *lock(&result) = found;
            running.store(false, Ordering::SeqCst);
        }));
    }

    /// The last probe's answer.
    pub(crate) fn current(&self) -> Option<PathCli> {
        lock(&self.result).clone()
    }

    /// Refresh the managed copy (see [`refresh`]); the next poll probes again.
    pub(crate) fn refresh(&mut self) -> Refresh {
        let on_path = (self.parts.on_path)();
        let done = refresh(on_path.as_deref(), &self.parts.dir, &self.parts.bundled);
        self.last = None;
        done
    }
}

#[cfg(test)]
#[path = "managed_cli_tests.rs"]
mod tests;
