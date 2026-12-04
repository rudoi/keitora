//! An installed Tauri Keitora updates itself into a GPUI release: the files a bundle
//! publishes, and the signatures it writes, go through the Tauri updater's
//! own code, frozen here as it shipped.
//!
//! - Discovery is the Tauri app's `updater/release.rs`, frozen as the committed fixture
//!   `fixtures/tauri_updater/release.rs` (it is pure: semver and serde only). It reads GitHub's
//!   latest-release answer, picks the asset by name and builds the manifest the plugin downloads.
//!   The pure half of its `updater/source.rs` (the repo it reads and how it classifies a
//!   response) is frozen beside it as `fixtures/tauri_updater/source.rs`.
//! - Verification is `tauri-plugin-updater`'s `verify_signature` and `verify_signed_version`
//!   (2.14.1, `src/updater.rs`), copied line for line onto the same verifier crate
//!   (`minisign-verify`), with `require_signed_version` on: the stricter setting, so a release
//!   that passes here passes either way.
//! - The facts an installed Tauri app embeds (its updater key, identifier, product name, install
//!   mode, exe name and last version) are held as constants.
//!
//! The app's own updater (`keitora_updater::latest`) must reach the same verdict
//! on the same answer, so a GPUI Keitora keeps finding the releases a Tauri one finds.
//!
//! The published files here hold fake contents, so these tests prove the names and the
//! signatures only. That a real update unpacks and starts is the hands-on checklist's
//! "update from v0.5.2" item.

#[allow(dead_code)]
#[path = "fixtures/tauri_updater/release.rs"]
mod tauri_release;

/// The frozen source items are private (`const`s), so they are included here and the ones the
/// tests read are named below.
#[allow(dead_code)]
mod tauri_source {
    include!("fixtures/tauri_updater/source.rs");

    pub const OWNER: &str = DEFAULT_OWNER;
    pub const REPO: &str = DEFAULT_REPO;
}

use std::path::{Path, PathBuf};

use base64::Engine;
use semver::Version;
use serde_json::json;

use keitora_bundle::plan::{self, publish_name, Host, Paths, Signing};
use keitora_bundle::release::{check_key, sign_published, throwaway_key, SigningKey};

const PW: &str = "throwaway";
const REPO_DL: &str = "https://github.com/rudoi/keitora/releases/download";

/// What installed Tauri apps embed, from the last Tauri release's `tauri.conf.json`: the
/// updater key they verify with, their identity, their install mode, their exe and version.
const TAURI_UPDATER_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDc3MTcxOENBRkU4MDVBNEIKUldSTFdvRCt5aGdYZDJkN3ZIVDU2TVR1dW10SjhnTHBBWWRNS1NVQVNWNGcvamNzZk1UdEM1TU4K";
const TAURI_IDENTIFIER: &str = "com.keitora.dispatch";
const TAURI_PRODUCT: &str = "Keitora";
const TAURI_INSTALL_MODE: &str = "currentUser";
/// The exe a Tauri install lays down. The app's own exe takes this name, so a Tauri install's
/// shortcuts, pins and uninstall entry keep pointing at Keitora.
const TAURI_MAIN_BINARY: &str = "keitora-app";
const TAURI_LAST_VERSION: &str = "0.5.2";

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The app crate's version, which a bundle ships at (its `[package]` table's `version`).
fn app_version() -> String {
    let toml = std::fs::read_to_string(repo().join("crates/keitora-app/Cargo.toml")).unwrap();
    toml.lines()
        .skip_while(|l| l.trim() != "[package]")
        .find_map(|l| l.trim().strip_prefix("version = "))
        .map(|v| v.trim_matches('"').to_string())
        .expect("the app crate names its version")
}

/// The plugin's `verify_signature(data, release_signature, pub_key, announced_version,
/// require_signed_version)`.
fn plugin_verify(
    data: &[u8],
    release_signature: &str,
    pub_key: &str,
    announced_version: &str,
    require_signed_version: bool,
) -> Result<(), String> {
    let b64 = |s: &str| -> Result<String, String> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(s)
            .map_err(|e| e.to_string())?;
        String::from_utf8(bytes).map_err(|e| e.to_string())
    };
    let public_key =
        minisign_verify::PublicKey::decode(&b64(pub_key)?).map_err(|e| e.to_string())?;
    let signature =
        minisign_verify::Signature::decode(&b64(release_signature)?).map_err(|e| e.to_string())?;
    public_key
        .verify(data, &signature, true)
        .map_err(|e| e.to_string())?;
    plugin_verify_signed_version(
        signature.trusted_comment(),
        announced_version,
        require_signed_version,
    )
}

/// The plugin's `verify_signed_version` and `signed_version`.
fn plugin_verify_signed_version(
    trusted_comment: &str,
    announced_version: &str,
    require_signed_version: bool,
) -> Result<(), String> {
    let Some(signed_version) = trusted_comment
        .split('\t')
        .find_map(|field| field.strip_prefix("version:"))
    else {
        return if require_signed_version {
            Err("MissingSignedVersion".into())
        } else {
            Ok(())
        };
    };
    let matches = match (
        Version::parse(signed_version.trim_start_matches('v')),
        Version::parse(announced_version.trim_start_matches('v')),
    ) {
        (Ok(signed), Ok(announced)) => signed == announced,
        _ => signed_version == announced_version,
    };
    if matches {
        Ok(())
    } else {
        Err(format!(
            "SignedVersionMismatch {signed_version} != {announced_version}"
        ))
    }
}

/// A published release of `version`, as the bundle leaves it: the Windows
/// installer and the macOS archive under their published names, each signed beside it, and
/// GitHub's latest-release answer listing them (plus the DMG, which is never a payload).
struct Published {
    dir: tempfile::TempDir,
    names: Vec<String>,
    public: String,
    latest_json: String,
}

fn publish(version: &str, signed_as: &str) -> Published {
    let (secret, public) = throwaway_key(PW).unwrap();
    let sk = SigningKey::open(&secret, PW).unwrap();
    let check = check_key(Some(&public)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let built = [
        (
            Host::Windows,
            "x86_64",
            format!("/o/keitora-app_{version}_x64-setup.exe"),
        ),
        (Host::MacOs, "aarch64", "/o/Keitora.app.tar.gz".to_string()),
        (
            Host::MacOs,
            "aarch64",
            format!("/o/Keitora_{version}_aarch64.dmg"),
        ),
    ];
    let mut names: Vec<String> = built
        .iter()
        .map(|(h, arch, f)| publish_name(*h, version, arch, Path::new(f)).unwrap())
        .collect();
    for n in &names {
        std::fs::write(dir.path().join(n), format!("payload of {n}")).unwrap();
    }
    for sig in sign_published(
        plan::PRODUCT_NAME,
        dir.path(),
        &names,
        signed_as,
        &sk,
        &check,
        1_700_000_000,
    )
    .unwrap()
    {
        names.push(sig.file_name().unwrap().to_string_lossy().into_owned());
    }
    let latest_json = json!({
        "tag_name": format!("v{version}"),
        "body": "What changed.",
        "published_at": "2026-12-01T10:00:00Z",
        "html_url": format!("https://github.com/rudoi/keitora/releases/tag/v{version}"),
        "assets": names.iter().map(|n| json!({
            "name": n,
            "browser_download_url": format!("{REPO_DL}/v{version}/{n}"),
        })).collect::<Vec<_>>(),
    })
    .to_string();
    Published {
        dir,
        names,
        public,
        latest_json,
    }
}

impl Published {
    /// The published file a download URL names.
    fn read(&self, url: &str) -> Vec<u8> {
        std::fs::read(self.dir.path().join(url.rsplit('/').next().unwrap())).unwrap()
    }
}

fn v(s: &str) -> Version {
    Version::parse(s).unwrap()
}

/// The whole Tauri path for one platform: discover, build the plugin's manifest, verify.
fn tauri_installs(p: &Published, platform: tauri_release::Platform) -> Result<String, String> {
    tauri_installs_with(p, platform, true)
}

/// [`tauri_installs`] with the plugin's `require_signed_version` as given: the Tauri app's
/// config leaves it off (the plugin's default), so an older CLI's unversioned signature passes.
fn tauri_installs_with(
    p: &Published,
    platform: tauri_release::Platform,
    require_signed_version: bool,
) -> Result<String, String> {
    let current = v("0.5.2");
    let candidate = match tauri_release::assess(&p.latest_json, &current, platform) {
        tauri_release::Assessment::Available(c) => c,
        other => return Err(format!("{other:?}")),
    };
    let sig_text = String::from_utf8(p.read(&candidate.sig_url)).unwrap();
    let manifest = tauri_release::manifest(&candidate, &sig_text);
    let data = p.read(manifest["url"].as_str().unwrap());
    plugin_verify(
        &data,
        manifest["signature"].as_str().unwrap(),
        &p.public,
        manifest["version"].as_str().unwrap(),
        require_signed_version,
    )?;
    Ok(manifest["url"].as_str().unwrap().to_string())
}

#[test]
fn a_tauri_keitora_finds_and_verifies_the_main_identity_release() {
    let p = publish("0.6.0", "0.6.0");
    assert!(p
        .names
        .contains(&"Keitora_0.6.0_x64-setup.exe.sig".to_string()));
    assert_eq!(
        tauri_installs(&p, tauri_release::Platform::WindowsX64).unwrap(),
        format!("{REPO_DL}/v0.6.0/Keitora_0.6.0_x64-setup.exe")
    );
    // The manifest the plugin gets is the release's, with the .sig text as the signature.
    let tauri_release::Assessment::Available(c) = tauri_release::assess(
        &p.latest_json,
        &v("0.5.2"),
        tauri_release::Platform::WindowsX64,
    ) else {
        panic!("not offered")
    };
    let sig_text = String::from_utf8(p.read(&c.sig_url)).unwrap();
    let m = tauri_release::manifest(&c, &sig_text);
    assert_eq!(m["version"], "0.6.0");
    assert_eq!(m["signature"], sig_text.trim());
    assert_eq!(m["pub_date"], "2026-12-01T10:00:00Z");
    // Its untrusted comment names Keitora's release, never the preview's.
    let text = String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(sig_text.trim())
            .unwrap(),
    )
    .unwrap();
    assert!(
        text.starts_with(
            "untrusted comment: signature from the Keitora release
"
        ),
        "{text}"
    );
    assert!(!text.to_ascii_lowercase().contains("preview"), "{text}");
}

#[test]
fn the_tauri_updater_refuses_what_it_must() {
    // Signed for another version: the plugin's signed-version check refuses it.
    let wrong = publish("0.6.0", "0.5.9");
    let e = tauri_installs(&wrong, tauri_release::Platform::WindowsX64).unwrap_err();
    assert!(e.contains("SignedVersionMismatch"), "{e}");
    // Tampered with after signing: the minisign check refuses it.
    let p = publish("0.6.0", "0.6.0");
    std::fs::write(
        p.dir.path().join("Keitora_0.6.0_x64-setup.exe"),
        b"tampered",
    )
    .unwrap();
    assert!(tauri_installs(&p, tauri_release::Platform::WindowsX64).is_err());
    // An installed build at or above the release isn't offered it.
    let p = publish("0.6.0", "0.6.0");
    assert_eq!(
        tauri_release::assess(
            &p.latest_json,
            &v("0.6.0"),
            tauri_release::Platform::WindowsX64
        ),
        tauri_release::Assessment::UpToDate
    );
}

/// The GPUI app on the main channel reads the same answer to the same release, so after the
/// cutover it keeps finding what a Tauri Keitora would.
#[test]
fn the_main_channel_updater_agrees_with_the_tauri_updater() {
    use keitora_updater::latest;
    use keitora_updater::manifest::Platform;
    let p = publish("0.6.0", "0.6.0");
    for (ours, theirs) in [
        (Platform::WindowsX64, tauri_release::Platform::WindowsX64),
        (Platform::MacArm64, tauri_release::Platform::MacArm64),
    ] {
        for current in ["0.5.2", "0.6.0", "0.7.0"] {
            let gpui = latest::assess(p.latest_json.as_bytes(), &v(current), ours).unwrap();
            let tauri = tauri_release::assess(&p.latest_json, &v(current), theirs);
            match (gpui, tauri) {
                (None, tauri_release::Assessment::UpToDate) => {}
                (Some(f), tauri_release::Assessment::Available(c)) => {
                    assert_eq!(f.version, c.version);
                    assert_eq!(f.asset_url, c.asset_url);
                    assert_eq!(f.sig_url, c.sig_url);
                    assert_eq!(f.notes, c.notes);
                    assert_eq!(f.release_url, c.release_url);
                }
                (g, t) => panic!("{current}: GPUI {g:?}, Tauri {t:?}"),
            }
        }
    }
}

/// The file names the release workflow's publish job uploads (its `files=(…)` globs, folder
/// dropped), resolved against `names`: each glob must match exactly one.
fn release_job_files(names: &[String]) -> Vec<String> {
    let yml = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/release.yml"),
    )
    .unwrap()
    .replace("\r\n", "\n");
    let publish = &yml[yml.find("\n  publish:\n").expect("a publish job")..];
    let list = &publish[publish.find("files=(").unwrap() + "files=(".len()..];
    let list = &list[..list.find(')').unwrap()];
    let matches = |glob: &str, name: &str| match glob.split_once('*') {
        Some((head, tail)) => {
            name.len() >= head.len() + tail.len() && name.starts_with(head) && name.ends_with(tail)
        }
        None => glob == name,
    };
    list.split_whitespace()
        .map(|g| g.rsplit('/').next().unwrap())
        .map(|glob| {
            let hits: Vec<&String> = names.iter().filter(|n| matches(glob, n)).collect();
            assert_eq!(hits.len(), 1, "{glob} matches {hits:?}");
            hits[0].clone()
        })
        .collect()
}

/// `p` as GitHub lists it with only the files `keep` names uploaded.
fn listing(p: Published, version: &str, keep: &[String]) -> Published {
    let latest_json = json!({
        "tag_name": format!("v{version}"),
        "body": "What changed.",
        "published_at": "2026-12-01T10:00:00Z",
        "html_url": format!("https://github.com/rudoi/keitora/releases/tag/v{version}"),
        "assets": keep.iter().map(|n| json!({
            "name": n,
            "browser_download_url": format!("{REPO_DL}/v{version}/{n}"),
        })).collect::<Vec<_>>(),
    })
    .to_string();
    Published {
        names: keep.to_vec(),
        latest_json,
        ..p
    }
}

/// The release as the release workflow makes it: the five files its publish job uploads, from
/// the bundle's own signatures. An installed Tauri copy on Windows and on a Mac each finds and
/// verifies its update on that latest release, and so does the app's own main channel.
#[test]
fn the_release_job_s_mixed_release_serves_both_platforms() {
    let version = "0.6.0";
    let p = publish(version, version);
    let mut all = p.names.clone();
    all.sort();

    // What the publish job uploads, as GitHub then lists it: exactly the five files.
    let uploaded = release_job_files(&p.names);
    assert_eq!(uploaded.len(), 5);
    let mut sorted = uploaded.clone();
    sorted.sort();
    assert_eq!(sorted, all);
    let p = listing(p, version, &uploaded);

    let exe = format!("Keitora_{version}_x64-setup.exe");
    assert_eq!(
        tauri_installs(&p, tauri_release::Platform::WindowsX64).unwrap(),
        format!("{REPO_DL}/v{version}/{exe}")
    );
    assert_eq!(
        tauri_installs(&p, tauri_release::Platform::MacArm64).unwrap(),
        format!("{REPO_DL}/v{version}/Keitora.app.tar.gz")
    );
    for (platform, name) in [
        (
            keitora_updater::manifest::Platform::WindowsX64,
            exe.as_str(),
        ),
        (
            keitora_updater::manifest::Platform::MacArm64,
            "Keitora.app.tar.gz",
        ),
    ] {
        let gpui = keitora_updater::latest::assess(p.latest_json.as_bytes(), &v("0.5.2"), platform)
            .unwrap()
            .unwrap();
        assert_eq!(gpui.name, name);
    }
}

/// Why publishing needs both platforms: a release with only the Windows files leaves an
/// installed Mac copy with an update error, not "up to date".
#[test]
fn a_windows_only_release_is_refused_for_mac_users_not_called_up_to_date() {
    let version = "0.6.0";
    let p = publish(version, version);
    let windows: Vec<String> = p
        .names
        .iter()
        .filter(|n| n.contains("x64-setup.exe"))
        .cloned()
        .collect();
    assert_eq!(windows.len(), 2);
    let p = listing(p, version, &windows);
    assert!(tauri_installs(&p, tauri_release::Platform::WindowsX64).is_ok());
    let e = tauri_installs(&p, tauri_release::Platform::MacArm64).unwrap_err();
    assert!(e.contains("release has no macOS arm64 installer"), "{e}");
}

/// Installed Tauri apps verify with the key they embed, so the key releases are checked with
/// must stay it; the app installs where they are installed, under their name, as a newer
/// version: the app crate's, above the last Tauri release.
#[test]
fn the_tauri_apps_embedded_facts_are_the_facts_releases_are_checked_with() {
    assert_eq!(TAURI_UPDATER_PUBKEY, keitora_updater::verify::public_key());
    assert_eq!(plan::IDENTIFIER, TAURI_IDENTIFIER);
    assert_eq!(plan::PRODUCT_NAME, TAURI_PRODUCT);
    let paths = Paths {
        repo: repo(),
        target: repo().join("target"),
    };
    let config = plan::config(
        Host::Windows,
        &app_version(),
        &paths,
        &Signing::default(),
        None,
    );
    // The installer lays down the exe a Tauri install already has, over it.
    assert_eq!(
        format!("{}.exe", plan::BINARY),
        format!("{TAURI_MAIN_BINARY}.exe")
    );
    let main = config
        .binaries
        .iter()
        .find(|b| b.main)
        .expect("a bundle names its main binary");
    assert_eq!(main.path, Path::new(TAURI_MAIN_BINARY));
    let nsis = config.nsis.expect("a Windows bundle has an installer");
    assert_eq!(
        serde_json::to_value(nsis.install_mode).unwrap(),
        TAURI_INSTALL_MODE
    );
    assert!(v(&app_version()) > v(TAURI_LAST_VERSION));
}

/// Installed Tauri apps read releases from the repo the main channel reads, and back off on
/// GitHub's rate limit.
#[test]
fn a_tauri_app_reads_releases_from_this_repo() {
    let (owner, repo) = tauri_source::parse_repo("rudoi/keitora").unwrap();
    assert_eq!(
        (owner.as_str(), repo.as_str()),
        (tauri_source::OWNER, tauri_source::REPO)
    );
    assert_eq!(
        keitora_updater::latest::LATEST_RELEASE_URL,
        format!(
            "https://api.github.com/repos/{}/{}/releases/latest",
            tauri_source::OWNER,
            tauri_source::REPO
        )
    );
    assert_eq!(tauri_source::parse_repo("rudoi"), None);
    assert_eq!(tauri_source::parse_repo("a/b/c"), None);
    assert_eq!(
        tauri_source::classify(429, None),
        Err(tauri_source::SourceError::RateLimited)
    );
    assert_eq!(
        tauri_source::classify(403, Some("0")),
        Err(tauri_source::SourceError::RateLimited)
    );
    assert_eq!(
        tauri_source::classify(403, Some("12")),
        Err(tauri_source::SourceError::Http(403))
    );
    assert_eq!(tauri_source::classify(200, None), Ok(()));
}
