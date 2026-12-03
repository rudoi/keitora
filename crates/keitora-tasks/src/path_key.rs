//! Paths as comparable keys: one normalisation for every place that matches a path
//! from one source (herdr, a tool's log, Codex's config, the hook log) against a
//! path Keitora holds.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// Whether paths compare without case on this platform (Windows, macOS).
pub const FOLD_CASE: bool = cfg!(any(windows, target_os = "macos"));

/// `p` as a comparable key:
/// - a Windows verbatim prefix dropped (`\\?\C:\x` -> `C:\x`, `\\?\UNC\srv\share` ->
///   `\\srv\share`, in either slash form);
/// - `\` turned into `/` when `backslash_separates` (on unix a backslash is an
///   ordinary filename character);
/// - trailing `/` trimmed, keeping a bare root (`/`) and a drive root (`C:/`);
/// - lowercased when `fold_case`.
pub fn normalize_path(p: &str, backslash_separates: bool, fold_case: bool) -> String {
    let p = if let Some(rest) = p
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| p.strip_prefix("//?/UNC/"))
    {
        format!(r"\\{rest}")
    } else {
        p.strip_prefix(r"\\?\")
            .or_else(|| p.strip_prefix("//?/"))
            .unwrap_or(p)
            .to_string()
    };
    let mut s = if backslash_separates {
        p.replace('\\', "/")
    } else {
        p
    };
    while s.len() > 1 && s.ends_with('/') && !s.ends_with(":/") {
        s.pop();
    }
    if fold_case {
        s.to_lowercase()
    } else {
        s
    }
}

/// Whether `child` is `parent` or lies under it (whole components only: `/a/proj`
/// is not under `/a/pro`). Both already [`normalize_path`]ed.
pub fn is_within(child: &str, parent: &str) -> bool {
    child == parent
        || child
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('/') || parent.ends_with('/'))
}

/// `p` as a comparable key, by where it is on disk: [`canonical`], then
/// [`normalize_path`] with this OS's separators and case rule (so 8.3 short names, links
/// and a folder not created yet compare alike).
pub fn disk_key(p: &Path) -> String {
    normalize_path(&canonical(p).to_string_lossy(), cfg!(windows), FOLD_CASE)
}

/// `p` with its longest existing prefix canonicalized and the rest appended with `.` and
/// `..` resolved lexically, so a path that doesn't exist yet still compares by where it
/// would be. The verbatim `\\?\` prefix `canonicalize` adds on Windows is kept.
pub fn canonical(p: &Path) -> PathBuf {
    let mut existing = p.to_path_buf();
    let mut rest: Vec<OsString> = Vec::new();
    loop {
        if let Ok(base) = std::fs::canonicalize(&existing) {
            let mut out = base;
            for part in rest.iter().rev() {
                match Path::new(part).components().next() {
                    Some(Component::ParentDir) => {
                        out.pop();
                    }
                    Some(Component::CurDir) | None => {}
                    _ => out.push(part),
                }
            }
            return out;
        }
        let last = existing.components().next_back();
        match (last, existing.parent()) {
            (
                Some(c @ (Component::Normal(_) | Component::ParentDir | Component::CurDir)),
                Some(parent),
            ) => {
                rest.push(c.as_os_str().to_owned());
                existing = parent.to_path_buf();
            }
            _ => return p.to_path_buf(),
        }
    }
}

/// Whether `path` is absolute and lies inside `root` once both are canonical.
pub fn inside(root: &Path, path: &Path) -> bool {
    path.is_absolute() && under(path, root)
}

/// Whether `path` is `base` or lies under it, comparing canonical forms (8.3 names and
/// junctions resolved), case-insensitively on Windows.
pub fn under(path: &Path, base: &Path) -> bool {
    comparable(&canonical(path)).starts_with(comparable(&canonical(base)))
}

/// Whether `a` and `b` are the same path once both are canonical.
pub fn same_path(a: &Path, b: &Path) -> bool {
    comparable(&canonical(a)) == comparable(&canonical(b))
}

/// Whether `a` and `b` are the same path as written (verbatim prefix and, on Windows, case
/// aside), without resolving either.
#[cfg(windows)]
pub fn same_text(a: &Path, b: &Path) -> bool {
    comparable(a) == comparable(b)
}

/// `p` as [`plain`], lowercased on Windows: the form [`under`] and [`same_path`] compare.
fn comparable(p: &Path) -> PathBuf {
    let text = plain(p).to_string_lossy().into_owned();
    if cfg!(windows) {
        PathBuf::from(text.to_lowercase())
    } else {
        PathBuf::from(text)
    }
}

/// `p` without Windows' verbatim `\\?\` prefix (which `canonicalize` adds and tools like
/// git can't read), unless it is a verbatim UNC path.
pub fn plain(p: &Path) -> PathBuf {
    PathBuf::from(crate::strip_extended_prefix_str(&p.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_not_created_yet_compares_by_its_existing_ancestor() {
        let tmp = tempfile::TempDir::new().unwrap();
        let real = std::fs::canonicalize(tmp.path()).unwrap();
        assert_eq!(
            canonical(&tmp.path().join("not-yet").join("deeper")),
            real.join("not-yet").join("deeper")
        );
        assert_eq!(
            canonical(&tmp.path().join("a").join("..").join("b")),
            real.join("b")
        );
    }

    #[test]
    fn drops_verbatim_prefixes_in_either_slash_form() {
        assert_eq!(
            normalize_path(r"\\?\D:\repos\wt", true, false),
            "D:/repos/wt"
        );
        assert_eq!(
            normalize_path("//?/D:/repos/wt", true, false),
            "D:/repos/wt"
        );
        assert_eq!(
            normalize_path(r"\\?\UNC\srv\share\a", true, false),
            "//srv/share/a"
        );
        assert_eq!(
            normalize_path("//?/UNC/srv/share/a", true, false),
            "//srv/share/a"
        );
    }

    #[test]
    fn trims_trailing_separators_but_keeps_roots() {
        assert_eq!(normalize_path("/repos/wt//", true, false), "/repos/wt");
        assert_eq!(normalize_path(r"D:\repos\wt\", true, false), "D:/repos/wt");
        assert_eq!(normalize_path("/", true, false), "/");
        assert_eq!(normalize_path("C:/", true, false), "C:/");
    }

    #[test]
    fn backslashes_stay_when_they_do_not_separate() {
        assert_eq!(normalize_path(r"/repos/a\b", false, false), r"/repos/a\b");
        assert_eq!(normalize_path(r"/repos/wt\", false, false), r"/repos/wt\");
    }

    #[test]
    fn folds_case_only_when_asked() {
        assert_eq!(normalize_path("C:/Users/X", true, true), "c:/users/x");
        assert_eq!(normalize_path("C:/Users/X", true, false), "C:/Users/X");
    }

    #[test]
    fn is_within_matches_whole_components() {
        assert!(is_within("/Users/me/proj", "/Users/me/proj"));
        assert!(is_within("/Users/me/proj/a", "/Users/me/proj"));
        assert!(!is_within("/Users/me/projx", "/Users/me/proj"));
        assert!(is_within("C:/a", "C:/"));
    }

    #[test]
    fn a_path_climbing_out_through_a_missing_folder_is_outside() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let sneaky = root.join("missing").join("..").join("..").join("out");
        assert!(!inside(&root, &sneaky));
        assert!(inside(&root, &root.join("missing").join("..").join("in")));
        assert!(!inside(&root, Path::new("relative/path")));
    }

    #[test]
    fn under_matches_whole_components_and_the_folder_itself() {
        let tmp = tempfile::TempDir::new().unwrap();
        let base = tmp.path().join("proj");
        assert!(under(&base, &base));
        assert!(under(&base.join("a"), &base));
        assert!(!under(&tmp.path().join("projx"), &base));
        assert!(!under(tmp.path(), &base));
    }

    #[test]
    fn same_path_resolves_dots_and_ignores_case_on_windows() {
        let tmp = tempfile::TempDir::new().unwrap();
        let a = tmp.path().join("a");
        std::fs::create_dir_all(&a).unwrap();
        assert!(same_path(&a, &tmp.path().join("b").join("..").join("a")));
        assert!(!same_path(&a, &tmp.path().join("b")));
        if cfg!(windows) {
            let upper = PathBuf::from(a.to_string_lossy().to_uppercase());
            assert!(same_path(&a, &upper));
        }
    }

    #[cfg(windows)]
    #[test]
    fn same_text_ignores_the_verbatim_prefix_and_case_without_resolving() {
        assert!(same_text(Path::new(r"\\?\C:\a\B"), Path::new(r"c:\A\b")));
        assert!(!same_text(Path::new(r"C:\a\..\b"), Path::new(r"C:\b")));
    }

    #[cfg(windows)]
    #[test]
    fn plain_drops_the_verbatim_prefix_but_keeps_a_verbatim_unc_one() {
        assert_eq!(plain(Path::new(r"\\?\C:\a")), PathBuf::from(r"C:\a"));
        assert_eq!(
            plain(Path::new(r"\\?\UNC\srv\share")),
            PathBuf::from(r"\\?\UNC\srv\share")
        );
    }

    #[test]
    fn plain_leaves_an_ordinary_path_alone() {
        assert_eq!(plain(Path::new("/a/b")), PathBuf::from("/a/b"));
    }
}
