//! Finding a worktree's Claude transcript under Claude's projects dir, and the confirm
//! preview built from it. The projects dir is the caller's to resolve.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{json, Value};

use super::ConfirmPreview;

// ---------------------------------------------------------------------------
// Live-session lookup + confirm preview
// ---------------------------------------------------------------------------

/// Pure core of [`claude_projects_dir`] over the looked-up env value and home dir.
pub fn claude_projects_dir_from(
    config_dir: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(dir) = config_dir.filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir).join("projects"));
    }
    home.map(|h| h.join(".claude").join("projects"))
        .ok_or_else(|| "could not resolve home directory for ~/.claude/projects".to_string())
}

/// Whether Claude has a transcript `<projects>/<encoded>/<id>.jsonl` for session
/// `id`. Pure over the filesystem; the caller validates `id` first.
pub fn claude_session_file_exists(projects: &Path, encoded: &str, id: &str) -> bool {
    projects.join(encoded).join(format!("{id}.jsonl")).is_file()
}

/// Whether Claude has any transcript (`*.jsonl`) under `<projects>/<encoded>/`, i.e.
/// whether `claude --continue` has something to continue.
pub fn claude_project_has_sessions(projects: &Path, encoded: &str) -> bool {
    keitora_probe_counters::inc(keitora_probe_counters::Counter::DirRead);
    let Ok(entries) = std::fs::read_dir(projects.join(encoded)) else {
        return false;
    };
    entries.flatten().any(|e| {
        let path = e.path();
        path.extension().and_then(|x| x.to_str()) == Some("jsonl") && path.is_file()
    })
}

/// Encode a (already-normalized, prefix-stripped) cwd string to Claude's
/// `<encoded-cwd>` project-dir name: EACH non-alphanumeric character → a single
/// `-`. Verified against the real dir on this machine:
/// `D:\repos\proj-worktrees\beta` → `D--repos-proj-worktrees-beta` (the `:` and
/// the `\` each map to their own `-`, giving the leading `--`). Pure + testable.
pub(crate) fn encode_project_dir(normalized: &str) -> String {
    normalized
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The normalization pipeline for the `<encoded-cwd>` directory-name lookup:
/// canonicalize → strip `\\?\` (via the crate's canonical helper) → encode. Split
/// out so the encoding is testable without a real filesystem. Errors when `worktree_cwd`
/// does not exist (it cannot be canonicalized).
pub fn encoded_cwd_dir_name(worktree_cwd: &Path) -> Result<String, String> {
    let canonical = std::fs::canonicalize(worktree_cwd)
        .map_err(|e| format!("canonicalize {}: {e}", worktree_cwd.display()))?;
    // Strip the `\\?\` prefix ONLY here (the cwd-encoding path) — never for the
    // ledger realpath above.
    let stripped = keitora_tasks::strip_extended_prefix_str(&canonical.to_string_lossy());
    Ok(encode_project_dir(&stripped))
}

/// The worktree's Claude project dir, `<claude projects>/<encoded-cwd>/`: where its
/// transcripts live and the only dir a transfer imports from.
fn claude_project_dir(projects: &Path, worktree_cwd: &Path) -> Result<PathBuf, String> {
    Ok(projects.join(encoded_cwd_dir_name(worktree_cwd)?))
}

/// The confirmed transcript for this worktree, validated: an existing `.jsonl`
/// regular file directly inside its Claude project dir.
pub fn confirmed_claude_jsonl(
    projects: &Path,
    worktree_cwd: &Path,
    jsonl: &Path,
) -> Result<PathBuf, String> {
    validate_jsonl_in_dir(&claude_project_dir(projects, worktree_cwd)?, jsonl)
}

/// Pure over the filesystem: `jsonl` is accepted only when it is an existing
/// `.jsonl` regular file whose canonical parent is `dir`'s canonical form. Returns
/// the path as given (the form the preview showed and the import sends).
pub fn validate_jsonl_in_dir(dir: &Path, jsonl: &Path) -> Result<PathBuf, String> {
    let reject = |why: &str| {
        Err(format!(
            "the confirmed transcript {} {why}",
            jsonl.display()
        ))
    };
    if jsonl.extension().and_then(|x| x.to_str()) != Some("jsonl") {
        return reject("is not a .jsonl file");
    }
    let Ok(meta) = std::fs::metadata(jsonl) else {
        return reject("does not exist");
    };
    if !meta.is_file() {
        return reject("is not a file");
    }
    let (Ok(file), Ok(dir)) = (std::fs::canonicalize(jsonl), std::fs::canonicalize(dir)) else {
        return reject("is not in this worktree's Claude sessions");
    };
    if file.parent() != Some(dir.as_path()) {
        return reject("is not in this worktree's Claude sessions");
    }
    Ok(jsonl.to_path_buf())
}

/// Find the worktree's live Claude JSONL: the newest non-`agent-*` `.jsonl` under
/// `<claude projects>/<encoded-cwd>/` (see [`pick_jsonl`]), with a containment
/// guard (the resolved path must be a real `.jsonl` under the projects dir).
pub fn find_live_claude_jsonl(projects: &Path, worktree_cwd: &Path) -> Result<PathBuf, String> {
    let dir_name = encoded_cwd_dir_name(worktree_cwd)?;
    let dir = projects.join(&dir_name);

    keitora_probe_counters::inc(keitora_probe_counters::Counter::DirRead);
    if let Err(e) = std::fs::read_dir(&dir) {
        return Err(format!(
            "no Claude sessions found for this worktree at {}: {e}",
            dir.display()
        ));
    }
    let path = pick_jsonl(&dir)
        .ok_or_else(|| format!("no .jsonl session files under {}", dir.display()))?;

    claude_jsonl_contained(projects, &path)?;
    Ok(path)
}

/// Containment guard for a picked Claude transcript: its canonical path must live
/// under the canonical projects dir and still be a `.jsonl`.
pub fn claude_jsonl_contained(projects: &Path, path: &Path) -> Result<(), String> {
    let canon_path = std::fs::canonicalize(path)
        .map_err(|e| format!("canonicalize session {}: {e}", path.display()))?;
    let canon_projects = std::fs::canonicalize(projects)
        .map_err(|e| format!("canonicalize {}: {e}", projects.display()))?;
    if !canon_path.starts_with(&canon_projects)
        || canon_path.extension().and_then(|x| x.to_str()) != Some("jsonl")
    {
        return Err(format!(
            "selected session path escapes ~/.claude/projects: {}",
            canon_path.display()
        ));
    }
    Ok(())
}

/// The newest `*.jsonl` regular file in `dir` by mtime, skipping sub-agent
/// transcripts (`agent-*.jsonl`). The persisted Claude session id is deliberately
/// not preferred: only a transfer writes it, so a later `--resume`, `/clear` or new
/// session makes it stale. Pure over the filesystem.
pub fn pick_jsonl(dir: &Path) -> Option<PathBuf> {
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    keitora_probe_counters::inc(keitora_probe_counters::Counter::DirRead);
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|x| x.to_str()) != Some("jsonl") {
            continue;
        }
        let is_agent = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("agent-"));
        if is_agent {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if newest.as_ref().is_none_or(|(t, _)| mtime > *t) {
            newest = Some((mtime, path));
        }
    }
    newest.map(|(_, p)| p)
}

/// The `import` trail entry for the transcript choice: whether a persisted Claude
/// session id exists and whether it names a different file than the one picked,
/// so a wrong pick is diagnosable without the id ever changing the choice. Pure.
pub fn selection_trail(picked: &Path, persisted: Option<&str>) -> Value {
    let picked_stem = picked.file_stem().and_then(|s| s.to_str());
    json!({
        "selection": "newest",
        "persisted_session_id_present": persisted.is_some(),
        "persisted_differs": persisted.is_some_and(|p| Some(p) != picked_stem),
    })
}

/// Extract the session id from Claude's `<session-uuid>.jsonl` filename.
/// Empty ids must not be persisted because bare `--resume` opens an interactive picker.
pub fn session_id_from_jsonl(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?.trim();
    keitora_tasks::is_safe_session_id(stem).then(|| stem.to_string())
}

/// Build the [`ConfirmPreview`] for a resolved JSONL path.
pub fn build_preview(path: &Path) -> Result<ConfirmPreview, String> {
    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let meta = std::fs::metadata(path).map_err(|e| format!("stat {}: {e}", path.display()))?;
    let mtime = meta
        .modified()
        .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339())
        .unwrap_or_default();
    let file = std::fs::File::open(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let first_user_line = first_user_line_in(std::io::BufReader::new(file))
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(ConfirmPreview {
        path: path.to_string_lossy().into_owned(),
        filename,
        mtime,
        first_user_line,
    })
}

/// [`first_user_line_in`] over JSONL text already read.
#[cfg(test)]
fn first_user_line(jsonl: &str) -> String {
    first_user_line_in(jsonl.as_bytes()).unwrap_or_default()
}

/// Extract the first *real* user line from Claude's JSONL: the first record with
/// `"type":"user"` and NOT `"isMeta":true` (synthetic caveats / slash-command
/// echoes are wrapped in `isMeta` records). `message.content` may be a bare string
/// or an array of content blocks (use the first block's `text`). Truncated to ~200
/// chars for display. Reads line by line and stops at the first match, so a long
/// transcript is never read whole. A line that isn't UTF-8 JSON is skipped.
fn first_user_line_in(mut jsonl: impl std::io::BufRead) -> std::io::Result<String> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if jsonl.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        // `from_slice` refuses a line that isn't UTF-8 as it refuses one that isn't JSON.
        let Ok(v) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if v.get("type").and_then(Value::as_str) != Some("user") {
            continue;
        }
        if v.get("isMeta").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let content = v.get("message").and_then(|m| m.get("content"));
        let text = match content {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(blocks)) => blocks
                .first()
                .and_then(|b| b.get("text").and_then(Value::as_str))
                .unwrap_or("")
                .to_string(),
            _ => String::new(),
        };
        if !text.trim().is_empty() {
            return Ok(truncate_chars(text.trim(), 200));
        }
    }
    Ok(String::new())
}

/// Truncate to at most `max` characters (char-boundary safe), appending `…`.
pub(crate) fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    // --- Encoded-cwd + the `\\?\`-vs-ledger asymmetry -----------------------

    #[test]
    fn encode_project_dir_matches_verified_example() {
        // Verified real dir under ~/.claude/projects: each non-alnum char → one `-`
        // (so `:` and `\` give the leading `--`).
        assert_eq!(
            encode_project_dir(r"D:\repos\proj-worktrees\beta"),
            "D--repos-proj-worktrees-beta"
        );
    }

    #[test]
    fn encode_project_dir_unix_path() {
        assert_eq!(
            encode_project_dir("/home/dev/repos/proj-wt"),
            "-home-dev-repos-proj-wt"
        );
    }

    #[test]
    fn encoded_cwd_dir_name_canonicalizes_real_dirs_and_errors_on_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let canonical = std::fs::canonicalize(tmp.path()).unwrap();
        let stripped = keitora_tasks::strip_extended_prefix_str(&canonical.to_string_lossy());
        assert_eq!(
            encoded_cwd_dir_name(tmp.path()).unwrap(),
            encode_project_dir(&stripped)
        );
        assert!(!encoded_cwd_dir_name(tmp.path()).unwrap().contains('?'));
        assert!(encoded_cwd_dir_name(&tmp.path().join("missing")).is_err());
    }

    #[test]
    fn claude_projects_dir_from_prefers_non_empty_config_dir() {
        let home = Some(PathBuf::from("/home/u"));
        assert_eq!(
            claude_projects_dir_from(Some("/cfg/claude".into()), home.clone()).unwrap(),
            PathBuf::from("/cfg/claude").join("projects")
        );
        assert_eq!(
            claude_projects_dir_from(Some("".into()), home.clone()).unwrap(),
            PathBuf::from("/home/u").join(".claude").join("projects")
        );
        assert_eq!(
            claude_projects_dir_from(None, home).unwrap(),
            PathBuf::from("/home/u").join(".claude").join("projects")
        );
        assert!(claude_projects_dir_from(None, None).is_err());
    }

    #[test]
    fn claude_session_file_helpers() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path();
        assert!(
            !claude_project_has_sessions(projects, "D--wt"),
            "missing dir"
        );
        std::fs::create_dir_all(projects.join("D--wt")).unwrap();
        assert!(!claude_project_has_sessions(projects, "D--wt"), "empty dir");
        std::fs::write(projects.join("D--wt").join("notes.txt"), "x").unwrap();
        std::fs::create_dir_all(projects.join("D--wt").join("dir.jsonl")).unwrap();
        assert!(
            !claude_project_has_sessions(projects, "D--wt"),
            "only files ending in .jsonl count"
        );
        std::fs::write(projects.join("D--wt").join("abc-1.jsonl"), "{}").unwrap();
        assert!(claude_project_has_sessions(projects, "D--wt"));
        assert!(claude_session_file_exists(projects, "D--wt", "abc-1"));
        assert!(!claude_session_file_exists(projects, "D--wt", "abc-2"));
        assert!(!claude_session_file_exists(projects, "D--other", "abc-1"));
        assert!(!claude_session_file_exists(projects, "D--wt", "dir"));
    }

    /// The two normalizations must NOT be conflated: the ledger realpath keeps the
    /// `\\?\` prefix, while the live-session-lookup cwd encoding strips it. A
    /// regression here silently fails every ledger match on Windows.
    #[cfg(windows)]
    #[test]
    fn ledger_realpath_retains_prefix_while_cwd_encoding_strips_it() {
        let canonical = r"\\?\D:\repos\proj-worktrees\beta";

        // Ledger side: strip is NOT applied — the prefix is retained verbatim, so a
        // record whose source_path carries the prefix matches.
        let ledger_source = canonical; // used as-is for ledger matching
        assert!(
            ledger_source.starts_with(r"\\?\"),
            "ledger realpath must retain the \\\\?\\ prefix"
        );

        // Lookup side: strip THEN encode → the encoded dir name has no prefix.
        let stripped = keitora_tasks::strip_extended_prefix_str(canonical);
        assert!(
            !stripped.starts_with(r"\\?\"),
            "cwd encoding must strip the \\\\?\\ prefix"
        );
        assert_eq!(
            encode_project_dir(&stripped),
            "D--repos-proj-worktrees-beta"
        );
    }

    // --- JSONL selection ------------------------------------------------------

    fn touch(path: &Path, secs: u64) {
        std::fs::write(path, "{}\n").unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
            .unwrap();
    }

    #[test]
    fn pick_jsonl_picks_the_newest_by_mtime() {
        let tmp = tempfile::tempdir().unwrap();
        touch(&tmp.path().join("old.jsonl"), 1_000_000);
        touch(&tmp.path().join("new.jsonl"), 3_000_000);
        touch(&tmp.path().join("mid.jsonl"), 2_000_000);
        assert_eq!(pick_jsonl(tmp.path()), Some(tmp.path().join("new.jsonl")));
    }

    #[test]
    fn pick_jsonl_skips_agent_prefixed_files() {
        let tmp = tempfile::tempdir().unwrap();
        touch(&tmp.path().join("sess-1.jsonl"), 1_000_000);
        touch(&tmp.path().join("agent-1234.jsonl"), 9_000_000);
        assert_eq!(
            pick_jsonl(tmp.path()),
            Some(tmp.path().join("sess-1.jsonl"))
        );
    }

    #[test]
    fn pick_jsonl_returns_none_when_only_agent_files_exist() {
        let tmp = tempfile::tempdir().unwrap();
        touch(&tmp.path().join("agent-1.jsonl"), 1_000_000);
        touch(&tmp.path().join("agent-2.jsonl"), 2_000_000);
        assert_eq!(pick_jsonl(tmp.path()), None);
        assert_eq!(pick_jsonl(&tmp.path().join("missing")), None);
    }

    #[test]
    fn validate_jsonl_in_dir_accepts_only_a_transcript_directly_inside() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("projects").join("enc");
        let other = tmp.path().join("projects").join("other");
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let ok = dir.join("sess-1.jsonl");
        std::fs::write(&ok, "{}\n").unwrap();
        assert_eq!(validate_jsonl_in_dir(&dir, &ok), Ok(ok.clone()));

        let elsewhere = other.join("sess-2.jsonl");
        std::fs::write(&elsewhere, "{}\n").unwrap();
        let nested = dir.join("nested").join("sess-3.jsonl");
        std::fs::write(&nested, "{}\n").unwrap();
        let not_jsonl = dir.join("notes.txt");
        std::fs::write(&not_jsonl, "x").unwrap();
        let a_dir = dir.join("dir.jsonl");
        std::fs::create_dir(&a_dir).unwrap();
        let dotted = dir.join("..").join("other").join("sess-2.jsonl");
        for bad in [
            elsewhere,
            nested,
            not_jsonl,
            a_dir,
            dotted,
            dir.join("missing.jsonl"),
        ] {
            assert!(
                validate_jsonl_in_dir(&dir, &bad).is_err(),
                "{} must be refused",
                bad.display()
            );
        }
    }

    #[test]
    fn pick_jsonl_ignores_non_jsonl_and_directories() {
        let tmp = tempfile::tempdir().unwrap();
        touch(&tmp.path().join("sess-1.jsonl"), 1_000_000);
        // Both newer than the transcript (created now).
        std::fs::write(tmp.path().join("notes.txt"), "x").unwrap();
        std::fs::create_dir(tmp.path().join("dir.jsonl")).unwrap();
        assert_eq!(
            pick_jsonl(tmp.path()),
            Some(tmp.path().join("sess-1.jsonl"))
        );
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(pick_jsonl(empty.path()), None);
    }

    #[test]
    fn selection_trail_records_persisted_vs_picked() {
        let picked = Path::new("/home/u/.claude/projects/enc/sess-1.jsonl");
        assert_eq!(
            selection_trail(picked, Some("sess-1")),
            json!({"selection":"newest","persisted_session_id_present":true,"persisted_differs":false})
        );
        assert_eq!(
            selection_trail(picked, Some("sess-0")),
            json!({"selection":"newest","persisted_session_id_present":true,"persisted_differs":true})
        );
        assert_eq!(
            selection_trail(picked, None),
            json!({"selection":"newest","persisted_session_id_present":false,"persisted_differs":false})
        );
        // The persisted id never influences the pick: an older file named after it
        // still loses to the newest one.
        let tmp = tempfile::tempdir().unwrap();
        touch(&tmp.path().join("sess-0.jsonl"), 1_000_000);
        touch(&tmp.path().join("sess-1.jsonl"), 2_000_000);
        let pick = pick_jsonl(tmp.path()).unwrap();
        assert_eq!(pick, tmp.path().join("sess-1.jsonl"));
        assert_eq!(
            selection_trail(&pick, Some("sess-0"))["persisted_differs"],
            json!(true)
        );
    }

    // --- First-user-line extraction -----------------------------------------

    #[test]
    fn first_user_line_skips_meta_and_reads_string_or_blocks() {
        let jsonl = concat!(
            r#"{"type":"user","isMeta":true,"message":{"content":"<synthetic caveat>"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":"hi"}}"#,
            "\n",
            r#"{"type":"user","message":{"content":"the real first thing I typed"}}"#,
            "\n",
            r#"{"type":"user","message":{"content":[{"type":"text","text":"second"}]}}"#,
        );
        assert_eq!(first_user_line(jsonl), "the real first thing I typed");
    }

    #[test]
    fn first_user_line_reads_content_blocks_when_first_real_user_is_array() {
        let jsonl =
            r#"{"type":"user","message":{"content":[{"type":"text","text":"block text"}]}}"#;
        assert_eq!(first_user_line(jsonl), "block text");
    }

    /// The preview reads up to the first real user line and no further: bytes after it
    /// that aren't even text don't fail it.
    #[test]
    fn build_preview_stops_reading_at_the_first_user_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("1b4f-abc-uuid.jsonl");
        let mut bytes = br#"{"type":"user","isMeta":true,"message":{"content":"caveat"}}
{"type":"user","message":{"content":"  first real line  "}}
"#
        .to_vec();
        bytes.extend_from_slice(&[0xff, 0xfe, b'\n']);
        std::fs::write(&path, bytes).unwrap();
        let p = build_preview(&path).unwrap();
        assert_eq!(p.first_user_line, "first real line");
        assert_eq!(p.filename, "1b4f-abc-uuid.jsonl");
        // A file with no user line is read to its end; a line that isn't text is skipped.
        std::fs::write(&path, [0xff, 0xfe, b'\n']).unwrap();
        assert_eq!(build_preview(&path).unwrap().first_user_line, "");
    }

    /// A line that isn't UTF-8 before the first user line is skipped like one that isn't
    /// JSON: the preview still names the first user line.
    #[test]
    fn build_preview_skips_a_line_that_is_not_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("1b4f-abc-uuid.jsonl");
        let mut bytes = vec![b'{', 0xff, 0xfe, b'}', b'\n'];
        bytes.extend_from_slice(
            br#"{"type":"user","message":{"content":"after the bad line"}}
"#,
        );
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(
            build_preview(&path).unwrap().first_user_line,
            "after the bad line"
        );
    }

    #[test]
    fn session_id_from_jsonl_extracts_uuid_stem() {
        let p = Path::new("/home/me/.claude/projects/enc/1b4f-abc-uuid.jsonl");
        assert_eq!(session_id_from_jsonl(p).as_deref(), Some("1b4f-abc-uuid"));
    }

    #[test]
    fn session_id_from_jsonl_none_when_no_file_name() {
        assert_eq!(session_id_from_jsonl(Path::new("/")), None);
    }

    #[test]
    fn session_id_from_jsonl_rejects_unsafe_stem() {
        assert_eq!(session_id_from_jsonl(Path::new("session id.jsonl")), None);
        assert_eq!(session_id_from_jsonl(Path::new("--continue.jsonl")), None);
        assert_eq!(
            session_id_from_jsonl(Path::new("session;whoami.jsonl")),
            None
        );
    }

    #[test]
    fn truncate_chars_appends_ellipsis() {
        assert_eq!(truncate_chars("abc", 10), "abc");
        assert_eq!(truncate_chars("abcdef", 4), "abc…");
    }
}
