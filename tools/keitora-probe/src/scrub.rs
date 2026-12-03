//! Scrubbing of usernames, machine names and paths before anything leaves the
//! machine, and the process facts it scrubs.
//!
//! Everything public goes through one boundary: build a [`Scrubber`] once and
//! hand it to [`write_public_json`] (or [`scrubbed_pretty`] for output that is
//! printed rather than written).

use std::path::Path;

use keitora_terminal::text::strip_verbatim;

use serde::Serialize;
use serde_json::Value;

/// What the run's temp root (in any spelling) becomes.
pub const ROOT_PLACEHOLDER: &str = "<run-root>";
/// What the username becomes.
pub const USER_PLACEHOLDER: &str = "x";
/// What the machine name becomes.
pub const HOST_PLACEHOLDER: &str = "host";

/// `(username, machine name)` from `%USERNAME%` and `%COMPUTERNAME%`; empty
/// when unset.
#[allow(clippy::disallowed_methods)] // removed when the perf tool passes its identity in
pub fn identity() -> (String, String) {
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    (var("USERNAME"), var("COMPUTERNAME"))
}

/// `path`'s spellings (as given and canonical, without a verbatim prefix, back- and
/// forward-slashed), each to be replaced with `placeholder`.
fn push_path(pairs: &mut Vec<(String, &'static str)>, path: &Path, placeholder: &'static str) {
    let canonical = keitora_live::server::scratch::canonical_root(path);
    for r in [path, canonical.as_path()] {
        let raw = strip_verbatim(&r.to_string_lossy()).to_string();
        let forward = raw.replace('\\', "/");
        pairs.push((raw, placeholder));
        pairs.push((forward, placeholder));
    }
}

/// Replaces the run root, the username and the machine name, ASCII
/// case-insensitively, in strings and JSON values.
#[derive(Debug, Clone)]
pub struct Scrubber {
    /// `(lowercased needle, placeholder)`, longest needle first so a short
    /// needle never splits a longer one.
    pairs: Vec<(String, &'static str)>,
}

impl Scrubber {
    /// Pairs for `root` (as given, forward-slashed, and in its long canonical
    /// spelling), then `user` and `host`. Empty needles are dropped.
    pub fn new(root: &Path, user: &str, host: &str) -> Self {
        let mut pairs: Vec<(String, &'static str)> = Vec::new();
        push_path(&mut pairs, root, ROOT_PLACEHOLDER);
        pairs.push((user.to_string(), USER_PLACEHOLDER));
        pairs.push((host.to_string(), HOST_PLACEHOLDER));
        Self::from_pairs(pairs)
    }

    /// A scrubber that replaces nothing until given needles ([`Self::with`]).
    pub fn none() -> Self {
        Self::from_pairs(Vec::new())
    }

    /// This scrubber also replacing `needle` (ASCII case-insensitively) with `placeholder`.
    pub fn with(self, needle: &str, placeholder: &'static str) -> Self {
        let mut pairs = self.pairs;
        pairs.push((needle.to_string(), placeholder));
        Self::from_pairs(pairs)
    }

    /// This scrubber also replacing the path `path` with `placeholder`, in every spelling the
    /// run root gets: as given, canonical, without a verbatim prefix, and forward-slashed.
    pub fn with_path(self, path: &Path, placeholder: &'static str) -> Self {
        let mut pairs = self.pairs;
        push_path(&mut pairs, path, placeholder);
        Self::from_pairs(pairs)
    }

    /// [`Self::new`] with this process's [`identity`].
    pub fn for_process(root: &Path) -> Self {
        let (user, host) = identity();
        Self::new(root, &user, &host)
    }

    fn from_pairs(pairs: Vec<(String, &'static str)>) -> Self {
        let mut pairs: Vec<(String, &'static str)> = pairs
            .into_iter()
            .filter(|(n, _)| !n.is_empty())
            .map(|(n, w)| (n.to_ascii_lowercase(), w))
            .collect();
        pairs.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        pairs.dedup_by(|a, b| a.0 == b.0);
        Self { pairs }
    }

    /// `text` with every needle replaced. The haystack is lowercased once and
    /// kept in step with the output, so each needle is one linear search.
    pub fn scrub_str(&self, text: &str) -> String {
        let mut out = text.to_string();
        let mut lower = out.to_ascii_lowercase();
        for (needle, with) in &self.pairs {
            if !lower.contains(needle.as_str()) {
                continue;
            }
            let mut next = String::with_capacity(out.len());
            let mut next_lower = String::with_capacity(out.len());
            let mut last = 0;
            // ASCII lowercasing keeps byte offsets, and a match of a valid
            // UTF-8 needle starts and ends on char boundaries.
            for (i, _) in lower.match_indices(needle.as_str()) {
                next.push_str(&out[last..i]);
                next_lower.push_str(&lower[last..i]);
                next.push_str(with);
                next_lower.push_str(&with.to_ascii_lowercase());
                last = i + needle.len();
            }
            next.push_str(&out[last..]);
            next_lower.push_str(&lower[last..]);
            out = next;
            lower = next_lower;
        }
        out
    }

    /// Scrub every string in `v`, object keys included.
    pub fn scrub_value(&self, v: &mut Value) {
        match v {
            Value::String(s) => *s = self.scrub_str(s),
            Value::Array(items) => items.iter_mut().for_each(|i| self.scrub_value(i)),
            Value::Object(map) => {
                let old = std::mem::take(map);
                for (k, mut val) in old {
                    self.scrub_value(&mut val);
                    map.insert(self.scrub_str(&k), val);
                }
            }
            _ => {}
        }
    }
}

/// Serialize `value`, scrub it, and render it as pretty JSON. Non-finite
/// numbers become `null`, as JSON has no other spelling for them.
pub fn scrubbed_pretty(value: &impl Serialize, scrubber: &Scrubber) -> std::io::Result<String> {
    let mut v = serde_json::to_value(value).map_err(std::io::Error::other)?;
    scrubber.scrub_value(&mut v);
    serde_json::to_string_pretty(&v).map_err(std::io::Error::other)
}

/// Write `contents` to `path`, creating its parent directories first.
pub fn write_creating_dirs(path: &Path, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, contents)
}

/// [`scrubbed_pretty`], written to `path` (parent directories created).
pub fn write_public_json(
    path: &Path,
    value: &impl Serialize,
    scrubber: &Scrubber,
) -> std::io::Result<()> {
    let text = scrubbed_pretty(value, scrubber)?;
    write_creating_dirs(path, format!("{text}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scrubber(root: &str, user: &str, host: &str) -> Scrubber {
        Scrubber::new(Path::new(root), user, host)
    }

    #[test]
    fn scrub_str_replaces_case_insensitively_longest_first() {
        let s = scrubber(r"C:\Users\Alice\Temp\spike", "alice", "box-1");
        assert_eq!(
            s.scrub_str(r"in c:\users\ALICE\temp\SPIKE\r\1 on BOX-1"),
            r"in <run-root>\r\1 on host"
        );
        assert_eq!(
            s.scrub_str("C:/Users/Alice/Temp/spike/p2 and C:/Users/Alice/x"),
            "<run-root>/p2 and C:/Users/x/x"
        );
        assert_eq!(s.scrub_str("nothing here"), "nothing here");
        // Non-ASCII text around a match is kept byte for byte.
        assert_eq!(s.scrub_str("ä alice ö"), "ä x ö");
    }

    #[test]
    fn empty_needles_are_ignored_and_verbatim_roots_match() {
        let s = scrubber(r"\\?\C:\T\spike", "", "");
        assert_eq!(s.scrub_str(r"C:\t\spike\1"), r"<run-root>\1");
        assert_eq!(s.scrub_str("abc"), "abc");
        assert_eq!(strip_verbatim(r"\\?\C:\a"), r"C:\a");
        assert_eq!(strip_verbatim(r"C:\a"), r"C:\a");
    }

    #[test]
    fn scrub_value_reaches_nested_strings_and_keys() {
        let s = scrubber(r"C:\Users\Alice\spike", "alice", "box-7");
        let mut v = json!({
            "host": "BOX-7",
            "runs": [{"notes": [r"file C:\Users\Alice\spike\burst.txt"], "n": 1.5}],
            r"C:\Users\Alice\spike\k": true,
        });
        s.scrub_value(&mut v);
        assert_eq!(
            v,
            json!({
                "host": "host",
                "runs": [{"notes": [r"file <run-root>\burst.txt"], "n": 1.5}],
                r"<run-root>\k": true,
            })
        );
    }

    #[test]
    fn write_public_json_scrubs_and_writes() {
        #[derive(Serialize)]
        struct Out {
            run_root: String,
            host: String,
            v: f64,
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out").join("r.json");
        let s = scrubber(r"C:\Users\Alice\spike", "alice", "box-7");
        let out = Out {
            run_root: r"C:\Users\Alice\spike".into(),
            host: "BOX-7".into(),
            v: f64::NAN,
        };
        write_public_json(&path, &out, &s).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.to_lowercase().contains("alice"), "{text}");
        assert!(!text.to_lowercase().contains("box-7"), "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["run_root"], ROOT_PLACEHOLDER);
        assert_eq!(v["host"], HOST_PLACEHOLDER);
        assert_eq!(v["v"], Value::Null, "NaN has no JSON spelling");
    }

    #[test]
    fn extra_needles_are_scrubbed_in_both_slash_spellings_and_any_case() {
        let s = Scrubber::new(Path::new(r"C:\run"), "me", "box")
            .with_path(Path::new(r"D:\repos\RealProj\main"), "<lane>")
            .with("RealProj", "proj");
        assert_eq!(
            s.scrub_str(r"cwd d:\repos\realproj\main and D:/repos/RealProj/main, key REALPROJ"),
            "cwd <lane> and <lane>, key proj"
        );
    }
}
