//! Checking a release folder (`keitora-bundle check-release`): the files the release workflow
//! publishes for Windows on a tag, `Keitora_<v>_x64-setup.exe` and its `.sig`, the signature
//! verified with the updater's own code for that file name and version. There is no
//! `latest.json`: the updater, like the Tauri one, reads GitHub's latest release.

use std::path::Path;

use keitora_updater::verify::UpdateKey;

use crate::plan::{publish_name, Host};
use crate::release::check_signature;

/// Check the Windows release files for `version` in `dir` against `key`. Returns the names
/// checked.
pub fn check_release(dir: &Path, version: &str, key: &UpdateKey) -> Result<Vec<String>, String> {
    let exe = publish_name(Host::Windows, version, "x86_64", Path::new("x-setup.exe"))
        .ok_or("no Windows installer name")?;
    let sig_name = format!("{exe}.sig");
    let sig =
        std::fs::read_to_string(dir.join(&sig_name)).map_err(|e| format!("{sig_name}: {e}"))?;
    check_signature(key, &dir.join(&exe), sig.trim(), &exe, version)?;
    Ok(vec![exe, sig_name])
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
            check_release(dir.path(), "0.6.0", &key).unwrap(),
            [
                "Keitora_0.6.0_x64-setup.exe",
                "Keitora_0.6.0_x64-setup.exe.sig"
            ]
        );
        // Signed for another version, or asked for another one: refused.
        let (dir, key) = folder("0.6.0", "0.5.9");
        assert!(check_release(dir.path(), "0.6.0", &key).is_err());
        let (dir, key) = folder("0.6.0", "0.6.0");
        assert!(check_release(dir.path(), "0.6.1", &key).is_err());
        // Another key: refused.
        let (dir, _) = folder("0.6.0", "0.6.0");
        let (_, other) = folder("0.6.0", "0.6.0");
        assert!(check_release(dir.path(), "0.6.0", &other).is_err());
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
        assert!(check_release(dir.path(), "0.6.0", &key).is_ok());
        // An installer under another name is not the release.
        let dir = tempfile::tempdir().unwrap();
        let name = "Other_0.6.0_x64-setup.exe".to_string();
        std::fs::write(dir.path().join(&name), b"x").unwrap();
        sign_published(PRODUCT_NAME, dir.path(), &[name], "0.6.0", &sk, &key, 1).unwrap();
        assert!(check_release(dir.path(), "0.6.0", &key).is_err());
    }
}
