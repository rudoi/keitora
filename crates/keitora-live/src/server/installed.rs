//! `--stop-managed-server`, the installer's and uninstaller's stop: the home's server stopped
//! from another process before the install folder's herdr is replaced or removed. A detached
//! server holds `herdr\keitora-herdr.exe` open, so the stop is load-bearing.
//!
//! The server is the one the Run settings name, the same as a run on that home starts
//! ([`crate::host::home_host`]): its home is the Run settings' herdr home
//! (`<data>\live-herdr\herdr` by default), its build the Run settings' own herdr, else `pin`
//! (`--herdr-patched-bin`), else the bundled one beside the app. The exit codes are the NSIS
//! contract: `0` stopped or nothing to stop, `1` it runs and could not be stopped (`2`, an
//! older build without the flag, is the installer's own reading of a parse failure).
//!
//! [`running_build`] reads, for the same server, which build its launch record says it runs:
//! an in-app update on macOS leaves a server of the staged build running.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use keitora_core::herdr_bundle::{bundled_dir_for, bundled_or_pinned, BUNDLED_EXE_NAME};
use keitora_core::run::{Homes, RunSettings};

use super::lifecycle::{Server, ServerHome, StopFound};
use super::paths::ServerPaths;
use super::{ServerOps, ServerSettings};

/// The exit code of a stop that stopped the server or found none.
pub const STOPPED: i32 = 0;
/// The exit code of a server that runs and could not be stopped.
pub const NOT_STOPPED: i32 = 1;

/// The server a run on `settings`' home starts: the Run settings' herdr build, else `pin`,
/// else the bundled one beside `exe`; in the Run settings' herdr home.
pub fn installed_server(
    settings: &RunSettings,
    pin: Option<PathBuf>,
    exe: Option<&Path>,
) -> Result<ServerSettings, String> {
    let homes = settings
        .homes
        .as_ref()
        .ok_or("a run without a home has no terminal server")?;
    let bundled = bundled_or_pinned(pin, exe);
    if homes.herdr.bin.is_none() && bundled.is_none() {
        return Err("no bundled keitora-herdr beside the app".into());
    }
    Ok(ServerSettings::from_homes(
        homes,
        bundled.as_deref().unwrap_or(Path::new("")),
    ))
}

/// The paths of the server an installed app runs on `homes`, as another process names them
/// (the perf harness's guards keep clear of it): the Run settings' herdr home and sockets.
/// Only the home and sockets are meant to be read: `bin` is the Run settings' own herdr
/// when they name one, else empty, since the bundled build sits beside the installed app,
/// which another process can't locate.
pub fn installed_server_paths(homes: &Homes) -> ServerPaths {
    ServerPaths::new(
        super::platform::current(),
        &ServerSettings::from_homes(homes, Path::new("")),
    )
}

/// Whether the installer's own `--stop-managed-server`, run with no flags (`bare`: the Run
/// settings that call resolves), names the server a run on `settings` with `pin` starts: the
/// same herdr home, sockets and build setting ([`installed_server_paths`]). A pinned build, a
/// run without a home, or a bare call that resolved none never match: that server is the run's
/// own to stop.
pub fn installer_names_server(
    settings: &RunSettings,
    pin: Option<&Path>,
    bare: Option<&RunSettings>,
) -> bool {
    if pin.is_some() {
        return false;
    }
    match (&settings.homes, bare.and_then(|b| b.homes.as_ref())) {
        (Some(run), Some(bare)) => installed_server_paths(run) == installed_server_paths(bare),
        _ => false,
    }
}

/// Stop the home's server for an install: see the module doc. `exe` is the running app.
pub fn stop_installed(settings: &RunSettings, pin: Option<PathBuf>, exe: Option<&Path>) -> i32 {
    let server = match installed_server(settings, pin, exe) {
        Ok(s) => s,
        Err(e) => match unnamed_server(settings, exe) {
            Some(s) => s,
            None => {
                eprintln!("keitora-app: no terminal server to stop ({e})");
                return STOPPED;
            }
        },
    };
    stop_on(
        super::platform::current(),
        server,
        settings.spawn_env.pairs(),
        real_ops(),
    )
}

/// The build the home's server runs, by its launch record, for an update that may spare it
/// (see [`running_build_on`]): the server [`stop_installed`] would stop, found the same way.
/// `None` when no home, no build or no launch record names a live server's build. Only reads.
pub fn running_build(
    settings: &RunSettings,
    pin: Option<PathBuf>,
    exe: Option<&Path>,
) -> Option<String> {
    let server = installed_server(settings, pin, exe)
        .ok()
        .or_else(|| unnamed_server(settings, exe))?;
    running_build_on(
        super::platform::current(),
        server,
        settings.spawn_env.pairs(),
        real_ops(),
    )
}

/// The fingerprint the launch record in `server`'s home names, when that record names a
/// process alive now with the start time it recorded ([`Server::running_build`]), through
/// `ops` (`None`: this platform starts no server, so none runs). Reads the record and the
/// process's facts only: nothing is started, stopped or written.
pub fn running_build_on(
    rules: &'static dyn super::platform::PlatformRules,
    server: ServerSettings,
    vars: &[(OsString, OsString)],
    ops: Option<Arc<dyn ServerOps>>,
) -> Option<String> {
    let home = ServerHome::to_stop(rules, server, vars).ok()?;
    Server::new(home, ops?).running_build()
}

/// On a Mac, the home's server when no build is there to name it: one may still run from a
/// deleted build, and is then reported as not stopped. Named by where the build would be.
fn unnamed_server(settings: &RunSettings, exe: Option<&Path>) -> Option<ServerSettings> {
    let homes = settings
        .homes
        .as_ref()
        .filter(|_| cfg!(target_os = "macos"))?;
    let dir = exe.and_then(Path::parent).unwrap_or(Path::new("/"));
    let bin = bundled_dir_for(dir).join(BUNDLED_EXE_NAME);
    Some(ServerSettings::from_homes(homes, &bin))
}

/// The OS calls a real stop makes; `None` where this build starts no server.
#[cfg(any(windows, target_os = "macos"))]
fn real_ops() -> Option<Arc<dyn ServerOps>> {
    Some(Arc::new(super::lifecycle::RealServerOps))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn real_ops() -> Option<Arc<dyn ServerOps>> {
    None
}

/// Stop the server `server` describes, by `rules`, through `ops` (`None`: this platform
/// starts none, so there is nothing to stop), with the app's child environment `vars`.
pub fn stop_on(
    rules: &'static dyn super::platform::PlatformRules,
    server: ServerSettings,
    vars: &[(OsString, OsString)],
    ops: Option<Arc<dyn ServerOps>>,
) -> i32 {
    let Some(ops) = ops else {
        eprintln!("keitora-app: this build starts no terminal server here; nothing to stop");
        return STOPPED;
    };
    let home = match ServerHome::to_stop(rules, server, vars) {
        Ok(home) => home,
        Err(e) => {
            eprintln!("keitora-app: no terminal server to stop ({e})");
            return STOPPED;
        }
    };
    match Server::new(home, ops).stop_found() {
        Ok(StopFound::NothingRan) => STOPPED,
        Ok(StopFound::Stopped) => {
            eprintln!("keitora-app: the terminal server stopped");
            STOPPED
        }
        Err(e) => {
            eprintln!("keitora-app: could not stop the terminal server: {e}");
            NOT_STOPPED
        }
    }
}
