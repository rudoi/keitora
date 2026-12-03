//! The safety checks a terminal file link passes before anything opens it,
//! ported from the earlier Rust backend's `open_terminal_file`.
//!
//! The checks are the same; the errors are typed. [`OpenError::Unavailable`] is
//! the one case a link's fallback readings may try past (the path does not exist
//! or cannot be resolved); every other error is a deliberate refusal.

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Why a link did not open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// The file does not exist or cannot be resolved; the detail is the OS error.
    Unavailable(String),
    /// Refused on purpose, or the opener failed; the message says why.
    Refused(String),
}

impl OpenError {
    pub fn is_unavailable(&self) -> bool {
        matches!(self, OpenError::Unavailable(_))
    }
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::Unavailable(detail) => write!(f, "File is unavailable: {detail}"),
            OpenError::Refused(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for OpenError {}

fn refused(message: impl Into<String>) -> OpenError {
    OpenError::Refused(message.into())
}

/// Path text a link may name: local, no streams or drive-relative forms, no
/// trailing dots or spaces, no Windows device names.
pub fn validate_path_text(path: &str) -> Result<(), OpenError> {
    let normalized = path.replace('\\', "/");
    if normalized.is_empty()
        || normalized.chars().any(char::is_control)
        || normalized.starts_with("//")
    {
        return Err(refused("Only local filesystem paths can be opened"));
    }
    let bytes = normalized.as_bytes();
    let drive =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/';
    if normalized[if drive { 2 } else { 0 }..].contains(':') {
        return Err(refused(
            "File URIs, drive-relative paths, and alternate data streams are unsupported",
        ));
    }
    // Windows trims these characters and may otherwise select a different file.
    if normalized
        .split('/')
        .any(|part| part != "." && part != ".." && (part.ends_with('.') || part.ends_with(' ')))
    {
        return Err(refused(
            "File paths with trailing dots or spaces are unsupported",
        ));
    }
    if normalized.split('/').any(|part| {
        let stem = part
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
    }) {
        return Err(refused(
            "Windows device names cannot be opened from terminal links",
        ));
    }
    Ok(())
}

/// Extensions that run code, install, mount or redirect when opened.
const BLOCKED_EXTENSIONS: &[&str] = &[
    "exe",
    "com",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "psd1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "scr",
    "pif",
    "cpl",
    "msi",
    "msp",
    "mst",
    "lnk",
    "url",
    "scf",
    "reg",
    "inf",
    "application",
    "appref-ms",
    "app",
    "command",
    "desktop",
    "sh",
    "bash",
    "zsh",
    "fish",
    "py",
    "pyw",
    "pl",
    "rb",
    "jar",
    "workflow",
    "action",
    "webloc",
    "website",
    "appx",
    "appxbundle",
    "msix",
    "msixbundle",
    // Other handlers that run code, mount images, or install on open.
    "msc",
    "chm",
    "hlp",
    "xll",
    "gadget",
    "ps1xml",
    "wsc",
    "sct",
    "cab",
    "diagcab",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "jnlp",
    "settingcontent-ms",
    "library-ms",
    "search-ms",
    "searchconnector-ms",
    "terminal",
    "tool",
    "scpt",
    "applescript",
    "pkg",
    "mpkg",
    "dmg",
];

/// Refuse executables, scripts and shortcuts by extension.
pub fn validate_extension(path: &Path) -> Result<(), OpenError> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if BLOCKED_EXTENSIONS.contains(&extension.as_str()) {
        return Err(refused(
            "Executable files, scripts, and shortcuts cannot be opened from terminal links",
        ));
    }
    Ok(())
}

/// The canonical file `path` names, resolved against `root` when relative (the
/// pane's working directory), after every check. Absolute paths may point
/// anywhere local.
pub fn validate_target(root: &Path, path: &str) -> Result<PathBuf, OpenError> {
    validate_path_text(path)?;
    validate_extension(Path::new(path))?;
    let root = root
        .canonicalize()
        .map_err(|e| refused(format!("Worktree is unavailable: {e}")))?;
    if Path::new(path).is_relative() && is_network_path(&root) {
        return Err(refused(
            "Network worktrees cannot open local terminal file links",
        ));
    }
    let target = root
        .join(path)
        .canonicalize()
        .map_err(|e| OpenError::Unavailable(e.to_string()))?;
    validate_canonical_target(&target)?;
    Ok(target)
}

/// Whether a canonical path lives on a network share (or a raw device namespace).
#[cfg(windows)]
pub fn is_network_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    matches!(path.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) | Prefix::DeviceNS(_)))
}

/// Whether a canonical path lives on a network share (never, off Windows).
#[cfg(not(windows))]
pub fn is_network_path(_path: &Path) -> bool {
    false
}

/// The checks on the resolved file: local, a regular file, not executable by
/// extension, mode or magic bytes.
pub fn validate_canonical_target(target: &Path) -> Result<(), OpenError> {
    if is_network_path(target) {
        return Err(refused(
            "Files on network shares cannot be opened from terminal links",
        ));
    }
    if !target.is_file() {
        return Err(refused("Only existing regular files can be opened"));
    }
    validate_extension(target)?;
    let mut file = File::open(target).map_err(|e| refused(format!("Cannot inspect file: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = file
            .metadata()
            .map_err(|e| refused(e.to_string()))?
            .permissions()
            .mode();
        if mode & 0o111 != 0 {
            return Err(refused(
                "Executable files cannot be opened from terminal links",
            ));
        }
    }
    let mut header = [0; 4];
    let count = file
        .read(&mut header)
        .map_err(|e| refused(format!("Cannot inspect file: {e}")))?;
    let header = &header[..count];
    if header.starts_with(b"MZ")
        || header.starts_with(b"\x7fELF")
        || header.starts_with(b"#!")
        || matches!(
            header,
            [0xfe, 0xed, 0xfa, 0xce | 0xcf]
                | [0xce | 0xcf, 0xfa, 0xed, 0xfe]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xbe, 0xba, 0xfe, 0xca]
        )
    {
        return Err(refused(
            "Executable files and scripts cannot be opened from terminal links",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A temp dir holding `worktree/` (the pane's cwd) and room beside it.
    struct Fixture(tempfile::TempDir);

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join("worktree")).unwrap();
            Self(dir)
        }
        fn base(&self) -> PathBuf {
            self.0.path().to_path_buf()
        }
        fn root(&self) -> PathBuf {
            self.base().join("worktree")
        }
        fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.root().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }

    #[test]
    fn terminal_links_accept_relative_absolute_spaces_and_literal_percent() {
        let fixture = Fixture::new();
        for name in ["source.rs", "source file.ts", "literal%20file.md"] {
            let path = fixture.write(name, b"source text");
            assert_eq!(
                validate_target(&fixture.root(), name).unwrap(),
                path.canonicalize().unwrap()
            );
            assert_eq!(
                validate_target(&fixture.root(), path.to_str().unwrap()).unwrap(),
                path.canonicalize().unwrap()
            );
        }
    }

    #[test]
    fn terminal_links_reject_missing_and_directories() {
        let fixture = Fixture::new();
        std::fs::create_dir(fixture.root().join("folder")).unwrap();
        for path in ["missing.txt", ".", "folder", "../missing.txt"] {
            assert!(validate_target(&fixture.root(), path).is_err(), "{path}");
        }
    }

    #[test]
    fn terminal_links_open_files_outside_the_worktree() {
        let fixture = Fixture::new();
        let outside = fixture.base().join("outside.txt");
        std::fs::write(&outside, "outside").unwrap();
        std::fs::create_dir(fixture.base().join("worktree-sibling")).unwrap();
        let sibling = fixture.base().join("worktree-sibling/file.txt");
        std::fs::write(&sibling, "outside").unwrap();
        for (path, expected) in [
            ("../outside.txt".to_string(), &outside),
            (outside.to_str().unwrap().to_string(), &outside),
            ("../worktree-sibling/file.txt".to_string(), &sibling),
            (sibling.to_str().unwrap().to_string(), &sibling),
        ] {
            assert_eq!(
                validate_target(&fixture.root(), &path).unwrap(),
                expected.canonicalize().unwrap(),
                "{path}"
            );
        }
        // Safety checks still apply outside the worktree.
        let script = fixture.base().join("run.bat");
        std::fs::write(&script, "text").unwrap();
        assert!(validate_target(&fixture.root(), script.to_str().unwrap()).is_err());
        assert!(validate_target(&fixture.root(), "../run.bat").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn terminal_links_refuse_network_targets() {
        for path in [
            r"\\?\UNC\server\share\file.txt",
            r"\\server\share\file.txt",
            r"\\.\PhysicalDrive0",
        ] {
            assert!(is_network_path(Path::new(path)), "{path}");
            assert!(
                validate_canonical_target(Path::new(path)).is_err(),
                "{path}"
            );
        }
        for path in [r"\\?\C:\repo\file.txt", r"C:\repo\file.txt"] {
            assert!(!is_network_path(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn terminal_links_reject_unsafe_path_syntax() {
        for path in [
            "",
            "\\\\server\\share\\file.txt",
            "\\\\?\\C:\\file.txt",
            "//server/share/file.txt",
            "C:relative.txt",
            "file:///C:/file.txt",
            "C:/file.txt:stream",
            "file.txt:12",
            "file.exe.",
            "file.exe ",
            "a\0b",
            "CON.txt",
            "folder/NUL",
            "COM1.log",
            "LPT².txt",
        ] {
            assert!(validate_path_text(path).is_err(), "{path:?}");
        }
        for path in [
            "C:/repo/file.ts",
            "C:\\repo\\file.ts",
            "./src/file.rs",
            "../file.txt",
            "/tmp/file.txt",
        ] {
            assert!(validate_path_text(path).is_ok(), "{path}");
        }
    }

    #[test]
    fn terminal_links_reject_scripts_shortcuts_and_disguised_binaries() {
        let fixture = Fixture::new();
        for name in [
            "run.EXE",
            "run.bat",
            "run.cmd",
            "run.ps1",
            "run.js",
            "run.lnk",
            "run.url",
            "run.desktop",
            "run.py",
            "console.msc",
            "help.CHM",
            "disk.iso",
            "launch.jnlp",
            "run.settingcontent-ms",
            "run.terminal",
            "installer.dmg",
        ] {
            fixture.write(name, b"text");
            assert!(validate_target(&fixture.root(), name).is_err(), "{name}");
        }
        for bytes in [
            &b"MZbinary"[..],
            &b"\x7fELFbinary"[..],
            &b"#!/bin/sh"[..],
            &[0xcf, 0xfa, 0xed, 0xfe][..],
        ] {
            fixture.write("disguised.txt", bytes);
            assert!(validate_target(&fixture.root(), "disguised.txt").is_err());
        }
    }

    #[test]
    fn terminal_links_validate_resolved_alias_targets() {
        let fixture = Fixture::new();
        let executable = fixture.write("run.exe", b"text").canonicalize().unwrap();
        let outside = fixture.base().join("outside.txt");
        std::fs::write(&outside, "outside").unwrap();
        assert!(validate_canonical_target(&outside.canonicalize().unwrap()).is_ok());
        assert!(validate_canonical_target(&executable).is_err());
    }

    // ---- new: the typed errors

    #[test]
    fn only_a_missing_file_is_unavailable_and_its_message_matches_the_backend() {
        let fixture = Fixture::new();
        let missing = validate_target(&fixture.root(), "missing.txt").unwrap_err();
        assert!(missing.is_unavailable());
        assert!(missing.to_string().starts_with("File is unavailable: "));
        // A directory exists, so it is a refusal, not unavailable.
        std::fs::create_dir(fixture.root().join("folder")).unwrap();
        let dir = validate_target(&fixture.root(), "folder").unwrap_err();
        assert_eq!(
            dir,
            OpenError::Refused("Only existing regular files can be opened".into())
        );
        assert!(!validate_target(&fixture.root(), "run.exe")
            .unwrap_err()
            .is_unavailable());
        // A missing root is a refusal too: no other reading of the link can help.
        let gone = fixture.base().join("gone");
        let err = validate_target(&gone, "a.txt").unwrap_err();
        assert!(!err.is_unavailable());
        assert!(err.to_string().starts_with("Worktree is unavailable"));
    }
}
