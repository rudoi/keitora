//! Test doubles for building a [`DepsService`](super::DepsService) without a herdr server:
//! a scripted [`DepsHost`], an in-memory [`HerdrConfig`], and an [`Installer`] that serves
//! one macOS release from a fake network.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use super::fakes::{FakeFs, FakeProc};
use super::manifest::fake::{FakeNet, Reply};
use super::manifest::MANIFEST_URL;
use super::service::{DepsHost, HerdrConfig, Installer};

/// A host with no server by default: herdr found, nothing running, a restart ready and
/// answering `Ok`. Counts restarts and integration refreshes.
pub struct FakeDepsHost {
    pub missing: AtomicBool,
    pub running: AtomicBool,
    pub ready: AtomicBool,
    pub live: AtomicUsize,
    pub restarts: AtomicUsize,
    pub refreshes: AtomicUsize,
}

impl Default for FakeDepsHost {
    fn default() -> Self {
        FakeDepsHost {
            missing: AtomicBool::new(false),
            running: AtomicBool::new(false),
            ready: AtomicBool::new(true),
            live: AtomicUsize::new(0),
            restarts: AtomicUsize::new(0),
            refreshes: AtomicUsize::new(0),
        }
    }
}

impl DepsHost for FakeDepsHost {
    fn herdr_missing(&self) -> bool {
        self.missing.load(Ordering::SeqCst)
    }
    fn restart_ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }
    fn server_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }
    fn restart(&self) -> Result<(), String> {
        self.restarts.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn refresh_integration(&self) {
        self.refreshes.fetch_add(1, Ordering::SeqCst);
    }
    fn live_sessions(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }
}

/// The pin in memory; the herdr in use is the pin, else `discovered`.
#[derive(Default)]
pub struct MemHerdrConfig {
    pub pinned: Mutex<Option<PathBuf>>,
    pub discovered: Mutex<Option<PathBuf>>,
}

impl HerdrConfig for MemHerdrConfig {
    fn pinned(&self) -> Option<PathBuf> {
        self.pinned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    fn set_pinned(&self, path: Option<PathBuf>) -> Result<(), String> {
        *self.pinned.lock().unwrap_or_else(|e| e.into_inner()) = path;
        Ok(())
    }
    fn current_exe(&self) -> Option<PathBuf> {
        self.pinned().or_else(|| {
            self.discovered
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        })
    }
}

/// Where the fake release lives.
pub const RELEASE_ASSET_URL: &str =
    "https://github.com/example/herdr/releases/download/v0.9.6/herdr-mac";
/// The fake release's bytes.
pub const RELEASE_ASSET: &[u8] = b"pretend this is herdr 0.9.6";

/// A one-release manifest for `macos-aarch64` whose latest is 0.9.6.
pub fn release_manifest() -> String {
    let sha: String = Sha256::digest(RELEASE_ASSET)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    serde_json::json!({
        "version": "0.9.6",
        "protocol": 22,
        "assets": { "macos-aarch64": RELEASE_ASSET_URL },
        "sha256": { "macos-aarch64": sha },
        "releases": { "0.9.6": {
            "protocol": 22,
            "assets": { "macos-aarch64": RELEASE_ASSET_URL },
            "sha256": { "macos-aarch64": sha }
        } }
    })
    .to_string()
}

/// An installer that downloads [`release_manifest`]'s release (use the `MacosAarch64`
/// platform) and whose every `--version` answers `herdr 0.9.6`. Nothing leaves the
/// process: the network is scripted, and files go under the service's own homes.
pub fn release_installer() -> Installer {
    Installer {
        net: Box::new(
            FakeNet::default()
                .with(MANIFEST_URL, Reply::Body(release_manifest().into_bytes()))
                .with(RELEASE_ASSET_URL, Reply::Body(RELEASE_ASSET.to_vec())),
        ),
        proc_: Box::new(FakeProc::version("herdr 0.9.6\n")),
        fs: Box::new(FakeFs::default()),
    }
}

/// A file at `dir/herdr` for a pin to point at.
pub fn herdr_file(dir: &Path) -> PathBuf {
    let p = dir.join("herdr");
    std::fs::write(&p, b"fake herdr").expect("write a fake herdr");
    p
}
