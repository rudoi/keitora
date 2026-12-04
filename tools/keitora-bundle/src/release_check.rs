//! Checking a release folder (`keitora-bundle check-release`): the files the release workflow
//! publishes on a tag, with the updater's own code. For Windows, `Keitora_<v>_x64-setup.exe` and
//! its `.sig`. For macOS, `Keitora_<v>_aarch64.dmg`, `Keitora.app.tar.gz` and its `.sig`; the
//! archive is also unpacked the way an in-app update unpacks it and must hold the whole app,
//! runnable, with the terminal helper. There is no `latest.json`: the updater, like the Tauri
//! one, reads GitHub's latest release.

use std::path::Path;

use keitora_updater::verify::UpdateKey;

use crate::plan::{publish_name, Host, SIDECAR, SIDECAR_DIR};
use crate::release::check_signature;

/// Which platform's files a check covers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Platforms {
    Windows,
    MacOs,
    #[default]
    All,
}

impl Platforms {
    /// The platform a `--platform` word names: `windows`, `macos` or `all`.
    pub fn parse(word: &str) -> Option<Platforms> {
        match word {
            "windows" => Some(Platforms::Windows),
            "macos" => Some(Platforms::MacOs),
            "all" => Some(Platforms::All),
            _ => None,
        }
    }

    fn windows(self) -> bool {
        self != Platforms::MacOs
    }

    fn mac(self) -> bool {
        self != Platforms::Windows
    }
}

/// Check the release files for `version` in `dir` against `key`, for `platforms` (Windows
/// first). Returns the names checked.
pub fn check_release(
    dir: &Path,
    version: &str,
    key: &UpdateKey,
    platforms: Platforms,
) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    if platforms.windows() {
        names.extend(check_windows(dir, version, key)?);
    }
    if platforms.mac() {
        names.extend(check_mac(dir, version, key)?);
    }
    Ok(names)
}

fn check_windows(dir: &Path, version: &str, key: &UpdateKey) -> Result<Vec<String>, String> {
    let exe = publish_name(Host::Windows, version, "x86_64", Path::new("x-setup.exe"))
        .ok_or("no Windows installer name")?;
    let sig_name = format!("{exe}.sig");
    let sig =
        std::fs::read_to_string(dir.join(&sig_name)).map_err(|e| format!("{sig_name}: {e}"))?;
    check_signature(key, &dir.join(&exe), sig.trim(), &exe, version)?;
    Ok(vec![exe, sig_name])
}

/// The Mac files: present, the archive's signature good for its name and `version`, and the
/// archive unpacked by the updater's own code into a whole, runnable app with the helper.
fn check_mac(dir: &Path, version: &str, key: &UpdateKey) -> Result<Vec<String>, String> {
    let name = |file: &str| {
        publish_name(Host::MacOs, version, "aarch64", Path::new(file))
            .ok_or_else(|| format!("no macOS name for {file}"))
    };
    let dmg = name("x.dmg")?;
    let tarball = name("x.app.tar.gz")?;
    let sig_name = format!("{tarball}.sig");
    for file in [&dmg, &tarball, &sig_name] {
        if !dir.join(file).is_file() {
            return Err(format!("{} has no {file}", dir.display()));
        }
    }
    let sig =
        std::fs::read_to_string(dir.join(&sig_name)).map_err(|e| format!("{sig_name}: {e}"))?;
    check_signature(key, &dir.join(&tarball), sig.trim(), &tarball, version)?;

    // Unpacked as an update unpacks it: the same path and link guards, and the files every
    // app must hold. An empty "installed" folder asks for nothing more than that.
    let scratch = tempfile::tempdir().map_err(|e| format!("a temporary folder: {e}"))?;
    let staged = scratch.path().join("staged");
    let installed = scratch.path().join("installed");
    std::fs::create_dir(&installed).map_err(|e| e.to_string())?;
    keitora_updater::bundle::stage(&dir.join(&tarball), &staged, &installed)
        .map_err(|e| format!("{tarball}: {e}"))?;
    let helper = Path::new("Contents/Resources")
        .join(SIDECAR_DIR)
        .join(SIDECAR);
    if !staged.join(&helper).is_file() {
        return Err(format!(
            "{tarball} has no terminal helper {}",
            helper.display()
        ));
    }
    crate::mac::check_whole(&staged).map_err(|e| format!("{tarball}: {e}"))?;
    Ok(vec![dmg, tarball, sig_name])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::PRODUCT_NAME;
    use crate::release::{check_key, sign_published, throwaway_key, SigningKey};

    const PW: &str = "throwaway";

    fn folder(version: &str, signed_as: &str) -> (tempfile::TempDir, UpdateKey) {
        let (secret, public) = throwaway_key(PW).unwrap();
        let sk = SigningKey::open(&secret, PW).unwrap();
        let key = check_key(Some(&public)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let name = format!("Keitora_{version}_x64-setup.exe");
        std::fs::write(dir.path().join(&name), b"installer").unwrap();
        let sig = sk
            .sign(
                &b"installer"[..],
                PRODUCT_NAME,
                &name,
                signed_as,
                1_700_000_000,
            )
            .unwrap();
        std::fs::write(dir.path().join(format!("{name}.sig")), sig).unwrap();
        (dir, key)
    }

    #[test]
    fn a_release_folder_checks_with_the_updater_s_rules() {
        let (dir, key) = folder("0.6.0", "0.6.0");
        assert_eq!(
            check_release(dir.path(), "0.6.0", &key, Platforms::Windows).unwrap(),
            [
                "Keitora_0.6.0_x64-setup.exe",
                "Keitora_0.6.0_x64-setup.exe.sig"
            ]
        );
        // Signed for another version, or asked for another one: refused.
        let (dir, key) = folder("0.6.0", "0.5.9");
        assert!(check_release(dir.path(), "0.6.0", &key, Platforms::Windows).is_err());
        let (dir, key) = folder("0.6.0", "0.6.0");
        assert!(check_release(dir.path(), "0.6.1", &key, Platforms::Windows).is_err());
        // Another key: refused.
        let (dir, _) = folder("0.6.0", "0.6.0");
        let (_, other) = folder("0.6.0", "0.6.0");
        assert!(check_release(dir.path(), "0.6.0", &other, Platforms::Windows).is_err());
    }

    #[test]
    fn the_bundle_s_own_signatures_pass() {
        let (secret, public) = throwaway_key(PW).unwrap();
        let sk = SigningKey::open(&secret, PW).unwrap();
        let key = check_key(Some(&public)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let name = "Keitora_0.6.0_x64-setup.exe".to_string();
        std::fs::write(dir.path().join(&name), b"x").unwrap();
        sign_published(PRODUCT_NAME, dir.path(), &[name], "0.6.0", &sk, &key, 1).unwrap();
        assert!(check_release(dir.path(), "0.6.0", &key, Platforms::Windows).is_ok());
        // An installer under another name is not the release.
        let dir = tempfile::tempdir().unwrap();
        let name = "Other_0.6.0_x64-setup.exe".to_string();
        std::fs::write(dir.path().join(&name), b"x").unwrap();
        sign_published(PRODUCT_NAME, dir.path(), &[name], "0.6.0", &sk, &key, 1).unwrap();
        assert!(check_release(dir.path(), "0.6.0", &key, Platforms::Windows).is_err());
    }

    #[test]
    fn platform_words_are_the_three_and_all_is_the_default() {
        assert_eq!(Platforms::parse("windows"), Some(Platforms::Windows));
        assert_eq!(Platforms::parse("macos"), Some(Platforms::MacOs));
        assert_eq!(Platforms::parse("all"), Some(Platforms::All));
        assert_eq!(Platforms::parse("linux"), None);
        assert_eq!(Platforms::parse(""), None);
        assert_eq!(Platforms::default(), Platforms::All);
    }

    const HELPER: &str = "Contents/Resources/herdr/keitora-herdr";

    /// The files of a whole app, each with its mode.
    fn whole_app() -> Vec<(&'static str, u32)> {
        vec![
            ("Contents/Info.plist", 0o644),
            ("Contents/MacOS/keitora-app", 0o755),
            ("Contents/MacOS/keitora-cli", 0o755),
            (HELPER, 0o755),
        ]
    }

    /// `Keitora.app.tar.gz` in `dir`, holding `files` under the root `Keitora.app/` (or, for a
    /// name starting with `../`, as given).
    fn tarball(dir: &Path, files: &[(&str, u32)]) {
        let file = std::fs::File::create(dir.join("Keitora.app.tar.gz")).unwrap();
        let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, mode) in files {
            let path = if name.starts_with("../") {
                name.to_string()
            } else {
                format!("Keitora.app/{name}")
            };
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Regular);
            h.set_size(1);
            h.set_mode(*mode);
            // Written raw, so a path that climbs out can be built at all.
            let field = &mut h.as_old_mut().name;
            field.fill(0);
            field[..path.len()].copy_from_slice(path.as_bytes());
            h.set_cksum();
            tar.append(&h, &b"x"[..]).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    /// A release folder of all five files for `version`, the Mac archive holding `files`,
    /// both payloads signed by a throwaway key `as_version`.
    fn mac_folder(
        version: &str,
        as_version: &str,
        files: &[(&str, u32)],
    ) -> (tempfile::TempDir, UpdateKey, SigningKey) {
        let (secret, public) = throwaway_key(PW).unwrap();
        let sk = SigningKey::open(&secret, PW).unwrap();
        let key = check_key(Some(&public)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        tarball(dir.path(), files);
        let exe = format!("Keitora_{version}_x64-setup.exe");
        std::fs::write(dir.path().join(&exe), b"installer").unwrap();
        std::fs::write(
            dir.path().join(format!("Keitora_{version}_aarch64.dmg")),
            b"dmg",
        )
        .unwrap();
        sign_published(
            PRODUCT_NAME,
            dir.path(),
            &[exe, "Keitora.app.tar.gz".to_string()],
            as_version,
            &sk,
            &key,
            1,
        )
        .unwrap();
        (dir, key, sk)
    }

    #[test]
    fn a_whole_mac_release_checks_out_with_all_five_files() {
        let (dir, key, _) = mac_folder("0.6.0", "0.6.0", &whole_app());
        assert_eq!(
            check_release(dir.path(), "0.6.0", &key, Platforms::All).unwrap(),
            [
                "Keitora_0.6.0_x64-setup.exe",
                "Keitora_0.6.0_x64-setup.exe.sig",
                "Keitora_0.6.0_aarch64.dmg",
                "Keitora.app.tar.gz",
                "Keitora.app.tar.gz.sig",
            ]
        );
        assert_eq!(
            check_release(dir.path(), "0.6.0", &key, Platforms::MacOs).unwrap(),
            [
                "Keitora_0.6.0_aarch64.dmg",
                "Keitora.app.tar.gz",
                "Keitora.app.tar.gz.sig",
            ]
        );
    }

    #[test]
    fn a_mac_archive_signed_for_another_version_or_key_is_refused() {
        let (dir, key, _) = mac_folder("0.6.0", "0.5.9", &whole_app());
        assert!(check_release(dir.path(), "0.6.0", &key, Platforms::MacOs).is_err());
        let (dir, _, _) = mac_folder("0.6.0", "0.6.0", &whole_app());
        let (_, other, _) = mac_folder("0.6.0", "0.6.0", &whole_app());
        assert!(check_release(dir.path(), "0.6.0", &other, Platforms::MacOs).is_err());
    }

    #[test]
    fn a_mac_archive_without_the_helper_is_refused_by_name() {
        let files: Vec<_> = whole_app().into_iter().filter(|f| f.0 != HELPER).collect();
        let (dir, key, _) = mac_folder("0.6.0", "0.6.0", &files);
        let e = check_release(dir.path(), "0.6.0", &key, Platforms::MacOs).unwrap_err();
        assert!(e.contains("keitora-herdr"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn a_mac_archive_whose_helper_cannot_run_is_refused() {
        let files: Vec<_> = whole_app()
            .into_iter()
            .map(|(n, m)| (n, if n == HELPER { 0o644 } else { m }))
            .collect();
        let (dir, key, _) = mac_folder("0.6.0", "0.6.0", &files);
        let e = check_release(dir.path(), "0.6.0", &key, Platforms::MacOs).unwrap_err();
        assert!(e.contains("keitora-herdr"), "{e}");
    }

    #[test]
    fn a_mac_archive_with_a_path_that_climbs_out_is_refused() {
        let mut files = whole_app();
        files.push(("../x", 0o644));
        let (dir, key, _) = mac_folder("0.6.0", "0.6.0", &files);
        let e = check_release(dir.path(), "0.6.0", &key, Platforms::MacOs).unwrap_err();
        assert!(e.contains("Keitora.app.tar.gz"), "{e}");
    }

    #[test]
    fn a_mac_release_without_its_dmg_is_refused() {
        let (dir, key, _) = mac_folder("0.6.0", "0.6.0", &whole_app());
        std::fs::remove_file(dir.path().join("Keitora_0.6.0_aarch64.dmg")).unwrap();
        let e = check_release(dir.path(), "0.6.0", &key, Platforms::MacOs).unwrap_err();
        assert!(e.contains("Keitora_0.6.0_aarch64.dmg"), "{e}");
        assert!(check_release(dir.path(), "0.6.0", &key, Platforms::All).is_err());
    }

    #[test]
    fn each_platform_ignores_the_other_s_missing_files() {
        let (dir, key, _) = mac_folder("0.6.0", "0.6.0", &whole_app());
        std::fs::remove_file(dir.path().join("Keitora_0.6.0_aarch64.dmg")).unwrap();
        assert!(check_release(dir.path(), "0.6.0", &key, Platforms::Windows).is_ok());
        let (dir, key, _) = mac_folder("0.6.0", "0.6.0", &whole_app());
        std::fs::remove_file(dir.path().join("Keitora_0.6.0_x64-setup.exe")).unwrap();
        std::fs::remove_file(dir.path().join("Keitora_0.6.0_x64-setup.exe.sig")).unwrap();
        assert!(check_release(dir.path(), "0.6.0", &key, Platforms::MacOs).is_ok());
        assert!(check_release(dir.path(), "0.6.0", &key, Platforms::All).is_err());
    }
}
