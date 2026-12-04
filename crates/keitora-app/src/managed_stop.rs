//! The stops of the home's terminal server from outside a session: `--stop-managed-server`
//! (the installer and uninstaller run it before the install folder's herdr is replaced or
//! removed) and an update's quit. The server outlives the app, so both are load-bearing: a
//! running server holds the bundled herdr open. The lifecycle is
//! `keitora_live::server`; here the app adds its own checks and the running exe.

use std::path::PathBuf;

use keitora_core::run::RunSettings;
use keitora_live::LiveHost;

use crate::updates::ManagedServer;

/// Stop the server a run on `settings`' home starts, or with `pin` (`--herdr-patched-bin`)
/// the development build's, if one runs. The exit code: 0 stopped or nothing to stop, 1 it
/// runs and could not be stopped.
pub fn stop_installed(settings: &RunSettings, pin: Option<PathBuf>) -> i32 {
    let exe = std::env::current_exe().ok();
    if let Some(exe) = &exe {
        if let Err(e) = check_managed_location(exe) {
            eprintln!("keitora-app: no terminal server to stop ({e})");
            return keitora_live::server::installed::STOPPED;
        }
    }
    keitora_live::server::stop_installed(settings, pin, exe.as_deref())
}

/// Refuse the managed server for an app bundle run from a disk image or translocated by
/// Gatekeeper: its path is read-only or changes per launch, so the server it starts would look
/// like another program's after a relaunch. The same check the updater makes, and its message.
pub(crate) fn check_managed_location(exe: &std::path::Path) -> Result<(), String> {
    use keitora_updater::bundle::{bundle_of, check_location};
    match bundle_of(exe) {
        Some(bundle) => check_location(&bundle).map_err(|e| e.to_string()),
        None => Ok(()),
    }
}

/// The home's server as an update's quit stops it: through this run's host when it has one
/// (its own server, or the detached one it adopted), else as the installer would.
pub struct HomeServer {
    pub host: Option<LiveHost>,
    pub settings: RunSettings,
    pub pin: Option<PathBuf>,
}

impl ManagedServer for HomeServer {
    fn stop_for_update(&self) -> Result<(), String> {
        match &self.host {
            Some(host) => host.stop_for_update().map_err(|e| e.to_string()),
            None => match stop_installed(&self.settings, self.pin.clone()) {
                keitora_live::server::installed::STOPPED => Ok(()),
                _ => Err("the terminal server runs and could not be stopped".into()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_run_from_a_disk_image_or_translocated_has_no_managed_server() {
        // Its path changes per launch (or is read-only): the server it starts would look like
        // another program's after a relaunch.
        for bad in [
            "/Volumes/Keitora/Keitora.app/Contents/MacOS/keitora-app",
            "/private/var/folders/x/AppTranslocation/y/d/Keitora.app/Contents/MacOS/keitora-app",
        ] {
            let e = check_managed_location(std::path::Path::new(bad)).unwrap_err();
            assert!(e.contains("Applications"), "{e}");
        }
        for ok in [
            "/Applications/Keitora.app/Contents/MacOS/keitora-app",
            // Not an app bundle (a development build, Linux, Windows): nothing to check.
            "/u/proj/target/debug/keitora-app",
            r"C:\Program Files\Keitora\keitora-app.exe",
        ] {
            check_managed_location(std::path::Path::new(ok)).unwrap();
        }
    }

    #[test]
    fn a_run_without_a_home_has_nothing_to_stop_for_an_update() {
        // No host and no home: nothing is read, started or stopped.
        let server = HomeServer {
            host: None,
            settings: RunSettings::demo(),
            pin: Some(PathBuf::from(r"D:\x\keitora-herdr.exe")),
        };
        assert_eq!(server.stop_for_update(), Ok(()));
        assert_eq!(stop_installed(&RunSettings::demo(), None), 0);
    }
}
