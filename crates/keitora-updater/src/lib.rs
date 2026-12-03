//! The app's self-updater, in plain Rust after the Tauri updater's design.
//!
//! - [`manifest`]: the platforms the app ships for, what their files are called, and the update
//!   a check offers this platform.
//! - [`latest`]: the release channel, GitHub's latest `v*` release, read as the Tauri updater
//!   reads it: a newer release offers this platform's signed file.
//! - [`verify`]: minisign verification against the embedded public key, compatible with the
//!   Tauri updater's signatures, binding the signed file name and version to what was announced.
//! - [`transport`]: the only way the updater reaches the network: https to the release hosts
//!   (loopback only through an explicit override), redirects followed and checked hop by hop,
//!   size caps and timeouts.
//! - [`download`]: fetching the update into the updates folder, verified while it streams and
//!   renamed into place only once it verifies.
//! - [`bundle`]: replacing the macOS app bundle as one unit (guarded extraction, the
//!   whole-bundle check, the swap).
//! - [`install`]: staging the install and running it only after the app has quit for it, with
//!   the guards that keep a development build or another program's folder from ever updating.
//! - [`release`]: [`release::ReleaseUpdater`], the app's `Updates` over all of the above.
//!
//! The app is the installed Keitora: it reads the same channel, and the same file names, as the
//! Tauri Keitora it replaces.

pub mod bundle;
pub mod download;
pub mod install;
pub mod latest;
pub mod manifest;
pub mod release;
pub mod transport;
pub mod verify;

#[cfg(any(test, feature = "test-support"))]
pub mod testing;

use std::fmt;

use keitora_surfaces::brand::APP_NAME;

/// Why an update step failed, in the words the update banner shows (the Tauri updater's, where
/// it has one).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    /// The server couldn't be reached (or the connection broke).
    Offline,
    /// The server answered with this status.
    Http(u16),
    /// The answer isn't one: bad JSON, a missing field, a bad version or date, too large, or a
    /// redirect without a target.
    Unreadable(String),
    /// A URL breaks the transport rules (not https, or not a release host).
    Refused(String),
    /// The running platform has no build on the channel.
    Unsupported,
    /// The signature doesn't verify, or signs another file or version.
    Signature(String),
    /// The download was cancelled.
    Cancelled,
    /// Writing the download, or starting the installer, failed.
    Io(String),
    /// A development build never installs.
    DevBuild,
    /// The running app isn't the installed app.
    NotInstalled,
    /// The app runs from a place it can't replace itself in (macOS: a disk image, a translocated
    /// copy, or a folder it can't write).
    Location,
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpdateError::Offline => f.write_str("offline"),
            UpdateError::Http(code) => write!(f, "HTTP {code}"),
            UpdateError::Unreadable(why) => write!(f, "unreadable response ({why})"),
            UpdateError::Refused(why) => write!(f, "refused update address ({why})"),
            UpdateError::Unsupported => f.write_str("Updates aren't available for this platform."),
            UpdateError::Signature(why) => write!(f, "The update's signature is invalid: {why}"),
            UpdateError::Cancelled => f.write_str("The download was cancelled."),
            UpdateError::Io(why) => write!(f, "Couldn't install the update: {why}"),
            UpdateError::DevBuild => {
                f.write_str("Updates can't be installed from a development build.")
            }
            UpdateError::NotInstalled => write!(
                f,
                "This copy of {APP_NAME} wasn't installed by its installer, so it can't update itself.",
            ),
            UpdateError::Location => write!(
                f,
                "Move {APP_NAME} to your Applications folder, then try again.",
            ),
        }
    }
}

impl std::error::Error for UpdateError {}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::brand::names_preview;

    /// No error the update banner shows says "preview".
    #[test]
    fn no_banner_error_says_preview() {
        let shown = [
            UpdateError::NotInstalled.to_string(),
            UpdateError::Location.to_string(),
            install::lock_dir_busy_message(),
        ];
        for s in &shown {
            assert!(!names_preview(s), "{s}");
        }
    }
}
