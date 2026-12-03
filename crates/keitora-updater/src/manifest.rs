//! What an update is: the platforms the app ships for, the version format and the update a
//! check offers this platform ([`Candidate`]), found on the release channel by
//! [`crate::latest`].

use semver::Version;

use crate::UpdateError;

/// Release notes longer than this many characters are cut, with `…` appended (Tauri's limit).
pub const NOTES_LIMIT: usize = 4000;

/// A platform the app ships for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    /// The NSIS installer.
    WindowsX64,
    /// The app bundle archive (Apple silicon).
    MacArm64,
}

impl Platform {
    /// The platform this build runs on, when the app ships for it.
    pub fn current() -> Option<Platform> {
        if cfg!(all(windows, target_arch = "x86_64")) {
            Some(Platform::WindowsX64)
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some(Platform::MacArm64)
        } else {
            None
        }
    }

    /// The published file name of the update for `version`, after the Tauri release's
    /// pattern: `Keitora_<v>_x64-setup.exe`, or `Keitora.app.tar.gz` (no version or arch).
    pub fn asset_name(self, version: &Version) -> String {
        let prefix = crate::latest::ASSET_PREFIX;
        match self {
            Platform::WindowsX64 => format!("{prefix}_{version}_x64-setup.exe"),
            Platform::MacArm64 => format!("{prefix}.app.tar.gz"),
        }
    }

    /// How the Tauri updater's messages name it.
    pub fn label(self) -> &'static str {
        match self {
            Platform::WindowsX64 => "Windows x64",
            Platform::MacArm64 => "macOS arm64",
        }
    }
}

/// An update this platform can take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub version: Version,
    /// Cut at [`NOTES_LIMIT`] characters (then `…`).
    pub notes: String,
    pub pub_date: Option<String>,
    pub platform: Platform,
    pub url: String,
    pub signature: String,
    /// The published file name: what the signature must name, and the download's name.
    pub name: String,
    /// The release's page (the banner's "release notes" link).
    pub release_url: String,
}

/// A version as tags write it: semver, with or without a leading `v`.
pub fn parse_version(v: &str) -> Result<Version, UpdateError> {
    let bare = v.strip_prefix('v').unwrap_or(v);
    Version::parse(bare).map_err(|e| UpdateError::Unreadable(format!("version {v:?}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn asset_names_are_the_tauri_release_s() {
        assert_eq!(
            Platform::WindowsX64.asset_name(&v("0.6.0")),
            "Keitora_0.6.0_x64-setup.exe"
        );
        assert_eq!(
            Platform::MacArm64.asset_name(&v("0.6.0")),
            "Keitora.app.tar.gz"
        );
    }

    #[test]
    fn versions_take_an_optional_v() {
        assert_eq!(parse_version("v0.6.0").unwrap(), v("0.6.0"));
        assert_eq!(parse_version("0.6.0").unwrap(), v("0.6.0"));
        assert!(matches!(
            parse_version("two"),
            Err(UpdateError::Unreadable(_))
        ));
    }
}
