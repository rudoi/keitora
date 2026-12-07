//! The bundled build's fingerprint file: the `build-fingerprint` file the bundler writes into
//! the bundled keitora-herdr's folder, beside its executable, naming its build (not its signed
//! bytes). Two lines joined by one `\n`: the fingerprint (64 lowercase hex) and the version the
//! server reports. The bundler writes it with [`text`]; the app reads it with [`read_beside`].
//!
//! Dev and pinned builds have no such file; their build is unknown, which never counts as
//! another build.

use std::io;
use std::path::Path;

/// The file's name, beside the bundled server.
pub const FILE: &str = "build-fingerprint";

/// What the file names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildId {
    /// The build's fingerprint, 64 lowercase hex.
    pub fingerprint: String,
    /// The version the build's server reports (`<base>-keitora.<build id>`).
    pub version: String,
}

/// The file's text for `fingerprint` and `version`: two lines, with no trailing newline.
pub fn text(fingerprint: &str, version: &str) -> String {
    format!("{fingerprint}\n{version}")
}

/// The build `text` names: two lines, the first 64 lowercase hex and the second a version
/// with no control character. One trailing `\n` or `\r\n` is tolerated; anything else is no
/// build.
pub fn parse(text: &str) -> Option<BuildId> {
    let text = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    let (fingerprint, version) = text.split_once('\n')?;
    if !is_digest(fingerprint) || version.is_empty() || version.chars().any(char::is_control) {
        return None;
    }
    Some(BuildId {
        fingerprint: fingerprint.into(),
        version: version.into(),
    })
}

/// The build the file in the bundled server's folder `herdr_dir` names, read through `read`:
/// `None` when the file can't be read or names no build.
pub fn read_beside(
    herdr_dir: &Path,
    read: impl FnOnce(&Path) -> io::Result<String>,
) -> Option<BuildId> {
    read(&herdr_dir.join(FILE)).ok().and_then(|t| parse(&t))
}

/// Whether `s` is a SHA-256 digest as the records spell one: 64 lowercase hex.
pub fn is_digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const VERSION: &str = "0.9.5-keitora.0123456789ab";

    fn build() -> Option<BuildId> {
        Some(BuildId {
            fingerprint: FP.into(),
            version: VERSION.into(),
        })
    }

    #[test]
    fn a_two_line_file_parses() {
        assert_eq!(parse(&format!("{FP}\n{VERSION}")), build());
    }

    #[test]
    fn the_written_text_reads_back_as_the_same_build() {
        let written = text(FP, VERSION);
        assert_eq!(written, format!("{FP}\n{VERSION}"));
        assert!(!written.ends_with('\n'));
        assert!(!written.contains('\r'));
        assert!(written.is_ascii(), "no BOM");
        assert_eq!(parse(&written), build());
    }

    #[test]
    fn the_file_is_read_from_the_herdr_folder() {
        let dir = Path::new("herdr");
        let read = read_beside(dir, |p| {
            assert_eq!(p, dir.join("build-fingerprint"));
            Ok(text(FP, VERSION))
        });
        assert_eq!(read, build());
        assert_eq!(
            read_beside(dir, |_| Err(io::ErrorKind::NotFound.into())),
            None
        );
        assert_eq!(read_beside(dir, |_| Ok("not a build".into())), None);
    }

    #[test]
    fn a_trailing_newline_is_tolerated() {
        assert_eq!(parse(&format!("{FP}\n{VERSION}\n")), build());
        assert_eq!(parse(&format!("{FP}\n{VERSION}\r\n")), build());
        // Only one.
        assert_eq!(parse(&format!("{FP}\n{VERSION}\n\n")), None);
        assert_eq!(parse(&format!("{FP}\n{VERSION}\r\n\r\n")), None);
    }

    #[test]
    fn a_short_or_uppercase_or_one_line_file_is_not_a_build() {
        for bad in [
            String::new(),
            "\n".into(),
            FP.into(),
            format!("{FP}\n"),
            format!("{}\n{VERSION}", &FP[1..]),
            format!("{FP}0\n{VERSION}"),
            format!("{}\n{VERSION}", FP.to_uppercase()),
            format!("{}g\n{VERSION}", &FP[1..]),
            format!("{FP}\r\n{VERSION}"),
            format!("\u{feff}{FP}\n{VERSION}"),
            format!("{FP}\n{VERSION}\nextra"),
            format!("{FP}\n0.9.5\tkeitora"),
            format!("{FP}\n{VERSION}\r"),
        ] {
            assert_eq!(parse(&bad), None, "{bad:?}");
        }
    }
}
