//! [`ReleaseUpdater`]: the app's [`Updates`] over the release channel.
//!
//! It behaves as the Tauri updater does (its strings too): a check reads the channel's latest
//! release and offers a newer version; a failed check after one was offered keeps offering
//! it; the offer is frozen while a download or an apply is under way; checks run one at a
//! time; a manual check always reports, a background one only when the status changed. A
//! download streams into the updates folder, verified as it arrives, reporting progress at
//! most every 250 ms (and always its end). Applying hands the verified file to the platform's
//! [`Installer`], which prepares the install and returns the command to run once the app has
//! quit; it is staged in the [`Pending`] slot `main` reads. Nothing here quits or installs.
//!
//! The network and the installer run on their own threads; every call returns at once.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use futures::future::{self, FutureExt};
use keitora_surfaces::updates::{
    UpdatePhase, UpdateProgress, UpdateProgressEvent, UpdateSnapshot, UpdateStatus,
    UpdateStatusEvent, NO_UPDATE_AVAILABLE,
};
use keitora_surfaces::{
    BackendError, BackendFuture, Subscribers, UpdateEvent, UpdateEventReceiver, Updates,
};
use semver::Version;

use crate::download::download;
use crate::install::{check_installed_exe, check_release_build, InstallCommand, Pending};
use crate::manifest::{Candidate, Platform};
use crate::transport::Transport;
use crate::verify::UpdateKey;
use crate::{bundle, UpdateError};

/// Progress is reported at most this often (and always at the end).
pub const PROGRESS_THROTTLE: Duration = Duration::from_millis(250);

/// The platform's install step.
pub trait Installer: Send + Sync {
    /// Refuse, before anything downloads, what could never install.
    fn precheck(&self) -> Result<(), UpdateError>;
    /// Prepare the verified update at `file`; return what to start once the app has quit.
    fn stage(&self, file: &Path) -> Result<InstallCommand, UpdateError>;
}

/// Windows: the NSIS installer, run in place of the installed app at `exe`.
pub struct NsisInstaller {
    pub exe: PathBuf,
}

impl Installer for NsisInstaller {
    fn precheck(&self) -> Result<(), UpdateError> {
        check_release_build()?;
        check_installed_exe(&self.exe)
    }

    fn stage(&self, file: &Path) -> Result<InstallCommand, UpdateError> {
        self.precheck()?;
        Ok(InstallCommand::nsis(file))
    }
}

/// macOS: the bundle `exe` runs from is replaced as a whole, then reopened. Applying only
/// extracts and checks the new bundle beside it; the swap runs with the command, after the
/// quit.
pub struct BundleInstaller {
    pub exe: PathBuf,
}

impl BundleInstaller {
    fn bundle(&self) -> Result<PathBuf, UpdateError> {
        let bundle = bundle::bundle_of(&self.exe).ok_or(UpdateError::NotInstalled)?;
        bundle::check_location(&bundle)?;
        Ok(bundle)
    }
}

impl Installer for BundleInstaller {
    fn precheck(&self) -> Result<(), UpdateError> {
        check_release_build()?;
        self.bundle().map(drop)
    }

    fn stage(&self, file: &Path) -> Result<InstallCommand, UpdateError> {
        check_release_build()?;
        let installed = self.bundle()?;
        let staged = bundle::staging_path(&installed);
        // A swap that stopped half way leaves the old bundle here.
        let _ = std::fs::remove_dir_all(&staged);
        bundle::stage(file, &staged, &installed)?;
        Ok(InstallCommand::reopen_after_swap(&installed, &staged))
    }
}

/// A development run's stand-in (`--update-dry-run`): no guards, nothing replaced; the
/// command it returns is the platform's, for the dry-run runner to print.
pub struct DryRunInstaller;

impl Installer for DryRunInstaller {
    fn precheck(&self) -> Result<(), UpdateError> {
        Ok(())
    }

    fn stage(&self, file: &Path) -> Result<InstallCommand, UpdateError> {
        Ok(if cfg!(target_os = "macos") {
            InstallCommand::reopen(file)
        } else {
            InstallCommand::nsis(file)
        })
    }
}

/// What a [`ReleaseUpdater`] reads from, writes to and installs with.
pub struct Config {
    /// The channel's latest release ([`crate::latest::LATEST_RELEASE_URL`]), or an override.
    pub latest_url: String,
    pub transport: Transport,
    /// The running app's version.
    pub current_version: Version,
    /// `None` on a platform the app doesn't ship for: every status is `Unsupported`.
    pub platform: Option<Platform>,
    pub key: UpdateKey,
    /// Where downloads go (emptied at the app's start).
    pub updates_dir: PathBuf,
    pub installer: Arc<dyn Installer>,
    /// Where an applied update's command is staged for `main`.
    pub pending: Pending,
}

/// The release channel's updater.
#[derive(Clone)]
pub struct ReleaseUpdater {
    inner: Arc<Inner>,
}

struct Inner {
    cfg: Config,
    state: Mutex<State>,
    subscribers: Subscribers<UpdateEvent>,
    /// Held for a check's whole run: checks happen one at a time.
    check_gate: Mutex<()>,
}

struct State {
    status: UpdateStatus,
    phase: UpdatePhase,
    progress: Option<UpdateProgress>,
    /// The offered update (with its URL and signature), while one is offered.
    candidate: Option<Candidate>,
    /// The verified download, in `Ready`.
    file: Option<PathBuf>,
    /// Stops the download in flight.
    cancel: Arc<AtomicBool>,
}

impl ReleaseUpdater {
    pub fn new(cfg: Config) -> ReleaseUpdater {
        let status = if cfg.platform.is_some() {
            UpdateStatus::Unchecked
        } else {
            UpdateStatus::Unsupported
        };
        ReleaseUpdater {
            inner: Arc::new(Inner {
                cfg,
                state: Mutex::new(State {
                    status,
                    phase: UpdatePhase::Idle,
                    progress: None,
                    candidate: None,
                    file: None,
                    cancel: Arc::default(),
                }),
                subscribers: Subscribers::default(),
                check_gate: Mutex::default(),
            }),
        }
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn emit(&self, event: UpdateEvent) {
        self.subscribers.emit(&[event]);
    }

    fn emit_progress(&self, st: &State) {
        self.emit(UpdateEvent::Progress(UpdateProgressEvent::of(
            st.phase,
            st.progress,
        )));
    }

    /// Check the channel. A manual check always reports; a background one only a change.
    fn check(&self, manual: bool) -> UpdateStatus {
        let _one_at_a_time = self.check_gate.lock().unwrap_or_else(|p| p.into_inner());
        let fetched = match self.cfg.platform {
            None => Err(UpdateError::Unsupported),
            // The offer is frozen while a download or an apply is under way.
            Some(_) if self.lock().phase != UpdatePhase::Idle => return self.report(None, manual),
            Some(platform) => self.discover(platform),
        };
        self.report(Some(fetched), manual)
    }

    /// The update the channel offers `platform`, if any.
    fn discover(&self, platform: Platform) -> Result<Option<Candidate>, UpdateError> {
        let (transport, url) = (&self.cfg.transport, &self.cfg.latest_url);
        crate::latest::check(transport, url, platform, &self.cfg.current_version)
    }

    /// Record a check's result (none: keep the status) and report it.
    fn report(
        &self,
        fetched: Option<Result<Option<Candidate>, UpdateError>>,
        manual: bool,
    ) -> UpdateStatus {
        let mut st = self.lock();
        let before = st.status.clone();
        if let Some(fetched) = fetched.filter(|_| st.phase == UpdatePhase::Idle) {
            match fetched {
                Ok(Some(c)) => {
                    st.status = UpdateStatus::Available {
                        version: c.version.to_string(),
                        notes: c.notes.clone(),
                        release_url: c.release_url.clone(),
                        published_at: c.pub_date.clone(),
                    };
                    st.candidate = Some(c);
                }
                Ok(None) => {
                    st.status = UpdateStatus::UpToDate;
                    st.candidate = None;
                }
                Err(UpdateError::Unsupported) => {
                    st.status = UpdateStatus::Unsupported;
                    st.candidate = None;
                }
                // A failed check after an offer keeps offering it.
                Err(_) if matches!(st.status, UpdateStatus::Available { .. }) => {}
                Err(e) => {
                    st.status = UpdateStatus::Failed {
                        message: e.to_string(),
                    };
                    st.candidate = None;
                }
            }
        }
        let status = st.status.clone();
        drop(st);
        if manual || status != before {
            self.emit(UpdateEvent::Status(UpdateStatusEvent {
                status: status.clone(),
                manual,
            }));
        }
        status
    }

    /// Start a download: the candidate and its cancel flag, or `None` for the no-op in
    /// `Ready`.
    fn begin_download(&self) -> Result<Option<(Candidate, Arc<AtomicBool>)>, String> {
        let mut st = self.lock();
        match st.phase {
            UpdatePhase::Idle => {}
            UpdatePhase::Downloading => return Err("The update is already downloading.".into()),
            UpdatePhase::Ready => return Ok(None),
            UpdatePhase::Applying => return Err("The update is already being applied.".into()),
        }
        let Some(candidate) = st.candidate.clone() else {
            return Err(NO_UPDATE_AVAILABLE.into());
        };
        self.cfg.installer.precheck().map_err(|e| e.to_string())?;
        st.phase = UpdatePhase::Downloading;
        st.progress = None;
        st.cancel = Arc::default();
        self.emit_progress(&st);
        Ok(Some((candidate, st.cancel.clone())))
    }

    fn run_download(&self, candidate: &Candidate, cancel: &AtomicBool) -> Result<(), String> {
        let mut last: Option<Instant> = None;
        let result = download(
            &self.cfg.transport,
            &self.cfg.key,
            candidate,
            &self.cfg.updates_dir,
            cancel,
            &mut |downloaded, total| {
                let mut st = self.lock();
                st.progress = Some(UpdateProgress { downloaded, total });
                let now = Instant::now();
                if last.is_none_or(|t| now.duration_since(t) >= PROGRESS_THROTTLE) {
                    last = Some(now);
                    self.emit_progress(&st);
                }
            },
        );
        let mut st = self.lock();
        match result {
            Ok(file) => {
                let got = st.progress.map_or(0, |p| p.downloaded);
                let total = st.progress.and_then(|p| p.total);
                st.phase = UpdatePhase::Ready;
                st.progress = Some(UpdateProgress {
                    downloaded: total.unwrap_or(got),
                    total,
                });
                st.file = Some(file);
                self.emit_progress(&st);
                Ok(())
            }
            Err(e) => {
                st.phase = UpdatePhase::Idle;
                st.progress = None;
                self.emit_progress(&st);
                Err(e.to_string())
            }
        }
    }

    /// Start applying: the verified file.
    fn begin_apply(&self) -> Result<PathBuf, String> {
        let mut st = self.lock();
        match st.phase {
            UpdatePhase::Ready => {}
            UpdatePhase::Idle => return Err("The update hasn't been downloaded yet.".into()),
            UpdatePhase::Downloading => return Err("The update is still downloading.".into()),
            UpdatePhase::Applying => return Err("The update is already being applied.".into()),
        }
        let file = st
            .file
            .clone()
            .ok_or("The update hasn't been downloaded yet.")?;
        st.phase = UpdatePhase::Applying;
        self.emit_progress(&st);
        Ok(file)
    }

    fn run_apply(&self, file: &Path) -> Result<(), String> {
        match self.cfg.installer.stage(file) {
            Ok(command) => {
                self.cfg.pending.stage(command);
                Ok(())
            }
            Err(e) => {
                let mut st = self.lock();
                st.phase = UpdatePhase::Ready;
                self.emit_progress(&st);
                Err(e.to_string())
            }
        }
    }
}

/// Run `f` on its own thread; the future resolves with its result.
fn on_thread<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> BackendFuture<T> {
    let (tx, rx) = oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("keitora-updater".into())
        .spawn(move || {
            let _ = tx.send(f());
        });
    async move {
        spawned.map_err(|e| BackendError::Unavailable(e.to_string()))?;
        match rx.await {
            Ok(r) => r.map_err(BackendError::Invalid),
            Err(_) => Err(BackendError::Unavailable("the updater stopped".into())),
        }
    }
    .boxed()
}

impl Updates for ReleaseUpdater {
    fn subscribe_updates(&self) -> UpdateEventReceiver {
        self.inner.subscribers.subscribe()
    }

    fn update_status(&self) -> BackendFuture<UpdateSnapshot> {
        let st = self.inner.lock();
        future::ready(Ok(UpdateSnapshot {
            status: st.status.clone(),
            phase: st.phase,
            progress: st.progress,
            current_version: self.inner.cfg.current_version.to_string(),
        }))
        .boxed()
    }

    fn update_check(&self) -> BackendFuture<UpdateStatus> {
        let inner = self.inner.clone();
        on_thread(move || Ok(inner.check(true)))
    }

    fn update_check_background(&self) -> BackendFuture<()> {
        let inner = self.inner.clone();
        on_thread(move || {
            inner.check(false);
            Ok(())
        })
    }

    fn update_download(&self) -> BackendFuture<()> {
        match self.inner.begin_download() {
            Err(e) => future::ready(Err(BackendError::Invalid(e))).boxed(),
            Ok(None) => future::ready(Ok(())).boxed(),
            Ok(Some((candidate, cancel))) => {
                let inner = self.inner.clone();
                on_thread(move || inner.run_download(&candidate, &cancel))
            }
        }
    }

    fn update_apply(&self) -> BackendFuture<()> {
        match self.inner.begin_apply() {
            Err(e) => future::ready(Err(BackendError::Invalid(e))).boxed(),
            Ok(file) => {
                let inner = self.inner.clone();
                on_thread(move || inner.run_apply(&file))
            }
        }
    }

    fn update_cancel(&self) {
        let st = self.inner.lock();
        if st.phase == UpdatePhase::Downloading {
            st.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn update_abort(&self) {
        let mut st = self.inner.lock();
        if st.phase == UpdatePhase::Applying {
            self.inner.cfg.pending.clear();
            st.phase = UpdatePhase::Ready;
            self.inner.emit_progress(&st);
        }
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use keitora_surfaces::contract::drain;

    use crate::testing::{RecordingRunner, ReleaseRig, Route, LATEST_PATH};

    /// An installer answering as told: each step fails with its error, or passes (staging
    /// the NSIS command).
    #[derive(Default)]
    struct Fake {
        precheck: Option<UpdateError>,
        stage: Option<UpdateError>,
    }

    impl Installer for Fake {
        fn precheck(&self) -> Result<(), UpdateError> {
            self.precheck.clone().map_or(Ok(()), Err)
        }
        fn stage(&self, file: &Path) -> Result<InstallCommand, UpdateError> {
            self.stage
                .clone()
                .map_or_else(|| Ok(InstallCommand::nsis(file)), Err)
        }
    }

    fn rig_with(installer: Fake, platform: Option<Platform>) -> ReleaseRig {
        ReleaseRig::new(Arc::new(installer), platform)
    }

    fn rig() -> ReleaseRig {
        rig_with(Fake::default(), Some(Platform::WindowsX64))
    }

    fn statuses(events: &[UpdateEvent]) -> Vec<(UpdateStatus, bool)> {
        events
            .iter()
            .filter_map(|e| match e {
                UpdateEvent::Status(s) => Some((s.status.clone(), s.manual)),
                UpdateEvent::Progress(_) => None,
            })
            .collect()
    }

    fn phase(r: &ReleaseRig) -> UpdatePhase {
        block_on(r.updater.update_status()).unwrap().phase
    }

    fn version(status: &UpdateStatus) -> Option<&str> {
        match status {
            UpdateStatus::Available { version, .. } => Some(version),
            _ => None,
        }
    }

    #[test]
    fn an_offer_names_the_channel_s_page_and_notes() {
        let r = rig();
        r.server.publish(&r.key, "0.2.0", b"installer");
        let status = block_on(r.updater.update_check()).unwrap();
        assert_eq!(
            status,
            UpdateStatus::Available {
                version: "0.2.0".into(),
                notes: "Keitora 0.2.0.".into(),
                release_url: "https://github.com/rudoi/keitora/releases/tag/v0.2.0".into(),
                published_at: Some("2026-12-01T10:00:00Z".into()),
            }
        );
    }

    #[test]
    fn the_same_version_is_up_to_date() {
        let r = rig();
        r.server.publish(&r.key, "0.1.0", b"installer");
        assert_eq!(
            block_on(r.updater.update_check()),
            Ok(UpdateStatus::UpToDate)
        );
    }

    #[test]
    fn a_failed_check_reports_the_reason_but_keeps_an_offer() {
        let r = rig();
        // The release server fails.
        r.server.route(LATEST_PATH, Route::status(500));
        let status = block_on(r.updater.update_check()).unwrap();
        assert_eq!(
            status,
            UpdateStatus::Failed {
                message: "HTTP 500".into()
            }
        );
        r.server.publish(&r.key, "0.2.0", b"installer");
        block_on(r.updater.update_check()).unwrap();
        r.server.route(LATEST_PATH, Route::status(500));
        let status = block_on(r.updater.update_check()).unwrap();
        assert_eq!(version(&status), Some("0.2.0"), "{status:?}");
    }

    #[test]
    fn background_checks_report_only_a_change() {
        let r = rig();
        r.server.publish(&r.key, "0.2.0", b"installer");
        let mut rx = r.updater.subscribe_updates();
        block_on(r.updater.update_check_background()).unwrap();
        block_on(r.updater.update_check_background()).unwrap();
        let seen = statuses(&drain(&mut rx));
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert_eq!(version(&seen[0].0), Some("0.2.0"));
        assert!(!seen[0].1, "a background report");
        // A manual one always reports.
        block_on(r.updater.update_check()).unwrap();
        assert_eq!(statuses(&drain(&mut rx)).len(), 1);
    }

    #[test]
    fn the_offer_is_frozen_while_installing() {
        let r = rig();
        r.server.publish(&r.key, "0.2.0", b"installer");
        block_on(r.updater.update_check()).unwrap();
        block_on(r.updater.update_download()).unwrap();
        // A newer release appears while one is ready: the check keeps the offer.
        r.server.publish(&r.key, "0.3.0", b"installer 3");
        let status = block_on(r.updater.update_check()).unwrap();
        assert_eq!(version(&status), Some("0.2.0"));
        assert_eq!(
            r.server.hits().iter().filter(|h| *h == LATEST_PATH).count(),
            1
        );
    }

    #[test]
    fn a_platform_without_a_build_is_unsupported_without_asking() {
        let r = rig_with(Fake::default(), None);
        let seed = block_on(r.updater.update_status()).unwrap();
        assert_eq!(seed.status, UpdateStatus::Unsupported);
        assert_eq!(
            block_on(r.updater.update_check()),
            Ok(UpdateStatus::Unsupported)
        );
        assert!(r.server.hits().is_empty());
    }

    #[test]
    fn applying_stages_the_verified_installer_for_after_the_quit() {
        let r = rig();
        r.server.publish(&r.key, "0.2.0", b"installer");
        block_on(r.updater.update_check()).unwrap();
        block_on(r.updater.update_download()).unwrap();
        block_on(r.updater.update_apply()).unwrap();
        assert_eq!(phase(&r), UpdatePhase::Applying);
        let runner = RecordingRunner::default();
        assert!(r.pending.commit());
        r.pending.run_committed(&runner).unwrap();
        let file = r.dir.path().join("updates/Keitora_0.2.0_x64-setup.exe");
        assert_eq!(runner.runs(), [InstallCommand::nsis(&file)]);
        assert_eq!(std::fs::read(&file).unwrap(), b"installer");
    }

    #[test]
    fn no_release_yet_is_up_to_date() {
        let r = rig();
        assert_eq!(
            block_on(r.updater.update_check()),
            Ok(UpdateStatus::UpToDate)
        );
        r.server.publish(&r.key, "0.1.0", b"installer");
        assert_eq!(
            block_on(r.updater.update_check()),
            Ok(UpdateStatus::UpToDate)
        );
    }

    /// A signature made for another file name doesn't pass.
    #[test]
    fn a_signature_for_another_file_fails_the_download() {
        let r = rig();
        r.server.publish(&r.key, "0.2.0", b"installer");
        let path = "/download/v0.2.0/Keitora_0.2.0_x64-setup.exe.sig";
        let other = r
            .key
            .sign(b"installer", "Other_0.2.0_x64-setup.exe", "0.2.0");
        r.server.route(path, Route::ok(other.into_bytes()));
        block_on(r.updater.update_check()).unwrap();
        let e = block_on(r.updater.update_download()).unwrap_err();
        assert!(e.message().contains("signature"), "{e}");
    }

    #[test]
    fn a_tampered_download_fails_and_can_be_retried() {
        let r = rig();
        let url = r.server.publish(&r.key, "0.2.0", b"installer");
        assert!(url.ends_with(LATEST_PATH));
        r.server.route(
            "/download/v0.2.0/Keitora_0.2.0_x64-setup.exe",
            Route::ok(b"tampered!".to_vec()),
        );
        block_on(r.updater.update_check()).unwrap();
        let e = block_on(r.updater.update_download()).unwrap_err();
        assert!(e.message().contains("signature"), "{e}");
        assert_eq!(phase(&r), UpdatePhase::Idle);
        r.server.publish(&r.key, "0.2.0", b"installer");
        block_on(r.updater.update_download()).unwrap();
        assert_eq!(phase(&r), UpdatePhase::Ready);
    }

    #[test]
    fn a_build_that_can_never_install_downloads_nothing() {
        let r = rig_with(
            Fake {
                precheck: Some(UpdateError::DevBuild),
                stage: Some(UpdateError::DevBuild),
            },
            Some(Platform::WindowsX64),
        );
        r.server.publish(&r.key, "0.2.0", b"installer");
        block_on(r.updater.update_check()).unwrap();
        let e = block_on(r.updater.update_download()).unwrap_err();
        assert_eq!(
            e.message(),
            "Updates can't be installed from a development build."
        );
        assert_eq!(phase(&r), UpdatePhase::Idle);
        // The check read the signature; the installer itself was never fetched.
        assert!(!r
            .server
            .hits()
            .iter()
            .any(|h| h.starts_with("/download/") && !h.ends_with(".sig")));
    }

    #[test]
    fn a_failed_apply_returns_to_ready_and_stages_nothing() {
        let r = rig_with(
            Fake {
                stage: Some(UpdateError::NotInstalled),
                ..Fake::default()
            },
            Some(Platform::WindowsX64),
        );
        r.server.publish(&r.key, "0.2.0", b"installer");
        block_on(r.updater.update_check()).unwrap();
        block_on(r.updater.update_download()).unwrap();
        let e = block_on(r.updater.update_apply()).unwrap_err();
        assert!(e.message().contains("installer"), "{e}");
        assert_eq!(phase(&r), UpdatePhase::Ready);
        assert!(!r.pending.is_staged());
    }

    #[test]
    fn cancelling_a_download_leaves_nothing() {
        let r = rig();
        let data = vec![7u8; 2 << 20];
        r.server.publish(&r.key, "0.2.0", &data);
        block_on(r.updater.update_check()).unwrap();
        let mut rx = r.updater.subscribe_updates();
        let download = r.updater.update_download();
        // The download has begun (its first progress); cancel it.
        assert!(matches!(
            block_on(futures::StreamExt::next(&mut rx)),
            Some(UpdateEvent::Progress(UpdateProgressEvent {
                phase: UpdatePhase::Downloading,
                ..
            }))
        ));
        r.updater.update_cancel();
        // It may finish first on a fast machine; either way nothing partial remains.
        match block_on(download) {
            Err(e) => {
                assert_eq!(e.message(), "The download was cancelled.");
                assert_eq!(phase(&r), UpdatePhase::Idle);
                let left = std::fs::read_dir(r.dir.path().join("updates"))
                    .map(|d| d.count())
                    .unwrap_or(0);
                assert_eq!(left, 0);
            }
            Ok(()) => assert_eq!(phase(&r), UpdatePhase::Ready),
        }
    }

    #[test]
    fn an_aborted_apply_unstages_and_can_be_retried() {
        let r = rig();
        r.server.publish(&r.key, "0.2.0", b"installer");
        block_on(r.updater.update_check()).unwrap();
        block_on(r.updater.update_download()).unwrap();
        // Before an apply there is nothing to abort.
        r.updater.update_abort();
        assert_eq!(phase(&r), UpdatePhase::Ready);
        block_on(r.updater.update_apply()).unwrap();
        r.pending.commit();
        r.updater.update_abort();
        assert_eq!(phase(&r), UpdatePhase::Ready);
        assert!(!r.pending.is_staged());
        block_on(r.updater.update_apply()).unwrap();
        assert!(r.pending.is_staged());
    }

    #[test]
    fn cancel_outside_a_download_does_nothing() {
        let r = rig();
        r.updater.update_cancel();
        r.server.publish(&r.key, "0.2.0", b"installer");
        block_on(r.updater.update_check()).unwrap();
        block_on(r.updater.update_download()).unwrap();
        r.updater.update_cancel();
        assert_eq!(phase(&r), UpdatePhase::Ready);
    }

    fn release_subject() -> keitora_surfaces::contract::UpdatesSubject {
        let r = rig();
        let updater = Arc::new(r.updater.clone());
        let (server, key) = (Arc::new(r.server), Arc::new(r.key));
        let (s, k) = (server.clone(), key.clone());
        keitora_surfaces::contract::UpdatesSubject {
            updates: updater,
            keep: Box::new((server, key, r.dir, r.pending)),
            publish_newer: Box::new(move || {
                s.publish(&k, "0.2.0", b"installer");
                "0.2.0".to_string()
            }),
        }
    }

    keitora_surfaces::updates_contract!(release_subject);
}
