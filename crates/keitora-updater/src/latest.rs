//! The release channel, read as the Tauri updater reads it (its `updater/release.rs` and
//! `source.rs`), so the app finds exactly the releases a Tauri Keitora finds:
//!
//! 1. `GET` GitHub's latest release ([`LATEST_RELEASE_URL`]); a 404 (no release yet) is up to
//!    date. Drafts and prereleases are never "latest".
//! 2. The tag (`v1.2.3` or `1.2.3`) is the version; one that isn't newer than the running app is
//!    up to date, decided **before** any asset is looked at.
//! 3. The platform's update is the asset named exactly `Keitora_<v>_x64-setup.exe` (Windows) or
//!    `Keitora.app.tar.gz` (macOS), with `<name>.sig` beside it.
//! 4. The `.sig`'s text is the signature (base64 of the minisign signature), verified while the
//!    update downloads, for that file name and version.

use std::time::Duration;

use semver::Version;
use serde::Deserialize;

use crate::manifest::{Candidate, Platform, NOTES_LIMIT};
use crate::transport::{read_capped, Transport};
use crate::UpdateError;

/// The channel's "latest release" (the Tauri updater's default repo).
pub const LATEST_RELEASE_URL: &str = "https://api.github.com/repos/rudoi/keitora/releases/latest";
/// The published files' prefix (the Tauri release's `Keitora_…`).
pub const ASSET_PREFIX: &str = "Keitora";
/// The largest latest-release answer read.
pub const ANSWER_CAP: u64 = 1 << 20;
/// The overall limit on reading the answer, and a `.sig`.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
/// The release page when the answer names none.
pub const RELEASES_PAGE: &str = "https://github.com/rudoi/keitora/releases/latest";
/// The largest `.sig` read (one is a few hundred bytes).
pub const SIG_CAP: u64 = 64 * 1024;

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

/// A newer release with a signed update for this platform, before its signature is fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub version: Version,
    pub notes: String,
    pub release_url: String,
    pub published_at: Option<String>,
    /// The published file name.
    pub name: String,
    pub asset_url: String,
    pub sig_url: String,
}

/// A release tag (`v1.2.3` or `1.2.3`) as a version: one `v` at most, as the Tauri updater.
pub fn tag_version(tag: &str) -> Option<Version> {
    Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()
}

/// What a latest-release answer means for the running `current` on `platform`, in the Tauri
/// updater's order: `None` when it isn't newer (whatever its assets), else its update.
pub fn assess(
    json: &[u8],
    current: &Version,
    platform: Platform,
) -> Result<Option<Found>, UpdateError> {
    let release: GhRelease = serde_json::from_slice(json)
        .map_err(|_| UpdateError::Unreadable("malformed release".into()))?;
    let version = tag_version(&release.tag_name)
        .ok_or_else(|| UpdateError::Unreadable(format!("bad tag {:?}", release.tag_name)))?;
    if version <= *current {
        return Ok(None);
    }
    let name = platform.asset_name(&version);
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == name)
        .ok_or_else(|| {
            UpdateError::Unreadable(format!("release has no {} installer", platform.label()))
        })?;
    let sig_name = format!("{name}.sig");
    let sig = release
        .assets
        .iter()
        .find(|a| a.name == sig_name)
        .ok_or_else(|| UpdateError::Signature("release is not signed".into()))?;
    Ok(Some(Found {
        notes: truncate_notes(release.body.as_deref().unwrap_or("")),
        release_url: if release.html_url.is_empty() {
            RELEASES_PAGE.to_string()
        } else {
            release.html_url
        },
        published_at: release.published_at,
        asset_url: asset.browser_download_url.clone(),
        sig_url: sig.browser_download_url.clone(),
        name,
        version,
    }))
}

/// `body` cut to [`NOTES_LIMIT`] characters, `…` appended when cut.
pub fn truncate_notes(body: &str) -> String {
    match body.char_indices().nth(NOTES_LIMIT) {
        Some((cut, _)) => format!("{}…", &body[..cut]),
        None => body.to_string(),
    }
}

/// Check the channel at `url`: the update it offers `platform` over `current`, with its
/// signature fetched, or `None`.
pub fn check(
    transport: &Transport,
    url: &str,
    platform: Platform,
    current: &Version,
) -> Result<Option<Candidate>, UpdateError> {
    let resp = match transport.get(url, ANSWER_TIMEOUT) {
        // No release yet.
        Err(UpdateError::Http(404)) => return Ok(None),
        r => r?,
    };
    if resp.content_length.is_some_and(|n| n > ANSWER_CAP) {
        return Err(UpdateError::Unreadable(format!(
            "larger than {ANSWER_CAP} bytes"
        )));
    }
    let Some(found) = assess(&read_capped(resp.body, ANSWER_CAP)?, current, platform)? else {
        return Ok(None);
    };
    let sig = transport.get(&found.sig_url, ANSWER_TIMEOUT)?;
    let sig = String::from_utf8(read_capped(sig.body, SIG_CAP)?)
        .map_err(|_| UpdateError::Signature("the .sig isn't text".into()))?;
    Ok(Some(Candidate {
        version: found.version,
        notes: found.notes,
        pub_date: found.published_at,
        platform,
        url: found.asset_url,
        signature: sig.trim().to_string(),
        name: found.name,
        release_url: found.release_url,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{MockReleaseServer, Route};
    use serde_json::json;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn release(tag: &str, assets: &[&str]) -> Vec<u8> {
        json!({
            "tag_name": tag,
            "body": "notes here",
            "published_at": "2026-11-01T12:00:00Z",
            "html_url": format!("https://example.com/releases/{tag}"),
            "assets": assets.iter().map(|a| json!({
                "name": a,
                "browser_download_url": format!("https://example.com/dl/{a}"),
            })).collect::<Vec<_>>(),
        })
        .to_string()
        .into_bytes()
    }

    fn full(tag: &str, ver: &str) -> Vec<u8> {
        let exe = format!("Keitora_{ver}_x64-setup.exe");
        release(
            tag,
            &[
                &exe,
                &format!("{exe}.sig"),
                "Keitora.app.tar.gz",
                "Keitora.app.tar.gz.sig",
                &format!("Keitora_{ver}_aarch64.dmg"),
            ],
        )
    }

    #[test]
    fn a_newer_release_offers_its_platform_s_signed_asset() {
        let f = assess(&full("v0.6.0", "0.6.0"), &v("0.5.2"), Platform::WindowsX64)
            .unwrap()
            .unwrap();
        assert_eq!(f.version, v("0.6.0"));
        assert_eq!(f.name, "Keitora_0.6.0_x64-setup.exe");
        assert_eq!(
            f.asset_url,
            "https://example.com/dl/Keitora_0.6.0_x64-setup.exe"
        );
        assert_eq!(f.sig_url, format!("{}.sig", f.asset_url));
        assert_eq!(f.notes, "notes here");
        assert_eq!(f.release_url, "https://example.com/releases/v0.6.0");
        assert_eq!(f.published_at.as_deref(), Some("2026-11-01T12:00:00Z"));
        let mac = assess(&full("v0.6.0", "0.6.0"), &v("0.5.2"), Platform::MacArm64)
            .unwrap()
            .unwrap();
        assert_eq!(mac.name, "Keitora.app.tar.gz");
    }

    #[test]
    fn up_to_date_is_decided_before_the_assets() {
        for (tag, cur) in [
            ("v0.5.2", "0.5.2"),
            ("v0.5.2", "0.6.0"),
            ("v0.3.0", "0.6.0"),
        ] {
            assert_eq!(
                assess(&release(tag, &[]), &v(cur), Platform::WindowsX64),
                Ok(None)
            );
        }
        // Numeric, not textual.
        assert!(assess(
            &full("v0.10.0", "0.10.0"),
            &v("0.9.0"),
            Platform::WindowsX64
        )
        .unwrap()
        .is_some());
    }

    #[test]
    fn tags_take_one_v_at_most() {
        assert_eq!(tag_version("v1.2.3"), Some(v("1.2.3")));
        assert_eq!(tag_version("1.2.3"), Some(v("1.2.3")));
        assert_eq!(tag_version("vv1.2.3"), None);
        assert_eq!(tag_version("gpui-v1.2.3"), None);
        assert!(matches!(
            assess(&release("latest", &[]), &v("0.1.0"), Platform::WindowsX64),
            Err(UpdateError::Unreadable(_))
        ));
    }

    #[test]
    fn an_otherwise_named_or_unsigned_release_is_refused() {
        let other = release(
            "v0.6.0",
            &["Other_0.6.0_x64-setup.exe", "Other_0.6.0_x64-setup.exe.sig"],
        );
        assert!(matches!(
            assess(&other, &v("0.5.2"), Platform::WindowsX64),
            Err(UpdateError::Unreadable(m)) if m.contains("Windows x64")
        ));
        let unsigned = release("v0.6.0", &["Keitora_0.6.0_x64-setup.exe"]);
        assert!(matches!(
            assess(&unsigned, &v("0.5.2"), Platform::WindowsX64),
            Err(UpdateError::Signature(_))
        ));
        assert!(matches!(
            assess(b"nope", &v("0.5.2"), Platform::WindowsX64),
            Err(UpdateError::Unreadable(_))
        ));
    }

    #[test]
    fn long_notes_are_cut_on_a_char_boundary() {
        let long = "é".repeat(NOTES_LIMIT + 10);
        let cut = truncate_notes(&long);
        assert_eq!(cut.chars().count(), NOTES_LIMIT + 1);
        assert!(cut.ends_with('…'));
        assert_eq!(truncate_notes("short"), "short");
    }

    /// A latest-release answer whose assets live on `server`.
    fn serve_release(server: &MockReleaseServer, tag: &str, name: &str, sig: &str) {
        let body = json!({
            "tag_name": tag,
            "body": "notes",
            "html_url": "",
            "assets": [
                { "name": name, "browser_download_url": server.url(&format!("/dl/{name}")) },
                { "name": format!("{name}.sig"),
                  "browser_download_url": server.url(&format!("/dl/{name}.sig")) },
            ],
        });
        server.route("/latest", Route::ok(body.to_string().into_bytes()));
        server.route(
            &format!("/dl/{name}.sig"),
            Route::ok(format!("{sig}\n").into_bytes()),
        );
    }

    #[test]
    fn a_check_fetches_the_signature_text() {
        let server = MockReleaseServer::start();
        let name = "Keitora_0.6.0_x64-setup.exe";
        serve_release(&server, "v0.6.0", name, "c2lnbmF0dXJl");
        let c = check(
            &Transport::with_override(),
            &server.url("/latest"),
            Platform::WindowsX64,
            &v("0.5.2"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(c.signature, "c2lnbmF0dXJl");
        assert_eq!(c.name, name);
        assert_eq!(c.url, server.url(&format!("/dl/{name}")));
        assert_eq!(c.release_url, RELEASES_PAGE);
        assert_eq!(c.version, v("0.6.0"));
        // Up to date: the signature isn't even fetched.
        let server = MockReleaseServer::start();
        serve_release(&server, "v0.6.0", name, "c2ln");
        let none = check(
            &Transport::with_override(),
            &server.url("/latest"),
            Platform::WindowsX64,
            &v("0.6.0"),
        );
        assert_eq!(none, Ok(None));
        assert_eq!(server.hits(), ["/latest"]);
    }

    #[test]
    fn no_release_yet_is_up_to_date_and_other_failures_report() {
        let server = MockReleaseServer::start();
        let at = |path: &str| {
            check(
                &Transport::with_override(),
                &server.url(path),
                Platform::WindowsX64,
                &v("0.5.2"),
            )
        };
        assert_eq!(at("/missing"), Ok(None));
        server.route("/broken", Route::status(500));
        assert_eq!(at("/broken"), Err(UpdateError::Http(500)));
        // A missing .sig file is a failure, never an unsigned offer.
        let name = "Keitora_0.6.0_x64-setup.exe";
        serve_release(&server, "v0.6.0", name, "c2ln");
        server.route(&format!("/dl/{name}.sig"), Route::status(404));
        assert_eq!(at("/latest"), Err(UpdateError::Http(404)));
    }

    #[test]
    fn the_answer_is_capped() {
        let server = MockReleaseServer::start();
        server.route("/big", Route::ok(vec![b' '; ANSWER_CAP as usize + 1]));
        let e = check(
            &Transport::with_override(),
            &server.url("/big"),
            Platform::WindowsX64,
            &v("0.5.2"),
        );
        assert!(matches!(e, Err(UpdateError::Unreadable(_))), "{e:?}");
        server.route("/html", Route::ok(b"<html>".to_vec()));
        let e = check(
            &Transport::with_override(),
            &server.url("/html"),
            Platform::WindowsX64,
            &v("0.5.2"),
        );
        assert!(matches!(e, Err(UpdateError::Unreadable(_))), "{e:?}");
    }
}
