// Frozen: do not edit. It stands for what installed Tauri apps (up to 0.5.2) do.
// Copied from `src-tauri/src/updater/release.rs` at commit b7c30832.

use semver::Version;
use serde::Deserialize;

/// Release notes are shown as plain text; `--generate-notes` bodies can be long.
pub const NOTES_LIMIT: usize = 4000;

/// The platforms Keitora publishes in-app updates for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    WindowsX64,
    MacArm64,
}

impl Platform {
    /// The running build's platform, or `None` where no update artifacts are published.
    pub fn current() -> Option<Platform> {
        if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
            Some(Platform::WindowsX64)
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some(Platform::MacArm64)
        } else {
            None
        }
    }

    fn label(self) -> &'static str {
        match self {
            Platform::WindowsX64 => "Windows x64",
            Platform::MacArm64 => "macOS arm64",
        }
    }
}

/// A newer release with a signed installer for this platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub version: Version,
    pub notes: String,
    pub release_url: String,
    pub published_at: Option<String>,
    pub asset_url: String,
    pub sig_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Assessment {
    UpToDate,
    Available(Candidate),
    Failed(String),
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

/// Parse a release tag (`v1.2.3` or `1.2.3`) as a semver version.
pub fn tag_version(tag: &str) -> Option<Version> {
    let raw = tag.strip_prefix('v').unwrap_or(tag);
    Version::parse(raw).ok()
}

/// The updater artifact name the release pipeline publishes for `platform`. The macOS
/// tarball is named after the `.app`, with no version or arch.
pub fn installer_name(platform: Platform, version: &Version) -> String {
    match platform {
        Platform::WindowsX64 => format!("Keitora_{version}_x64-setup.exe"),
        Platform::MacArm64 => "Keitora.app.tar.gz".to_string(),
    }
}

/// Decide what a `/releases/latest` JSON body means for the running build. The version
/// comparison runs before any asset checks, so an old or equal release with a broken asset
/// list is still "up to date".
pub fn assess(json: &str, current: &Version, platform: Platform) -> Assessment {
    let Ok(release) = serde_json::from_str::<GhRelease>(json) else {
        return Assessment::Failed("malformed release".into());
    };
    let Some(version) = tag_version(&release.tag_name) else {
        return Assessment::Failed(format!("bad tag {:?}", release.tag_name));
    };
    if version <= *current {
        return Assessment::UpToDate;
    }
    let name = installer_name(platform, &version);
    let Some(asset) = release.assets.iter().find(|a| a.name == name) else {
        return Assessment::Failed(format!("release has no {} installer", platform.label()));
    };
    let sig_name = format!("{name}.sig");
    let Some(sig) = release.assets.iter().find(|a| a.name == sig_name) else {
        return Assessment::Failed("release is not signed".into());
    };
    Assessment::Available(Candidate {
        version,
        notes: truncate_notes(release.body.as_deref().unwrap_or("")),
        release_url: release.html_url,
        published_at: release.published_at,
        asset_url: asset.browser_download_url.clone(),
        sig_url: sig.browser_download_url.clone(),
    })
}

/// Cut `body` to [`NOTES_LIMIT`] chars on a char boundary, appending `…` when cut.
pub fn truncate_notes(body: &str) -> String {
    match body.char_indices().nth(NOTES_LIMIT) {
        Some((cut, _)) => format!("{}…", &body[..cut]),
        None => body.to_string(),
    }
}

/// The plugin's "dynamic" release manifest for `candidate`, fed to
/// `Updater::restore_update` so the plugin downloads and verifies the asset.
pub fn manifest(candidate: &Candidate, sig_text: &str) -> serde_json::Value {
    let mut m = serde_json::json!({
        "version": candidate.version.to_string(),
        "notes": candidate.notes,
        "url": candidate.asset_url,
        "signature": sig_text.trim(),
    });
    if let Some(date) = &candidate.published_at {
        m["pub_date"] = serde_json::Value::String(date.clone());
    }
    m
}
