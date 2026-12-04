//! Minisign verification, compatible with the Tauri updater's signatures.
//!
//! A manifest's `signature` is the base64 of the whole minisign `.sig` text (prehashed, `ED`),
//! and the public key is the base64 of the whole minisign public key file, as the Tauri app's
//! config holds it. Verification streams the downloaded file, then, only once the signature has
//! verified (the trusted comment is authenticated only then), requires the trusted comment to
//! name the published file and version that were announced:
//! `timestamp:…\tfile:Keitora_0.2.0_x64-setup.exe\tversion:0.2.0`.
//!
//! The key is the one the installed Keitora's updates are signed with (its custody is
//! unchanged). Its one source here is `crates/keitora-updater/updater-key.pub`; installed Tauri
//! apps embed the same key, which the Tauri-updater oracle in `tools/keitora-bundle` holds and
//! checks against this one. Binding the file name keeps a validly signed Keitora installer,
//! which carries a `Keitora_…` name, from passing as the app's.

use base64::Engine;
use minisign_verify::{PublicKey, Signature};

use crate::UpdateError;

/// The updater's public key file, as committed (base64 of the minisign public key file, the
/// form the Tauri updater's config takes; key id `771718CAFE805A4B`).
const PUBLIC_KEY_FILE: &str = include_str!("../updater-key.pub");

/// The updater's public key, without the file's line ending (or a byte-order mark an editor
/// may add, which the release scripts' reader drops too).
pub fn public_key() -> &'static str {
    PUBLIC_KEY_FILE.trim_start_matches('\u{feff}').trim()
}

/// A key updates are verified with.
pub struct UpdateKey(PublicKey);

impl UpdateKey {
    /// The embedded key.
    pub fn embedded() -> UpdateKey {
        UpdateKey::from_tauri_base64(public_key()).expect("the embedded key decodes")
    }

    /// A key in the Tauri config's form: base64 of the minisign public key file.
    pub fn from_tauri_base64(b64: &str) -> Result<UpdateKey, UpdateError> {
        let text = unbase64(b64).map_err(|e| UpdateError::Signature(format!("public key: {e}")))?;
        PublicKey::decode(&text)
            .map(UpdateKey)
            .map_err(|e| UpdateError::Signature(format!("public key: {e}")))
    }
}

/// What the signature must have been made for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expected {
    /// The published file name.
    pub file: String,
    pub version: String,
}

/// The trusted comment a signature must carry for [`verify_with`] to accept it as `file` at
/// `version` (the release signs with exactly this).
pub fn trusted_comment(file: &str, version: &str, unix_time: u64) -> String {
    format!("timestamp:{unix_time}\tfile:{file}\tversion:{version}")
}

/// Verify the bytes `feed` hands to its sink, in order, against a manifest's `signature`, then
/// check its trusted comment signs `expected`. A malformed signature is refused before `feed`
/// runs; an error from `feed` is returned as is.
pub fn verify_with(
    key: &UpdateKey,
    signature_b64: &str,
    expected: &Expected,
    feed: impl FnOnce(&mut dyn FnMut(&[u8])) -> Result<(), UpdateError>,
) -> Result<(), UpdateError> {
    let bad = UpdateError::Signature;
    let text = unbase64(signature_b64).map_err(|e| bad(format!("signature: {e}")))?;
    let sig = Signature::decode(&text).map_err(|e| bad(format!("signature: {e}")))?;
    let mut stream = key.0.verify_stream(&sig).map_err(|e| bad(e.to_string()))?;
    feed(&mut |chunk| stream.update(chunk))?;
    stream.finalize().map_err(|e| bad(e.to_string()))?;
    // Authenticated now: what it was signed for.
    let comment = sig.trusted_comment();
    let field = |name: &str| {
        comment
            .split('\t')
            .find_map(|part| part.strip_prefix(name)?.strip_prefix(':'))
    };
    match field("file") {
        Some(f) if f == expected.file => {}
        Some(f) => return Err(bad(format!("it signs {f:?}, not {:?}", expected.file))),
        None => return Err(bad("it names no file".into())),
    }
    match field("version") {
        Some(v) if v == expected.version => Ok(()),
        Some(v) => Err(bad(format!(
            "it signs version {v}, not {}",
            expected.version
        ))),
        None => Err(bad("it names no version".into())),
    }
}

fn unbase64(b64: &str) -> Result<String, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;
    use crate::testing::TestKey;

    /// Verify `data` (read to the end) against a manifest's `signature`, then check its trusted
    /// comment signs `expected`.
    fn verify(
        key: &UpdateKey,
        signature_b64: &str,
        expected: &Expected,
        mut data: impl Read,
    ) -> Result<(), UpdateError> {
        verify_with(key, signature_b64, expected, |sink| {
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = data
                    .read(&mut buf)
                    .map_err(|e| UpdateError::Io(format!("reading the update: {e}")))?;
                if n == 0 {
                    return Ok(());
                }
                sink(&buf[..n]);
            }
        })
    }

    fn expected() -> Expected {
        Expected {
            file: "Keitora_0.2.0_x64-setup.exe".into(),
            version: "0.2.0".into(),
        }
    }

    #[test]
    fn the_embedded_key_is_the_tauri_updater_s() {
        // It decodes; its id is the Tauri key's.
        let _ = UpdateKey::embedded();
        let text = unbase64(public_key()).unwrap();
        assert!(text.contains("771718CAFE805A4B"), "{text}");
    }

    #[test]
    fn a_signature_for_the_announced_file_and_version_verifies() {
        let k = TestKey::generate();
        let data = b"installer bytes".to_vec();
        let sig = k.sign(&data, "Keitora_0.2.0_x64-setup.exe", "0.2.0");
        verify(&k.update_key(), &sig, &expected(), &data[..]).unwrap();
    }

    #[test]
    fn tampered_bytes_fail() {
        let k = TestKey::generate();
        let sig = k.sign(b"installer bytes", "Keitora_0.2.0_x64-setup.exe", "0.2.0");
        let r = verify(&k.update_key(), &sig, &expected(), &b"installer bytez"[..]);
        assert!(matches!(r, Err(UpdateError::Signature(_))), "{r:?}");
    }

    #[test]
    fn another_key_fails() {
        let (k, other) = (TestKey::generate(), TestKey::generate());
        let data = b"installer bytes";
        let sig = k.sign(data, "Keitora_0.2.0_x64-setup.exe", "0.2.0");
        assert!(verify(&other.update_key(), &sig, &expected(), &data[..]).is_err());
    }

    #[test]
    fn the_signed_file_must_be_the_announced_one() {
        // A validly signed Keitora installer is not the app's.
        let k = TestKey::generate();
        let data = b"installer bytes";
        let sig = k.sign(data, "Keitora_0.5.2_x64-setup.exe", "0.2.0");
        let e = verify(&k.update_key(), &sig, &expected(), &data[..]).unwrap_err();
        assert!(e.to_string().contains("Keitora_0.5.2_x64-setup.exe"), "{e}");
    }

    #[test]
    fn the_signed_version_must_be_the_announced_one() {
        let k = TestKey::generate();
        let data = b"installer bytes";
        let old = k.sign(data, "Keitora_0.2.0_x64-setup.exe", "0.1.0");
        let e = verify(&k.update_key(), &old, &expected(), &data[..]).unwrap_err();
        assert!(e.to_string().contains("version 0.1.0"), "{e}");
    }

    #[test]
    fn a_signature_naming_no_file_or_version_fails() {
        // What cargo-packager writes today: a timestamp and the file, no version.
        let k = TestKey::generate();
        let data = b"installer bytes";
        let no_version = k.sign_comment(data, "timestamp:1\tfile:Keitora_0.2.0_x64-setup.exe");
        let e = verify(&k.update_key(), &no_version, &expected(), &data[..]).unwrap_err();
        assert!(e.to_string().contains("no version"), "{e}");
        let no_file = k.sign_comment(data, "timestamp:1\tversion:0.2.0");
        let e = verify(&k.update_key(), &no_file, &expected(), &data[..]).unwrap_err();
        assert!(e.to_string().contains("no file"), "{e}");
    }

    #[test]
    fn garbage_signatures_and_keys_are_refused() {
        let k = TestKey::generate();
        assert!(verify(&k.update_key(), "!!", &expected(), &b""[..]).is_err());
        assert!(verify(&k.update_key(), "bm90IGEgc2ln", &expected(), &b""[..]).is_err());
        assert!(UpdateKey::from_tauri_base64("bm90IGEga2V5").is_err());
    }
}
