//! The stops of the home's terminal server from outside a session: `--stop-managed-server`
//! (the installer runs it before it replaces the install folder's herdr with a changed build,
//! the uninstaller before it removes it) and an update's quit. The server outlives the app, so
//! both are load-bearing: a running server holds the bundled herdr open.
//!
//! An update's quit on Windows leaves the server to the installer it starts when that
//! installer's bare `--stop-managed-server` would find it (the default home), and on macOS
//! leaves a server whose launch record names the staged bundle's build: the swap puts the same
//! build in place, and the new app adopts the server. The lifecycle is `keitora_live::server`;
//! here the app adds its own checks and the running exe.

use std::path::PathBuf;

use keitora_core::run::RunSettings;
use keitora_live::LiveHost;

use crate::updates::{ManagedServer, StagedHerdr};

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
    /// Whether the installer's bare `--stop-managed-server` names this server
    /// ([`keitora_live::server::installed::installer_names_server`]); when it doesn't (another
    /// home, a pinned build), an update by installer stops it here first.
    pub installer_stops_it: bool,
}

impl HomeServer {
    /// The build the home's server runs, by its launch record: through this run's host when
    /// it has one, else read from the installed home.
    fn running_build(&self) -> Option<String> {
        match &self.host {
            Some(host) => host.running_build(),
            None => {
                let exe = std::env::current_exe().ok();
                keitora_live::server::installed::running_build(
                    &self.settings,
                    self.pin.clone(),
                    exe.as_deref(),
                )
            }
        }
    }

    /// Stop the server and wait for it to exit, whoever started it.
    fn stop(&self) -> Result<(), String> {
        match &self.host {
            Some(host) => host.stop_for_update().map_err(|e| e.to_string()),
            None => match stop_installed(&self.settings, self.pin.clone()) {
                keitora_live::server::installed::STOPPED => Ok(()),
                _ => Err("the terminal server runs and could not be stopped".into()),
            },
        }
    }
}

impl ManagedServer for HomeServer {
    fn stop_for_update(&self, staged: &StagedHerdr) -> Result<(), String> {
        stop_for(
            staged,
            self.installer_stops_it,
            || self.running_build(),
            || self.stop(),
        )
    }
}

/// An update's stop decision. An installer (Windows) whose own stop names this server
/// (`installer_stops_it`) stops nothing here: it decides on its own, and stops the server only
/// for a changed build. One whose stop would miss it (it runs on another home than the bare
/// call resolves) gets it stopped by `stop`, or its locked herdr files would fail the install.
/// A staged bundle (macOS) whose build is the
/// one `running` reads the server runs leaves it running; any other (another build, a bundle
/// or a server of no known build) is stopped by `stop`, as every update did before. `running`
/// is read only for a staged build.
pub(crate) fn stop_for(
    staged: &StagedHerdr,
    installer_stops_it: bool,
    running: impl FnOnce() -> Option<String>,
    stop: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    match staged {
        StagedHerdr::Installer if installer_stops_it => Ok(()),
        StagedHerdr::Installer => {
            log::info!("update: the installer won't find this home's terminal server; stopping it");
            stop()
        }
        StagedHerdr::Build(fingerprint) if running().as_deref() == Some(fingerprint.as_str()) => {
            log::info!("update: the terminal server keeps running (same build)");
            Ok(())
        }
        StagedHerdr::Build(_) | StagedHerdr::Unknown => stop(),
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
        // No host and no home: nothing is read, started or stopped, whatever is staged.
        let server = HomeServer {
            host: None,
            settings: RunSettings::demo(),
            pin: Some(PathBuf::from(r"D:\x\keitora-herdr.exe")),
            installer_stops_it: false,
        };
        for staged in [
            StagedHerdr::Installer,
            StagedHerdr::Unknown,
            StagedHerdr::Build(FP.into()),
        ] {
            assert_eq!(server.stop_for_update(&staged), Ok(()), "{staged:?}");
        }
        assert_eq!(server.running_build(), None);
        assert_eq!(stop_installed(&RunSettings::demo(), None), 0);
    }

    const FP: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const OTHER_FP: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    /// What [`stop_for`] did with `staged`, the server running `running`, its stop answering
    /// `stop`: its answer, how often it read the running build and how often it stopped.
    fn decide(
        staged: &StagedHerdr,
        running: Option<&str>,
        stop: Result<(), String>,
    ) -> (Result<(), String>, u32, u32) {
        decide_on(staged, true, running, stop)
    }

    /// [`decide`], `installer_stops_it` saying whether the installer's own stop names the
    /// server.
    fn decide_on(
        staged: &StagedHerdr,
        installer_stops_it: bool,
        running: Option<&str>,
        stop: Result<(), String>,
    ) -> (Result<(), String>, u32, u32) {
        let (reads, stops) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
        let r = stop_for(
            staged,
            installer_stops_it,
            || {
                reads.set(reads.get() + 1);
                running.map(Into::into)
            },
            || {
                stops.set(stops.get() + 1);
                stop
            },
        );
        (r, reads.get(), stops.get())
    }

    #[test]
    fn an_installer_stage_stops_nothing() {
        // The installer decides: nothing is read or stopped here, whatever runs.
        for running in [None, Some(FP), Some(OTHER_FP)] {
            assert_eq!(
                decide(&StagedHerdr::Installer, running, Ok(())),
                (Ok(()), 0, 0),
                "{running:?}"
            );
        }
    }

    #[test]
    fn an_installer_stage_on_a_home_its_stop_misses_stops_it_once() {
        // The installer's bare stop resolves the default home: a server on another home is
        // stopped here, once, without reading what runs.
        for running in [None, Some(FP), Some(OTHER_FP)] {
            assert_eq!(
                decide_on(&StagedHerdr::Installer, false, running, Ok(())),
                (Ok(()), 0, 1),
                "{running:?}"
            );
        }
        // A stop that fails fails the update.
        let failed = Err("won't stop".to_string());
        assert_eq!(
            decide_on(&StagedHerdr::Installer, false, None, failed.clone()),
            (failed, 0, 1)
        );
    }

    /// A fake profile root; nothing is created under it.
    fn profile() -> PathBuf {
        PathBuf::from(if cfg!(windows) { r"D:\scratch\u" } else { "/u" })
    }

    /// Run settings resolved as the installed app resolves them, under the fake [`profile`],
    /// from `args` and the environment `env`.
    fn installed_settings(args: keitora_core::run::RunArgs, env: &[(&str, &str)]) -> RunSettings {
        use keitora_core::run::{resolve_with, Guard, OsDirs, RunArgs};
        let p = profile();
        let os = OsDirs {
            home: Some(p.join("home")),
            config: Some(p.join("config")),
            data_local: Some(p.join("local")),
            state: Some(p.join("state")),
        };
        let lookup = |k: &str| {
            env.iter()
                .find(|(name, _)| *name == k)
                .map(|(_, v)| std::ffi::OsString::from(v))
        };
        let args = RunArgs {
            installed: true,
            data_dir_name: "com.example.app",
            ..args
        };
        resolve_with(&args, &lookup, &os, &[], Guard::Off).unwrap()
    }

    #[test]
    fn the_installer_names_only_the_server_its_bare_call_resolves() {
        use keitora_core::run::RunArgs;
        use keitora_live::server::installed::installer_names_server;
        let bare = installed_settings(RunArgs::default(), &[]);
        let default = installed_settings(RunArgs::default(), &[]);
        assert!(installer_names_server(&default, None, Some(&bare)));
        // The installer inherits the app's environment, so its bare call sees the same
        // overrides; resolved without them, it would miss the server.
        let data = profile().join("env-data");
        let env = [("KEITORA_DATA_DIR", data.to_str().unwrap())];
        let by_env = installed_settings(RunArgs::default(), &env);
        let bare_by_env = installed_settings(RunArgs::default(), &env);
        assert!(installer_names_server(&by_env, None, Some(&bare_by_env)));
        assert!(!installer_names_server(&by_env, None, Some(&bare)));
        // Another data folder, home root or herdr home: the bare call misses it.
        for args in [
            RunArgs {
                data_dir: Some(profile().join("other-data")),
                ..RunArgs::default()
            },
            RunArgs {
                home_root: Some(profile().join("wt")),
                ..RunArgs::default()
            },
            RunArgs {
                herdr_home: Some(profile().join("other-herdr")),
                ..RunArgs::default()
            },
        ] {
            let other = installed_settings(args.clone(), &[]);
            assert!(
                !installer_names_server(&other, None, Some(&bare)),
                "{args:?}"
            );
        }
        // A pinned build, no bare settings, or no home: never the installer's.
        let pin = profile().join("dev").join("keitora-herdr");
        assert!(!installer_names_server(&default, Some(&pin), Some(&bare)));
        assert!(!installer_names_server(&default, None, None));
        assert!(!installer_names_server(
            &RunSettings::demo(),
            None,
            Some(&bare)
        ));
    }

    /// A server on the default home is left to the installer; one on another home is stopped
    /// once by the update itself.
    #[test]
    fn an_update_by_installer_stops_only_a_server_its_stop_misses() {
        use keitora_core::run::RunArgs;
        use keitora_live::server::installed::installer_names_server;
        let bare = installed_settings(RunArgs::default(), &[]);
        let decide_for = |settings: &RunSettings| {
            let stops = std::cell::Cell::new(0);
            let r = stop_for(
                &StagedHerdr::Installer,
                installer_names_server(settings, None, Some(&bare)),
                || None,
                || {
                    stops.set(stops.get() + 1);
                    Ok(())
                },
            );
            (r, stops.get())
        };
        assert_eq!(
            decide_for(&installed_settings(RunArgs::default(), &[])),
            (Ok(()), 0)
        );
        let other = installed_settings(
            RunArgs {
                data_dir: Some(profile().join("other-data")),
                ..RunArgs::default()
            },
            &[],
        );
        assert_eq!(decide_for(&other), (Ok(()), 1));
    }

    #[test]
    fn a_staged_build_equal_to_the_running_one_stops_nothing() {
        let staged = StagedHerdr::Build(FP.into());
        assert_eq!(decide(&staged, Some(FP), Ok(())), (Ok(()), 1, 0));
        // Even a server that couldn't be stopped: no stop is tried.
        assert_eq!(
            decide(&staged, Some(FP), Err("won't stop".into())),
            (Ok(()), 1, 0)
        );
    }

    #[test]
    fn a_staged_build_different_from_the_running_one_stops_it() {
        let staged = StagedHerdr::Build(FP.into());
        assert_eq!(decide(&staged, Some(OTHER_FP), Ok(())), (Ok(()), 1, 1));
        // A stop that fails fails the update, so the app stays open and it can be retried.
        let failed = Err("the terminal server runs and could not be stopped".to_string());
        assert_eq!(
            decide(&staged, Some(OTHER_FP), failed.clone()),
            (failed, 1, 1)
        );
    }

    #[test]
    fn an_unknown_stage_or_unknown_running_build_stops_it() {
        // An unknown stage stops without reading what runs.
        for running in [None, Some(FP)] {
            assert_eq!(
                decide(&StagedHerdr::Unknown, running, Ok(())),
                (Ok(()), 0, 1),
                "{running:?}"
            );
        }
        // A staged build, but no launch record names a live server's build (none, another
        // process's, a dev or pinned build's): stopped.
        assert_eq!(
            decide(&StagedHerdr::Build(FP.into()), None, Ok(())),
            (Ok(()), 1, 1)
        );
        let failed = Err("won't stop".to_string());
        assert_eq!(
            decide(&StagedHerdr::Unknown, None, failed.clone()),
            (failed, 0, 1)
        );
    }

    /// With no host, the running build is read from the installed home's launch record, and
    /// counts only while the process it names runs. The home is a temp `--home` root; the
    /// only process read is this test's own.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_run_without_a_host_reads_the_running_build_from_the_installed_home() {
        use keitora_core::run::{resolve_with, Guard, OsDirs, RunArgs};
        use keitora_live::server::isolation::ProcessId;
        use keitora_live::server::launch_record::{self, Launch};
        use keitora_live::server::lifecycle::RealServerOps;
        use keitora_live::server::ServerOps;

        let tmp = crate::state_file::tests::TempDir::new("update-running-build");
        let args = RunArgs {
            data_dir_name: "com.example.app",
            home_root: Some(tmp.0.join("t")),
            ..RunArgs::default()
        };
        let mut settings =
            resolve_with(&args, &|_| None, &OsDirs::default(), &[], Guard::Off).unwrap();
        // The one variable the server's home needs for its panes (the system folder on
        // Windows, the login shell on a Mac), as the app's own environment carries it.
        let shell = match cfg!(windows) {
            true => ("SystemRoot", r"C:\Windows"),
            false => ("SHELL", "/bin/zsh"),
        };
        settings.spawn_env =
            keitora_core::run::SpawnEnv::new(vec![(shell.0.into(), shell.1.into())]);
        let herdr_home = settings.homes.as_ref().unwrap().herdr.home.clone();
        assert!(herdr_home.starts_with(&tmp.0), "{herdr_home:?}");
        let server = HomeServer {
            host: None,
            settings,
            pin: Some(tmp.0.join("dev").join(if cfg!(windows) {
                "keitora-herdr.exe"
            } else {
                "keitora-herdr"
            })),
            installer_stops_it: false,
        };
        assert_eq!(server.running_build(), None, "no record");
        let me = std::process::id();
        let facts = RealServerOps.process(me).expect("this test's own process");
        let write = |start_time: u64| {
            let launch = Launch {
                id: ProcessId {
                    pid: me,
                    start_time,
                },
                fingerprint: Some(FP.into()),
                inputs: None,
            };
            std::fs::create_dir_all(&herdr_home).unwrap();
            std::fs::write(
                launch_record::path(&herdr_home),
                launch_record::text(&launch),
            )
            .unwrap();
        };
        write(facts.start_time);
        assert_eq!(server.running_build().as_deref(), Some(FP));
        assert_eq!(
            server.stop_for_update(&StagedHerdr::Build(FP.into())),
            Ok(()),
            "the same build: kept"
        );
        // A record of the same PID started at another time names another process.
        write(facts.start_time + 1);
        assert_eq!(server.running_build(), None);
    }
}
