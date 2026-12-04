//! Small string and clock helpers shared by the herdr client and the scratch
//! lifecycle.

use std::path::{Component, Path, PathBuf};

/// Seconds since the Unix epoch (0 if the clock is before it).
pub fn unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// A path string without its `\\?\` verbatim prefix.
pub fn strip_verbatim(path: &str) -> &str {
    path.strip_prefix(r"\\?\").unwrap_or(path)
}

/// `path` with its `.` and `..` components folded away by text alone (a `..`
/// at the root stays at the root).
pub fn lexical_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !out.has_root() {
                    out.push(c);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// `path` the way the filesystem names it, for comparing paths that may be
/// spelled differently: `.` and `..` folded, then the longest prefix that
/// exists canonicalised (links followed, 8.3 short names made long) and the
/// rest kept as given, without the verbatim prefix.
pub fn resolve_path(path: &Path) -> PathBuf {
    let lexical = lexical_path(path);
    let mut prefix = lexical.as_path();
    let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
    loop {
        if let Ok(c) = std::fs::canonicalize(prefix) {
            let c = c.to_string_lossy().into_owned();
            let mut out = match c.strip_prefix(r"\\?\UNC\") {
                Some(unc) => PathBuf::from(format!(r"\\{unc}")),
                None => PathBuf::from(strip_verbatim(&c)),
            };
            out.extend(rest.iter().rev());
            return out;
        }
        match (prefix.file_name(), prefix.parent()) {
            (Some(name), Some(parent)) if !parent.as_os_str().is_empty() => {
                rest.push(name);
                prefix = parent;
            }
            _ => return lexical,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_path_folds_dots() {
        // A `\` separates only on Windows.
        if cfg!(windows) {
            assert_eq!(
                lexical_path(Path::new(r"C:\a\b\..\.\c")),
                PathBuf::from(r"C:\a\c")
            );
            assert_eq!(lexical_path(Path::new(r"C:\..\a")), PathBuf::from(r"C:\a"));
        }
        assert_eq!(
            lexical_path(Path::new("/a/b/.././c")),
            PathBuf::from("/a/c")
        );
        assert_eq!(lexical_path(Path::new("/../a")), PathBuf::from("/a"));
        assert_eq!(lexical_path(Path::new("a/./b/../c")), PathBuf::from("a/c"));
    }

    #[test]
    fn resolve_path_canonicalises_what_exists_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let real = resolve_path(dir.path());
        std::fs::create_dir_all(dir.path().join("a").join("b")).unwrap();
        let odd = dir
            .path()
            .join("a")
            .join("b")
            .join("..")
            .join("..")
            .join("a");
        assert_eq!(resolve_path(&odd), real.join("a"));
        // A tail that does not exist is kept, after the existing prefix.
        let missing = dir
            .path()
            .join("a")
            .join("x")
            .join("..")
            .join("y")
            .join("z");
        assert_eq!(resolve_path(&missing), real.join("a").join("y").join("z"));
        assert!(!real.to_string_lossy().starts_with(r"\\?\"));
    }

    #[test]
    fn strip_verbatim_only_drops_the_prefix() {
        assert_eq!(strip_verbatim(r"\\?\C:\a"), r"C:\a");
        assert_eq!(strip_verbatim(r"C:\a"), r"C:\a");
        assert_eq!(strip_verbatim(r"\\srv\share"), r"\\srv\share");
    }

    #[test]
    fn unix_secs_is_after_2020() {
        assert!(unix_secs() > 1_577_836_800);
    }
}
