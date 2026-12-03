//! The release's updater files: signing the **published** payloads the way the app's
//! updater accepts them, checking those signatures, and the throwaway keys a dry run signs with.
//!
//! The updater (`keitora_updater`) verifies each payload against the app's embedded
//! minisign key **and** requires the signature's trusted comment to name the published file and
//! the version: `timestamp:<unix>\tfile:<published name>\tversion:<v>`. cargo-packager's own
//! signatures name the file it built and no version, so the bundle signs the published copies
//! itself, with the same key (the Tauri channel's, ADR 0002: base64 of the minisign secret-key
//! file, password-protected).
//!
//! Keys are only ever held in memory here; nothing prints them.

use std::io::Read;
use std::path::{Path, PathBuf};

use base64::Engine;
use keitora_updater::verify::{verify_with, Expected, UpdateKey};

/// Whether a published file is an updater payload (what the updater downloads and verifies).
pub fn is_updater_payload(name: &str) -> bool {
    name.ends_with("-setup.exe") || name.ends_with(".app.tar.gz")
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

/// A signing key opened from the Tauri form (base64 of the minisign secret-key file).
pub struct SigningKey(minisign::SecretKey);

impl SigningKey {
    /// Open `key_b64` with `password`. The password is always passed, even empty: without one
    /// minisign would ask for it on the terminal.
    pub fn open(key_b64: &str, password: &str) -> Result<SigningKey, String> {
        let text = b64()
            .decode(key_b64.trim())
            .map_err(|e| format!("the updater key isn't base64: {e}"))?;
        let text = String::from_utf8(text).map_err(|e| format!("the updater key: {e}"))?;
        let sbox = minisign::SecretKeyBox::from_string(&text)
            .map_err(|e| format!("the updater key: {e}"))?;
        sbox.into_secret_key(Some(password.to_string()))
            .map(SigningKey)
            .map_err(|e| format!("the updater key (or its password): {e}"))
    }

    /// The manifest `signature` for `data`, published as `file` of `product` at `version`:
    /// base64 of the whole minisign signature.
    pub fn sign(
        &self,
        data: impl Read,
        product: &str,
        file: &str,
        version: &str,
        unix_time: u64,
    ) -> Result<String, String> {
        let comment = keitora_updater::verify::trusted_comment(file, version, unix_time);
        let sig = minisign::sign(
            None,
            &self.0,
            data,
            Some(&comment),
            Some(&format!("signature from the {product} release")),
        )
        .map_err(|e| format!("sign {file}: {e}"))?;
        Ok(b64().encode(sig.to_string()))
    }
}

/// A throwaway key pair in the Tauri form (secret, public), protected by `password`: for a dry
/// run, never for a release.
pub fn throwaway_key(password: &str) -> Result<(String, String), String> {
    let kp = minisign::KeyPair::generate_encrypted_keypair(Some(password.to_string()))
        .map_err(|e| format!("generate a key: {e}"))?;
    let secret = kp.sk.to_box(None).map_err(|e| e.to_string())?.to_string();
    let public = kp.pk.to_box().map_err(|e| e.to_string())?.to_string();
    Ok((b64().encode(secret), b64().encode(public)))
}

/// The key a release is checked against: the app's own embedded one, or (a dry run only) the
/// public key given.
pub fn check_key(pubkey_b64: Option<&str>) -> Result<UpdateKey, String> {
    match pubkey_b64 {
        None => Ok(UpdateKey::embedded()),
        Some(k) => UpdateKey::from_tauri_base64(k).map_err(|e| e.to_string()),
    }
}

/// Check `file`'s signature (base64 text) against `key`, for `published` at `version`.
pub fn check_signature(
    key: &UpdateKey,
    file: &Path,
    signature_b64: &str,
    published: &str,
    version: &str,
) -> Result<(), String> {
    let expected = Expected {
        file: published.to_string(),
        version: version.to_string(),
    };
    let mut f = std::fs::File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
    verify_with(key, signature_b64, &expected, |sink| {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = f
                .read(&mut buf)
                .map_err(|e| keitora_updater::UpdateError::Io(e.to_string()))?;
            if n == 0 {
                return Ok(());
            }
            sink(&buf[..n]);
        }
    })
    .map_err(|e| format!("{published}: {e}"))
}

/// Sign every updater payload in `dir` (the published set of `product` at `version`), writing
/// `<name>.sig` beside it, then check each against `check`. Returns the `.sig` files written.
pub fn sign_published(
    product: &str,
    dir: &Path,
    names: &[String],
    version: &str,
    key: &SigningKey,
    check: &UpdateKey,
    unix_time: u64,
) -> Result<Vec<PathBuf>, String> {
    let mut written = Vec::new();
    for name in names.iter().filter(|n| is_updater_payload(n)) {
        let path = dir.join(name);
        let file = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let sig = key.sign(file, product, name, version, unix_time)?;
        check_signature(check, &path, &sig, name, version)?;
        let sig_path = dir.join(format!("{name}.sig"));
        std::fs::write(&sig_path, &sig).map_err(|e| format!("{}: {e}", sig_path.display()))?;
        written.push(sig_path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PW: &str = "throwaway";

    fn key() -> (SigningKey, UpdateKey) {
        let (secret, public) = throwaway_key(PW).unwrap();
        (
            SigningKey::open(&secret, PW).unwrap(),
            check_key(Some(&public)).unwrap(),
        )
    }

    #[test]
    fn a_throwaway_key_opens_only_with_its_password() {
        let (secret, _) = throwaway_key(PW).unwrap();
        assert!(SigningKey::open(&secret, PW).is_ok());
        assert!(SigningKey::open(&secret, "wrong").is_err());
        assert!(SigningKey::open("not base64!", PW).is_err());
    }

    #[test]
    fn published_payloads_get_one_signature_each_naming_file_and_version() {
        let (sk, pk) = key();
        let dir = tempfile::tempdir().unwrap();
        let names: Vec<String> = [
            "Keitora_0.2.0_x64-setup.exe",
            "Keitora.app.tar.gz",
            "Keitora_0.2.0_aarch64.dmg",
            "bundle-summary.json",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        for n in &names {
            std::fs::write(dir.path().join(n), n.as_bytes()).unwrap();
        }
        let sigs = sign_published(
            "Keitora",
            dir.path(),
            &names,
            "0.2.0",
            &sk,
            &pk,
            1_700_000_000,
        )
        .unwrap();
        let mut sig_names: Vec<String> = sigs
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        sig_names.sort();
        assert_eq!(
            sig_names,
            ["Keitora.app.tar.gz.sig", "Keitora_0.2.0_x64-setup.exe.sig"]
        );
        // The updater accepts it for that file and version only.
        let name = "Keitora_0.2.0_x64-setup.exe";
        let sig = std::fs::read_to_string(dir.path().join(format!("{name}.sig"))).unwrap();
        let path = dir.path().join(name);
        check_signature(&pk, &path, &sig, name, "0.2.0").unwrap();
        assert!(check_signature(&pk, &path, &sig, name, "0.2.1").is_err());
        assert!(check_signature(&pk, &path, &sig, "Keitora_0.2.1_x64-setup.exe", "0.2.0").is_err());
        let text = String::from_utf8(b64().decode(sig).unwrap()).unwrap();
        assert!(
            text.contains("file:Keitora_0.2.0_x64-setup.exe\tversion:0.2.0"),
            "{text}"
        );
    }

    #[test]
    fn signing_checks_against_the_given_key() {
        let (sk, _) = key();
        let (_, other) = key();
        let dir = tempfile::tempdir().unwrap();
        let name = "Keitora_0.2.0_x64-setup.exe".to_string();
        std::fs::write(dir.path().join(&name), b"x").unwrap();
        let e =
            sign_published("Keitora", dir.path(), &[name], "0.2.0", &sk, &other, 1).unwrap_err();
        assert!(e.contains("signature"), "{e}");
    }

    #[test]
    fn the_embedded_key_is_the_default_check() {
        assert!(check_key(None).is_ok());
        assert!(check_key(Some("bm90IGEga2V5")).is_err());
    }

    #[test]
    fn only_installers_and_app_archives_are_payloads() {
        assert!(is_updater_payload("Keitora_0.2.0_x64-setup.exe"));
        assert!(is_updater_payload("Keitora.app.tar.gz"));
        assert!(!is_updater_payload("Keitora_0.2.0_aarch64.dmg"));
        assert!(!is_updater_payload("bundle-summary.json"));
    }
}
