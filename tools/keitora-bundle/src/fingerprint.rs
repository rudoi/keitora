//! The keitora-herdr build fingerprint: one SHA-256 that names the build a sidecar holds, so an
//! install can tell whether the server it would replace is already this build.
//!
//! It is computed from the sidecar's `build-info.json` (written by
//! `scripts/herdr-fork-build.py`), whose file hashes are taken before this tool signs anything.
//! That is enough: only `keitora-herdr.exe` is re-signed by the bundle, and the ConPTY files
//! (`conpty.dll`, `OpenConsole.exe`) are Microsoft-signed, hash-pinned and never re-signed, so their
//! pre-signing hashes are exactly what ships. Hashing the signed bytes instead would make two
//! bundles of the same build differ, since a timestamped signature changes on every bundle.
//!
//! Whether the bundle Authenticode-signs `keitora-herdr.exe` is part of the fingerprint
//! instead: an unsigned bundle and a signed one of the same build ship different bytes, so an
//! install of one over the other must replace `herdr\`, not keep it as the same build.
//!
//! The fingerprint ships as `herdr/build-fingerprint` in the staged sidecar: the fingerprint and
//! the build's version on two lines.

use std::collections::BTreeMap;
use std::path::Path;

use sha2::Digest;

/// The fingerprint file, inside the sidecar's `herdr/` folder.
pub const FILE: &str = "build-fingerprint";

/// The canonical text's first line: its format version. Changing the text bumps it.
const HEADER: &str = "keitora-herdr-build 2";

/// What the fingerprint is made of, read from `build-info.json`. `build_id`, `commit` and `zig`
/// are left out: `version` already carries the build id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfo {
    pub version: String,
    pub protocol: u64,
    /// `/`-separated paths relative to the sidecar root (all under `herdr/`), to their lowercase
    /// hex SHA-256.
    pub files: BTreeMap<String, String>,
}

/// Whether `s` is a lowercase hex SHA-256.
pub(crate) fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `path` is a file of the sidecar's `herdr/` folder, written as `build-info.json`
/// writes it: `herdr/…`, `/`-separated, with no empty, `.` or `..` part.
fn is_herdr_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("herdr/") else {
        return false;
    };
    !path.contains('\\')
        && !path.contains("..")
        && !path.chars().any(char::is_control)
        && rest.split('/').all(|part| !part.is_empty() && part != ".")
}

/// Read `build-info.json`. Refused: a missing or empty `files`; a path not under `herdr/`, or
/// with a `\` or `..`; a hash that isn't 64 lowercase hex; a `protocol` that isn't a
/// non-negative integer; an empty `version`, or one with a control character (it is a line of
/// the fingerprint file).
pub fn parse_build_info(json: &str) -> Result<BuildInfo, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("build-info.json: {e}"))?;
    let version = v
        .get("version")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("build-info.json has no version")?;
    if version.chars().any(char::is_control) {
        return Err(format!(
            "build-info.json's version {version:?} is not one line"
        ));
    }
    let protocol = v
        .get("protocol")
        .and_then(serde_json::Value::as_u64)
        .ok_or("build-info.json's protocol is not a whole number")?;
    let listed = v
        .get("files")
        .and_then(serde_json::Value::as_object)
        .filter(|f| !f.is_empty())
        .ok_or("build-info.json lists no files")?;
    let mut files = BTreeMap::new();
    for (path, hash) in listed {
        if !is_herdr_path(path) {
            return Err(format!(
                "build-info.json lists {path:?}, which is not a file under herdr/"
            ));
        }
        let hash = hash
            .as_str()
            .filter(|h| is_sha256_hex(h))
            .ok_or_else(|| format!("build-info.json's hash of {path} is not a SHA-256"))?;
        files.insert(path.clone(), hash.to_string());
    }
    Ok(BuildInfo {
        version: version.to_string(),
        protocol,
        files,
    })
}

/// The text the fingerprint hashes: the header, `version`, `protocol`, `signed` (whether the
/// bundle Authenticode-signs `keitora-herdr.exe`: `true` or `false`) and one `file` line per
/// file in path order, each line ending in `\n`.
pub fn canonical_text(info: &BuildInfo, signed: bool) -> String {
    let mut text = format!(
        "{HEADER}\nversion {}\nprotocol {}\nsigned {signed}\n",
        info.version, info.protocol
    );
    for (path, hash) in &info.files {
        text.push_str(&format!("file {path} {hash}\n"));
    }
    text
}

/// The fingerprint: the lowercase hex SHA-256 of [`canonical_text`].
pub fn fingerprint(info: &BuildInfo, signed: bool) -> String {
    sha2::Sha256::digest(canonical_text(info, signed).as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The fingerprint file's text: the fingerprint, then the version, with no trailing newline.
pub fn file_text(info: &BuildInfo, signed: bool) -> String {
    format!("{}\n{}", fingerprint(info, signed), info.version)
}

/// Write `<staged_sidecar>/herdr/build-fingerprint` for a bundle that signs its
/// `keitora-herdr.exe` (`signed`) or not. Only a staged copy is written, never the fork build's
/// own folder.
pub fn write_into(staged_sidecar: &Path, info: &BuildInfo, signed: bool) -> Result<(), String> {
    let to = staged_sidecar.join(crate::plan::SIDECAR_DIR).join(FILE);
    std::fs::write(&to, file_text(info, signed)).map_err(|e| format!("write {}: {e}", to.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const VERSION: &str = "0.9.5-keitora.0123456789ab";
    /// [`info`]'s fingerprints, unsigned and signed, computed once and pinned.
    const PINNED_UNSIGNED: &str =
        "6fe4a8c5bbc7cb0d8cd14903ee0b4b4c27add7c7e803c24aa4fe7c6a87ac4497";
    const PINNED_SIGNED: &str = "7490bdc29df5a5e260ceacb9fc0ef6408ad1e79707fe13b571838e430929942c";

    fn info() -> BuildInfo {
        BuildInfo {
            version: VERSION.into(),
            protocol: 3,
            files: [
                ("herdr/keitora-herdr.exe".to_string(), A.to_string()),
                ("herdr/conpty/conpty.dll".to_string(), B.to_string()),
            ]
            .into_iter()
            .collect(),
        }
    }

    /// `build-info.json` as the fork build writes it, with `files` in the order given.
    fn json(files: &[(&str, &str)]) -> String {
        let files: Vec<String> = files
            .iter()
            .map(|(p, h)| format!("    \"{p}\": \"{h}\""))
            .collect();
        format!(
            "{{\n  \"version\": \"{VERSION}\",\n  \"build_id\": \"0123456789ab\",\n  \
             \"commit\": \"0123456789abcdef0123456789abcdef01234567\",\n  \"protocol\": 3,\n  \
             \"zig\": \"0.14.1\",\n  \"files\": {{\n{}\n  }}\n}}\n",
            files.join(",\n")
        )
    }

    #[test]
    fn the_fingerprint_is_a_sha256_of_the_pinned_canonical_text() {
        let i = info();
        for signed in [false, true] {
            assert_eq!(
                canonical_text(&i, signed),
                format!(
                    "keitora-herdr-build 2\nversion {VERSION}\nprotocol 3\nsigned {signed}\n\
                     file herdr/conpty/conpty.dll {B}\nfile herdr/keitora-herdr.exe {A}\n"
                )
            );
        }
        // Computed once from the texts above, then pinned: a change here changes every
        // installed build's fingerprint (one restart for everyone). Format 2 added `signed`.
        assert_eq!(fingerprint(&i, false), PINNED_UNSIGNED);
        assert_eq!(fingerprint(&i, true), PINNED_SIGNED);
    }

    #[test]
    fn a_signed_bundle_of_the_same_build_has_another_fingerprint() {
        let i = info();
        assert_ne!(fingerprint(&i, true), fingerprint(&i, false));
        // The same build and the same signing: the same fingerprint, every bundle.
        for signed in [false, true] {
            assert_eq!(fingerprint(&i, signed), fingerprint(&info(), signed));
            assert_eq!(file_text(&i, signed), file_text(&info(), signed));
        }
        assert_ne!(file_text(&i, true), file_text(&i, false));
    }

    #[test]
    fn file_order_in_the_json_does_not_change_the_fingerprint() {
        let one = parse_build_info(&json(&[
            ("herdr/keitora-herdr.exe", A),
            ("herdr/conpty/conpty.dll", B),
        ]))
        .unwrap();
        let other = parse_build_info(&json(&[
            ("herdr/conpty/conpty.dll", B),
            ("herdr/keitora-herdr.exe", A),
        ]))
        .unwrap();
        assert_eq!(one, info());
        assert_eq!(fingerprint(&one, false), fingerprint(&other, false));
    }

    #[test]
    fn a_different_version_protocol_or_file_hash_changes_the_fingerprint() {
        let base = fingerprint(&info(), false);
        let mut v = info();
        v.version = "0.9.5-keitora.ba9876543210".into();
        let mut p = info();
        p.protocol = 4;
        let mut h = info();
        h.files.insert("herdr/conpty/conpty.dll".into(), A.into());
        let mut added = info();
        added
            .files
            .insert("herdr/conpty/herdr-conpty.json".into(), A.into());
        for changed in [v, p, h, added] {
            assert_ne!(fingerprint(&changed, false), base, "{changed:?}");
        }
    }

    #[test]
    fn build_id_commit_and_zig_do_not_change_the_fingerprint() {
        let files = [
            ("herdr/keitora-herdr.exe", A),
            ("herdr/conpty/conpty.dll", B),
        ];
        let base = parse_build_info(&json(&files)).unwrap();
        let other = json(&files)
            .replace("\"0123456789ab\"", "\"ba9876543210\"")
            .replace(
                "0123456789abcdef0123456789abcdef01234567",
                "76543210fedcba9876543210fedcba9876543210",
            )
            .replace("0.14.1", "0.15.0");
        assert_ne!(other, json(&files));
        assert_eq!(
            fingerprint(&parse_build_info(&other).unwrap(), false),
            fingerprint(&base, false)
        );
    }

    #[test]
    fn the_file_text_is_two_lines_with_no_trailing_newline_or_bom() {
        let text = file_text(&info(), true);
        let lines: Vec<&str> = text.split('\n').collect();
        assert_eq!(lines, [fingerprint(&info(), true).as_str(), VERSION]);
        assert!(!text.ends_with('\n'));
        assert!(!text.contains('\r'));
        assert!(text.is_ascii(), "no BOM");
        assert!(is_sha256_hex(lines[0]));
    }

    /// The bundle keeps its own copy of the file's format; the app reads it with the core's.
    #[test]
    fn the_file_is_the_one_the_app_reads() {
        use keitora_core::herdr_build;
        assert_eq!(FILE, herdr_build::FILE);
        let text = file_text(&info(), true);
        assert_eq!(
            text,
            herdr_build::text(&fingerprint(&info(), true), VERSION)
        );
        assert_eq!(
            herdr_build::parse(&text),
            Some(herdr_build::BuildId {
                fingerprint: fingerprint(&info(), true),
                version: VERSION.into(),
            })
        );
        for hash in [A, B, &A[1..], "not a hash"] {
            assert_eq!(is_sha256_hex(hash), herdr_build::is_digest(hash), "{hash}");
        }
    }

    #[test]
    fn a_build_info_with_no_files_or_a_bad_hash_or_a_foreign_path_is_refused() {
        let ok = json(&[("herdr/keitora-herdr.exe", A)]);
        assert!(parse_build_info(&ok).is_ok());
        let upper = A.to_uppercase();
        let bad = [
            json(&[]),
            ok.replace(
                ",\n  \"files\": {\n    \"herdr/keitora-herdr.exe\": \"",
                ",\n  \"x\": {\n    \"herdr/keitora-herdr.exe\": \"",
            ),
            json(&[("herdr/keitora-herdr.exe", &A[1..])]),
            json(&[("herdr/keitora-herdr.exe", &upper)]),
            json(&[("herdr/keitora-herdr.exe", "not a hash")]),
            json(&[("licenses/keitora-herdr/LICENSE", A)]),
            json(&[("keitora-herdr.exe", A)]),
            json(&[("herdr/../keitora-herdr.exe", A)]),
            json(&[("herdr\\\\keitora-herdr.exe", A)]),
            json(&[("herdr/", A)]),
            json(&[("herdr//keitora-herdr.exe", A)]),
            ok.replace("\"protocol\": 3", "\"protocol\": \"3\""),
            ok.replace("\"protocol\": 3", "\"protocol\": -3"),
            ok.replace("\"protocol\": 3", "\"protocol\": 3.5"),
            ok.replace("\"protocol\": 3,", ""),
            ok.replace(VERSION, ""),
            ok.replace(VERSION, "0.9.5\\nkeitora"),
            "not json".to_string(),
        ];
        for b in &bad {
            assert!(parse_build_info(b).is_err(), "{b}");
        }
        // A `files` that isn't an object at all.
        let not_object = ok.replace(
            &format!("{{\n    \"herdr/keitora-herdr.exe\": \"{A}\"\n  }}"),
            "[]",
        );
        assert_ne!(not_object, ok);
        assert!(parse_build_info(&not_object).is_err());
    }

    #[test]
    fn the_file_is_written_into_the_staged_herdr_folder() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("herdr")).unwrap();
        for signed in [false, true] {
            write_into(tmp.path(), &info(), signed).unwrap();
            assert_eq!(
                std::fs::read_to_string(tmp.path().join("herdr").join(FILE)).unwrap(),
                file_text(&info(), signed)
            );
        }
    }
}
