//! The app's updater state (`UpdatesProvider.tsx`): one store, the only owner of the
//! updater's state, read by the banner and (later) the settings section, the close guard
//! and the self-updater.
//!
//! The store holds its own event stream (every subscriber sees every event), subscribes
//! before it reads the seed, and reduces both through `crate::banners::update::reduce`,
//! which never lets a seed overwrite fresher event state. It notifies only when the state
//! changed. A manual check's status toasts here, as React's provider does.
//!
//! Also here: which updater a run gets ([`pick`]), the background checks
//! ([`schedule_checks`]), what quitting for an update does besides closing the windows
//! ([`UpdateQuit`]: stop the app's managed server unless the update keeps its build, commit the
//! staged install), and the close hold ([`close_hold`]: a close cancels a download, and waits
//! out an apply).

use std::sync::Arc;
use std::time::Duration;

use crate::banners::update::{
    banner_of, install_update, reduce, toast_for, UpdateBanner, UpdatesAction, UpdatesState,
};
use futures::StreamExt;
use gpui_kit::{App, AppContext, Context, Entity, Global, Task};
use keitora_core::herdr_build;
use keitora_surfaces::updates::{UpdatePhase, UpdateStatus};
use keitora_surfaces::{UpdateEvent, Updates};
use keitora_updater::bundle::HERDR_DIR;
use keitora_updater::install::{self, InstallerRunner, Pending};
use keitora_updater::latest;
use keitora_updater::manifest::{self, Platform};
use keitora_updater::release::{
    BundleInstaller, Config, DryRunInstaller, Installer, NsisInstaller, ReleaseUpdater,
};
use keitora_updater::transport::Transport;
use keitora_updater::verify::UpdateKey;

use crate::config::UpdaterChoice;
use crate::state_file::StateFile;
use crate::toast::{self, Toast};

/// The first background check comes this long after launch (the Tauri updater's).
pub const FIRST_CHECK_DELAY: Duration = Duration::from_secs(30);
/// Then one every this long.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// The release channel's updater (GitHub's latest `v*` release, as the Tauri Keitora reads it),
/// downloading into `dir`, reading `url` instead of the channel's address when given, installing in place of `exe` (or, in a dry run, only staging
/// the command for printing). It first takes `dir` for this instance (the returned file holds
/// it; keep it for as long as the updater lives) and empties it of what an earlier run left.
/// `None` when another instance holds the folder: that one updates, this one doesn't.
pub fn release_updater(
    dir: &std::path::Path,
    url: Option<String>,
    dry_run: bool,
    exe: std::path::PathBuf,
    pending: Pending,
) -> Result<(ReleaseUpdater, std::fs::File), String> {
    let held = install::lock_dir(dir).map_err(|e| e.to_string())?;
    install::clean(dir);
    let installer: Arc<dyn Installer> = if dry_run {
        Arc::new(DryRunInstaller)
    } else if cfg!(target_os = "macos") {
        Arc::new(BundleInstaller { exe })
    } else {
        Arc::new(NsisInstaller { exe })
    };
    let updater = ReleaseUpdater::new(Config {
        transport: if url.is_some() {
            Transport::with_override()
        } else {
            Transport::release()
        },
        latest_url: url.unwrap_or_else(|| latest::LATEST_RELEASE_URL.to_string()),
        current_version: manifest::parse_version(crate::shell::identity::VERSION)
            .expect("the app's version is semver"),
        platform: Platform::current(),
        key: UpdateKey::embedded(),
        updates_dir: dir.to_path_buf(),
        installer,
        pending,
    });
    Ok((updater, held))
}

/// The updater a run gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// The mock backend's simulation (scenarios, screenshots, tests).
    Mock,
    /// The release channel.
    Release,
    /// None.
    Off,
}

/// Which updater a run gets. `--updater` decides when given (the release channel only when
/// the run may update: a plain run with a data folder). Otherwise a plain run updates from the
/// release channel in a release build and has no updater in a development one; every other
/// run (screenshots, perf, a seeded view) keeps the mock's simulation.
pub fn pick(
    flag: Option<UpdaterChoice>,
    may_update: bool,
    release_build: bool,
    dry_run: bool,
) -> Pick {
    match flag {
        Some(UpdaterChoice::Mock) => Pick::Mock,
        Some(UpdaterChoice::Off) => Pick::Off,
        Some(UpdaterChoice::Release) if may_update => Pick::Release,
        Some(UpdaterChoice::Release) => Pick::Off,
        None if !may_update => Pick::Mock,
        None if release_build || dry_run => Pick::Release,
        None => Pick::Off,
    }
}

/// The keitora-herdr build a staged update carries, as far as the app can tell before it quits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StagedHerdr {
    /// Windows: an installer program runs, and it decides about the server (it compares the
    /// installed build with its own and stops the server only when they differ).
    Installer,
    /// macOS: the staged bundle has no readable `build-fingerprint` (an older or a
    /// development bundle).
    Unknown,
    /// macOS: the staged bundle's build fingerprint.
    Build(String),
}

impl StagedHerdr {
    /// What `pending` stages: a bundle (macOS) is read for its bundled herdr's fingerprint;
    /// anything else is an installer. Only reads.
    pub fn of(pending: &Pending) -> StagedHerdr {
        let Some(bundle) = pending.staged_bundle() else {
            return StagedHerdr::Installer;
        };
        match herdr_build::read_beside(&bundle.join(HERDR_DIR), |f| std::fs::read_to_string(f)) {
            Some(build) => StagedHerdr::Build(build.fingerprint),
            None => StagedHerdr::Unknown,
        }
    }
}

/// The home's terminal server, whose bundled herdr an update may replace with the app. It
/// outlives the app, so when the update replaces its build it must be stopped before the swap,
/// or the swapped-in app would find a server of another build. A Windows installer decides on
/// its own (it stops the server only for a changed build), and a macOS bundle that carries the
/// build the server runs leaves it running, to be adopted by the new app.
pub trait ManagedServer {
    /// Stop the server for an update, or leave it when the staged build is the one it runs;
    /// a stop waits for it to exit, and an error stops the update.
    fn stop_for_update(&self, staged: &StagedHerdr) -> Result<(), String>;
}

/// An app that runs no managed server (the tests' quit).
#[cfg(test)]
pub struct NoManagedServer;

#[cfg(test)]
impl ManagedServer for NoManagedServer {
    fn stop_for_update(&self, _: &StagedHerdr) -> Result<(), String> {
        Ok(())
    }
}

/// What a quit for an update does before the windows close: stop the managed server unless the
/// staged update keeps its build ([`ManagedServer::stop_for_update`]), then commit the staged
/// install. `main` runs it once the app has quit; on macOS, whose app loop never returns, the
/// quit runs it once the windows have closed. Set only for the release updater.
pub struct UpdateQuit {
    pub pending: Pending,
    pub server: Box<dyn ManagedServer>,
    pub runner: Arc<dyn InstallerRunner>,
}

impl Global for UpdateQuit {}

impl UpdateQuit {
    /// Stop the server, unless the staged update keeps its build, and commit the install.
    pub fn commit(&self) -> Result<(), String> {
        if !self.pending.is_staged() {
            return Err("No update is staged.".into());
        }
        let staged = StagedHerdr::of(&self.pending);
        self.server.stop_for_update(&staged)?;
        self.pending.commit();
        Ok(())
    }

    /// Run the committed install now (macOS, after the windows closed).
    pub fn run_now(&self) {
        start_committed(&self.pending, &*self.runner);
    }
}

/// Start the committed install, if there is one, and record it in the log.
pub fn start_committed(pending: &Pending, runner: &dyn InstallerRunner) {
    match pending.run_committed(runner) {
        Ok(true) => crate::logging::lifecycle("update_install", &[]),
        Ok(false) => {}
        Err(e) => {
            crate::logging::lifecycle("update_install_failed", &[("error", &e.to_string())]);
            eprintln!("keitora-app: could not start the update: {e}");
        }
    }
}

/// Check in the background: the first time after [`FIRST_CHECK_DELAY`], then every
/// [`CHECK_INTERVAL`], each time only while the setting (re-read each time) allows it.
pub fn schedule_checks(updates: Arc<dyn Updates>, state: StateFile, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut wait = FIRST_CHECK_DELAY;
        loop {
            cx.background_executor().timer(wait).await;
            wait = CHECK_INTERVAL;
            if state.load_auto_check() {
                if let Err(e) = updates.update_check_background().await {
                    eprintln!("keitora-app: the background update check failed: {e}");
                }
            }
        }
    })
    .detach();
}

/// The window is going: an update still downloading is cancelled (it would be cut off anyway).
pub fn cancel_download(cx: &mut App) {
    if let Some(center) = cx.try_global::<UpdatesCenter>() {
        let store = center.0.read(cx);
        if store.state.phase == UpdatePhase::Downloading {
            store.updates.update_cancel();
        }
    }
}

/// The close hold: true while an update is being applied, so a half-done install isn't cut
/// off (the close is dropped). A download doesn't hold a close: it is
/// cancelled if the window does go ([`cancel_download`]).
pub fn close_hold(cx: &App) -> bool {
    cx.try_global::<UpdatesCenter>().is_some_and(|center| {
        let state = &center.0.read(cx).state;
        state.phase == UpdatePhase::Applying && state.installing
    })
}

pub struct UpdatesStore {
    /// The flow itself: check, download, apply, and their events.
    updates: Arc<dyn Updates>,
    state: UpdatesState,
    _events: Task<()>,
}

struct UpdatesCenter(Entity<UpdatesStore>);

impl Global for UpdatesCenter {}

/// Create the store and set the global. Called once in main.rs and the test harnesses,
/// right after the toast layer, before the shell is built.
pub fn init(updates: Arc<dyn Updates>, cx: &mut App) -> Entity<UpdatesStore> {
    let store = cx.new(|cx| UpdatesStore::new(updates, cx));
    cx.set_global(UpdatesCenter(store.clone()));
    store
}

/// The app's store; panics if `init` was not called.
pub fn store(cx: &App) -> Entity<UpdatesStore> {
    cx.global::<UpdatesCenter>().0.clone()
}

/// The app's store, once `init` ran.
#[cfg(any(test, target_os = "macos"))]
pub fn store_opt(cx: &App) -> Option<Entity<UpdatesStore>> {
    cx.try_global::<UpdatesCenter>().map(|c| c.0.clone())
}

impl UpdatesStore {
    fn new(updates: Arc<dyn Updates>, cx: &mut Context<Self>) -> Self {
        // Subscribe before the seed, so nothing between the two is missed.
        let mut events = updates.subscribe_updates();
        let seed = updates.update_status();
        let events = cx.spawn(async move |this, cx| {
            if let Ok(s) = seed.await {
                if this
                    .update(cx, |s_, cx| s_.apply(UpdatesAction::Seed(s), cx))
                    .is_err()
                {
                    return;
                }
            }
            while let Some(ev) = events.next().await {
                let alive = this.update(cx, |s, cx| match ev {
                    UpdateEvent::Status(e) => {
                        let toast = toast_for(&e).map(|text| match e.status {
                            UpdateStatus::Failed { .. } => Toast::error(text),
                            _ => Toast::info(text),
                        });
                        s.apply(UpdatesAction::Status(e), cx);
                        if let Some(t) = toast {
                            toast::show(cx, t);
                        }
                    }
                    UpdateEvent::Progress(p) => s.apply(UpdatesAction::Progress(p), cx),
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        UpdatesStore {
            updates,
            state: UpdatesState::default(),
            _events: events,
        }
    }

    /// Reduce `action`; notify only when the state changed.
    fn apply(&mut self, action: UpdatesAction, cx: &mut Context<Self>) {
        let next = reduce(&self.state, action);
        if next != self.state {
            self.state = next;
            cx.notify();
        }
    }

    pub fn state(&self) -> &UpdatesState {
        &self.state
    }

    /// Whether a check may start now, as Settings' Check now allows it: not while updates are
    /// unsupported, an update is underway, or a check is already running.
    #[cfg(any(test, target_os = "macos"))]
    pub fn can_check(&self) -> bool {
        crate::banners::update::check_allowed(&self.state)
    }

    /// The banner to show, if any.
    pub fn banner(&self) -> Option<UpdateBanner> {
        banner_of(&self.state)
    }

    /// Download, then apply, then quit for the update. One install at a time: the state's
    /// `installing` flag is the guard.
    pub fn install(&mut self, cx: &mut Context<Self>) {
        if self.state.installing {
            return;
        }
        self.apply(UpdatesAction::InstallStart, cx);
        let updates = self.updates.clone();
        cx.spawn(async move |this, cx| {
            // `BackendError`'s `Display` prefixes its kind; the banner reads the message.
            let download = updates.update_download();
            let apply_backend = updates.clone();
            let r = install_update(
                async move { download.await.map_err(|e| e.message().to_string()) },
                move || async move {
                    apply_backend
                        .update_apply()
                        .await
                        .map_err(|e| e.message().to_string())
                },
            )
            .await;
            let _ = this.update(cx, |s, cx| {
                // Quit for the update. A quit that can't go ahead fails the install and drops
                // what was staged, so Install can be tried again.
                let quit = r.is_ok();
                let r = r.and_then(|()| crate::shell::close::quit_for_update(cx));
                if quit && r.is_err() {
                    s.updates.update_abort();
                }
                s.apply(UpdatesAction::InstallEnd { error: r.err() }, cx);
            });
        })
        .detach();
    }

    /// Installing may restart the terminals (the home's server, which outlives the app, is
    /// stopped for it unless the update carries the build it runs, which can't be told before
    /// the update is downloaded): the banner says so.
    pub fn set_restarts_terminals(&mut self, cx: &mut Context<Self>) {
        if !self.state.restarts_terminals {
            self.state.restarts_terminals = true;
            cx.notify();
        }
    }

    /// Hide the shown version's banner for the session.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.apply(UpdatesAction::Dismiss, cx);
    }

    /// A manual check (the settings section's entry point). Its status arrives as a manual
    /// status event, which toasts.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        self.apply(UpdatesAction::CheckStart, cx);
        let checked = self.updates.update_check();
        cx.spawn(async move |this, cx| {
            let r = checked.await;
            let _ = this.update(cx, |s, cx| {
                if let Err(e) = r {
                    toast::failure(cx, Some("Update check failed"), &e);
                }
                s.apply(UpdatesAction::CheckEnd, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;

    use keitora_updater::install::InstallCommand;

    use super::*;
    use crate::state_file::tests::TempDir;

    const FP: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// A macOS update staged at `<dir>/.Keitora.app.update`, its bundled herdr's
    /// `build-fingerprint` holding `fingerprint` (none: no file). Nothing is swapped.
    pub(crate) fn mac_staged(dir: &Path, fingerprint: Option<&str>) -> Pending {
        let staged = dir.join(".Keitora.app.update");
        let herdr = staged.join(HERDR_DIR);
        std::fs::create_dir_all(&herdr).unwrap();
        if let Some(text) = fingerprint {
            std::fs::write(herdr.join(herdr_build::FILE), text).unwrap();
        }
        let pending = Pending::default();
        pending.stage(InstallCommand::reopen_after_swap(
            &dir.join("Keitora.app"),
            &staged,
        ));
        pending
    }

    #[test]
    fn an_installer_stages_installer() {
        let pending = Pending::default();
        pending.stage(InstallCommand::nsis(Path::new(
            "C:/x/updates/Keitora_0.2.0_x64-setup.exe",
        )));
        assert_eq!(StagedHerdr::of(&pending), StagedHerdr::Installer);
        // Nothing staged reads the same; the quit refuses it before any stop.
        assert_eq!(StagedHerdr::of(&Pending::default()), StagedHerdr::Installer);
    }

    #[test]
    fn a_staged_bundle_with_a_fingerprint_file_is_a_build() {
        let tmp = TempDir::new("staged-build");
        let pending = mac_staged(&tmp.0, Some(&format!("{FP}\n0.9.5-keitora.0123456789ab\n")));
        assert_eq!(StagedHerdr::of(&pending), StagedHerdr::Build(FP.into()));
        // Read only: still staged, uncommitted, the bundle where it was.
        assert!(pending.is_staged());
        assert_eq!(pending.take_committed(), None);
        assert!(tmp.0.join(".Keitora.app.update").join(HERDR_DIR).exists());
    }

    #[test]
    fn a_staged_bundle_without_one_is_unknown() {
        let tmp = TempDir::new("staged-unknown");
        assert_eq!(
            StagedHerdr::of(&mac_staged(&tmp.0, None)),
            StagedHerdr::Unknown
        );
        // A file that isn't a fingerprint (one line, upper case, not hex) is no better.
        for bad in [
            FP.to_string(),
            format!("{}\n0.9.5", FP.to_uppercase()),
            "not a fingerprint\n0.9.5".to_string(),
            String::new(),
        ] {
            let tmp = TempDir::new("staged-bad");
            assert_eq!(
                StagedHerdr::of(&mac_staged(&tmp.0, Some(&bad))),
                StagedHerdr::Unknown,
                "{bad:?}"
            );
        }
        // A staged path that is gone reads as unknown too.
        let pending = Pending::default();
        pending.stage(InstallCommand::reopen_after_swap(
            &tmp.0.join("Keitora.app"),
            &tmp.0.join("gone.app"),
        ));
        assert_eq!(StagedHerdr::of(&pending), StagedHerdr::Unknown);
    }
}

#[cfg(test)]
mod pick_tests {
    use super::*;

    const RELEASE: Pick = Pick::Release;

    /// The build is the installed Keitora, at the app crate's version, above the last Tauri
    /// release (0.5.2).
    #[test]
    fn the_build_is_the_installed_keitora_above_the_last_tauri_release() {
        use crate::shell::identity::{APP_ID, APP_NAME, VERSION};
        assert_eq!((APP_ID, APP_NAME), ("com.keitora.dispatch", "Keitora"));
        assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
        let v = manifest::parse_version(VERSION).unwrap();
        assert!(v > manifest::parse_version("0.5.2").unwrap(), "{v}");
    }

    #[test]
    fn a_plain_release_run_updates_from_the_channel_and_a_dev_run_does_not() {
        assert_eq!(pick(None, true, true, false), RELEASE);
        assert_eq!(pick(None, true, false, false), Pick::Off);
        // A dry run exercises the path in a development build too.
        assert_eq!(pick(None, true, false, true), RELEASE);
    }

    #[test]
    fn other_runs_keep_the_mock_s_simulation() {
        for release_build in [true, false] {
            assert_eq!(pick(None, false, release_build, false), Pick::Mock);
        }
    }

    #[test]
    fn the_flag_decides_but_release_needs_a_run_that_may_update() {
        assert_eq!(
            pick(Some(UpdaterChoice::Mock), true, true, false),
            Pick::Mock
        );
        assert_eq!(pick(Some(UpdaterChoice::Off), true, true, false), Pick::Off);
        assert_eq!(
            pick(Some(UpdaterChoice::Release), true, false, false),
            RELEASE
        );
        assert_eq!(
            pick(Some(UpdaterChoice::Release), false, true, false),
            Pick::Off
        );
    }
}

#[cfg(test)]
mod schedule_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use futures::future::{self, FutureExt};
    use gpui::TestAppContext;
    use keitora_surfaces::updates::UpdateSnapshot;
    use keitora_surfaces::{BackendFuture, UpdateEventReceiver};

    use super::*;

    /// Counts background checks; everything else answers at once.
    #[derive(Default)]
    struct Counting(AtomicUsize);

    impl Counting {
        fn checks(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }

    impl Updates for Counting {
        fn subscribe_updates(&self) -> UpdateEventReceiver {
            futures::channel::mpsc::unbounded().1
        }
        fn update_status(&self) -> BackendFuture<UpdateSnapshot> {
            future::ready(Ok(UpdateSnapshot {
                status: UpdateStatus::Unchecked,
                phase: UpdatePhase::Idle,
                progress: None,
                current_version: "0.1.0".into(),
            }))
            .boxed()
        }
        fn update_check(&self) -> BackendFuture<UpdateStatus> {
            future::ready(Ok(UpdateStatus::UpToDate)).boxed()
        }
        fn update_download(&self) -> BackendFuture<()> {
            future::ready(Ok(())).boxed()
        }
        fn update_apply(&self) -> BackendFuture<()> {
            future::ready(Ok(())).boxed()
        }
        fn update_check_background(&self) -> BackendFuture<()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            future::ready(Ok(())).boxed()
        }
    }

    #[gpui::test]
    fn background_checks_follow_the_schedule_and_the_setting(cx: &mut TestAppContext) {
        let dir = crate::state_file::tests::TempDir::new("update-schedule");
        let file = dir.0.join("state.json");
        let counting = Arc::new(Counting::default());
        let (updates, state) = (counting.clone(), StateFile::at(&file));
        cx.update(|cx| schedule_checks(updates, state, cx));
        let after = |cx: &mut TestAppContext, d: Duration| {
            cx.executor().advance_clock(d);
            cx.run_until_parked();
        };
        after(cx, FIRST_CHECK_DELAY - Duration::from_secs(1));
        assert_eq!(counting.checks(), 0, "not before the first delay");
        after(cx, Duration::from_secs(1));
        assert_eq!(counting.checks(), 1);
        after(cx, CHECK_INTERVAL);
        assert_eq!(counting.checks(), 2);
        // Turned off: re-read before each check.
        std::fs::write(&file, r#"{"updates.auto_check": false}"#).unwrap();
        after(cx, CHECK_INTERVAL);
        assert_eq!(counting.checks(), 2);
        std::fs::write(&file, r#"{"updates.auto_check": true}"#).unwrap();
        after(cx, CHECK_INTERVAL);
        assert_eq!(counting.checks(), 3);
    }

    #[test]
    fn the_release_updater_holds_and_empties_its_folder() {
        let tmp = crate::state_file::tests::TempDir::new("updates-hold");
        let dir = tmp.0.join("updates");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Keitora_0.0.9_x64-setup.exe"), b"old").unwrap();
        let make = || {
            release_updater(
                &dir,
                Some("http://127.0.0.1:9/latest.json".into()),
                true,
                tmp.0.join("keitora-app.exe"),
                Pending::default(),
            )
        };
        let (updater, held) = make().unwrap();
        assert!(!dir.join("Keitora_0.0.9_x64-setup.exe").exists());
        let seed = futures::executor::block_on(updater.update_status()).unwrap();
        assert_eq!(seed.current_version, crate::shell::identity::VERSION);
        assert_eq!(
            seed.status == UpdateStatus::Unsupported,
            Platform::current().is_none()
        );
        // Another instance gets no updater while this one holds the folder.
        assert!(make().is_err());
        drop(held);
        assert!(make().is_ok());
    }
}
