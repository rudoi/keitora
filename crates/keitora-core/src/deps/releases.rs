//! Where the standalone herdr installer unpacks its releases, and their order: newest
//! version first.

use std::path::{Path, PathBuf};

/// The leading `major.minor.patch` of a herdr release dir name (an optional `v`
/// prefix is ignored; missing or non-numeric parts read as `None`). Pure.
fn parse_release_version(name: &str) -> Option<(u64, u64, u64)> {
    let name = name.strip_prefix('v').unwrap_or(name);
    let mut parts = name.split('.');
    let mut next = |last: bool| -> Option<u64> {
        let part = parts.next()?;
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() || (!last && digits.len() != part.len()) {
            return None;
        }
        digits.parse().ok()
    };
    let major = next(false)?;
    let minor = next(false)?;
    let patch = next(true)?;
    Some((major, minor, patch))
}

/// Orders version strings newest first: numeric compare of the leading
/// `major.minor.patch`, names that do not parse after every parsed one, ties broken
/// by name (descending) so the order is total and stable. Never panics.
pub fn compare_versions_desc(a: &str, b: &str) -> std::cmp::Ordering {
    // `None` (unparsable) sorts below every parsed version, so it lands last.
    parse_release_version(b)
        .cmp(&parse_release_version(a))
        .then_with(|| b.cmp(a))
}

/// Sorts version-like names newest first using [`compare_versions_desc`].
pub fn sort_versions_desc<T: AsRef<str>>(names: &mut [T]) {
    names.sort_by(|a, b| compare_versions_desc(a.as_ref(), b.as_ref()));
}

/// `<release>/exe_name` for each of `release_dirs`, newest version first (numeric
/// compare of the leading `major.minor.patch`; unparsable names last). Pure.
fn herdr_release_order(release_dirs: &[PathBuf], exe_name: &str) -> Vec<PathBuf> {
    let mut releases: Vec<&PathBuf> = release_dirs.iter().collect();
    let name = |p: &PathBuf| {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned()
    };
    releases.sort_by(|a, b| compare_versions_desc(&name(a), &name(b)).then_with(|| b.cmp(a)));
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in releases {
        let p = dir.join(exe_name);
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// Where the standalone herdr installer unpacks releases under `home`:
/// `<home>/.herdr/packages/standalone/releases`.
pub fn herdr_releases_dir_with_home(home: &Path) -> PathBuf {
    home.join(".herdr")
        .join("packages")
        .join("standalone")
        .join("releases")
}

/// The release dirs (`<root>/<version>`) that exist on disk.
fn herdr_release_dirs_in(root: &Path) -> Vec<PathBuf> {
    keitora_probe_counters::inc(keitora_probe_counters::Counter::DirRead);
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect()
}

/// The executables named `exe_name` that exist under `root` (a standalone `releases`
/// dir: `<root>/<ver>-<triple>/<exe_name>`), newest version first. A missing root or a
/// release dir without the executable contributes nothing. The name is explicit so
/// callers can reason about a platform other than the one this build targets
/// (`herdr.exe` for a Windows layout, `herdr` for a unix one).
pub fn herdr_release_exes_in(root: &Path, exe_name: &str) -> Vec<PathBuf> {
    herdr_release_order(&herdr_release_dirs_in(root), exe_name)
        .into_iter()
        .filter(|p| p.is_file())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// The herdr executable's file name on this platform.
    #[cfg(unix)]
    const HERDR_EXE_NAME: &str = "herdr";

    #[cfg(windows)]
    const HERDR_EXE_NAME: &str = "herdr.exe";

    fn fake_release(root: &Path, dir: &str, with_exe: bool) -> PathBuf {
        let d = root.join(dir);
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join(HERDR_EXE_NAME);
        if with_exe {
            std::fs::write(&exe, b"x").unwrap();
        }
        exe
    }

    #[test]
    fn release_lister_is_newest_first_and_skips_dirs_without_the_exe() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let a = fake_release(root, "0.9.3-x86_64-unknown-linux-gnu", true);
        let b = fake_release(root, "0.9.10-x86_64-unknown-linux-gnu", true);
        let c = fake_release(root, "0.10.0-x86_64-unknown-linux-gnu", true);
        fake_release(root, "1.0.0-x86_64-unknown-linux-gnu", false);
        assert_eq!(herdr_release_exes_in(root, HERDR_EXE_NAME), vec![c, b, a]);
    }

    #[test]
    fn release_lister_missing_root_is_empty() {
        let tmp = TempDir::new().unwrap();
        assert!(herdr_release_exes_in(&tmp.path().join("nope"), HERDR_EXE_NAME).is_empty());
    }

    #[test]
    fn release_lister_takes_an_explicit_exe_name() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        for (dir, name) in [
            ("0.9.5-a", "herdr.exe"),
            ("0.9.3-b", "herdr.exe"),
            ("0.9.4-c", "herdr"),
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join(name), b"x").unwrap();
        }
        assert_eq!(
            herdr_release_exes_in(root, "herdr.exe"),
            vec![
                root.join("0.9.5-a").join("herdr.exe"),
                root.join("0.9.3-b").join("herdr.exe")
            ]
        );
        assert_eq!(
            herdr_release_exes_in(root, "herdr"),
            vec![root.join("0.9.4-c").join("herdr")]
        );
    }

    #[test]
    fn release_lister_tolerates_non_semver_dir_names() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let good = fake_release(root, "0.9.3-x", true);
        let junk = fake_release(root, "latest", true);
        let weird = fake_release(root, "1.x.y-q", true);
        std::fs::write(root.join("stray-file"), b"x").unwrap();
        let got = herdr_release_exes_in(root, HERDR_EXE_NAME);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], good, "a parsed version sorts before junk");
        assert!(got.contains(&junk) && got.contains(&weird));
    }

    #[test]
    fn release_lister_with_home_reads_the_standalone_root() {
        let tmp = TempDir::new().unwrap();
        let root = herdr_releases_dir_with_home(tmp.path());
        let exe = fake_release(&root, "0.9.3-x", true);
        assert_eq!(
            herdr_release_exes_in(&herdr_releases_dir_with_home(tmp.path()), HERDR_EXE_NAME),
            vec![exe]
        );
        let other = TempDir::new().unwrap();
        assert!(
            herdr_release_exes_in(&herdr_releases_dir_with_home(other.path()), HERDR_EXE_NAME)
                .is_empty()
        );
    }

    #[test]
    fn sort_versions_desc_orders_numerically_newest_first() {
        let mut v = vec!["0.9.3", "0.10.0", "0.9.10", "1.0.0", "v0.9.4"];
        sort_versions_desc(&mut v);
        assert_eq!(v, vec!["1.0.0", "0.10.0", "0.9.10", "v0.9.4", "0.9.3"]);
    }

    #[test]
    fn sort_versions_desc_handles_prerelease_and_garbage() {
        let mut v = vec![
            "".to_string(),
            "garbage".to_string(),
            "1.2.3-beta.1".to_string(),
            "1.2".to_string(),
            "1.2.4".to_string(),
            "1.2.3-x86_64".to_string(),
        ];
        sort_versions_desc(&mut v);
        assert_eq!(v[0], "1.2.4");
        // Suffixed names compare by their leading triple.
        assert!(v[1].starts_with("1.2.3") && v[2].starts_with("1.2.3"));
        // Unparsable names come last.
        let tail: Vec<&str> = v[3..].iter().map(String::as_str).collect();
        assert_eq!(tail, vec!["garbage", "1.2", ""]);
    }

    fn pb(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn herdr_release_order_is_newest_by_version() {
        let releases = vec![
            pb("/r/0.9.3"),
            pb("/r/0.9.10"),
            pb("/r/junk"),
            pb("/r/0.10.0"),
            pb("/r/0.9.9"),
        ];
        assert_eq!(
            herdr_release_order(&releases, "herdr"),
            vec![
                pb("/r/0.10.0/herdr"),
                pb("/r/0.9.10/herdr"),
                pb("/r/0.9.9/herdr"),
                pb("/r/0.9.3/herdr"),
                pb("/r/junk/herdr"),
            ]
        );
    }

    #[test]
    fn herdr_release_order_dedups_and_names_the_platform_executable() {
        let twice = vec![pb("/r/1.0.0"), pb("/r/1.0.0")];
        assert_eq!(
            herdr_release_order(&twice, "herdr.exe"),
            vec![pb("/r/1.0.0/herdr.exe")]
        );
        assert!(herdr_release_order(&[], "herdr").is_empty());
    }

    #[test]
    fn parse_release_version_reads_the_leading_triple() {
        assert_eq!(parse_release_version("0.9.10"), Some((0, 9, 10)));
        assert_eq!(parse_release_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_release_version("1.2.3-beta.1"), Some((1, 2, 3)));
        assert_eq!(parse_release_version("1.2"), None);
        assert_eq!(parse_release_version("latest"), None);
        assert!(parse_release_version("0.9.10") > parse_release_version("0.9.3"));
    }
}
