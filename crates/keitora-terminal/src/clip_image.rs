//! Clipboard images pasted into a pane: the bytes are saved in their own format
//! as `<clip dir>\paste-<hex>.<ext>`, and the pane pastes the file's quoted
//! path. The clip dir is `%TEMP%\keitora\clip\` (injectable for
//! tests); it is cleaned on startup (files older than a day go, and at most 50
//! stay). Nothing is ever written under a `.keitora` folder.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// Where pasted images are saved: `<tmp>\keitora\clip`.
pub fn clip_root() -> PathBuf {
    crate::temp::app_temp_root().join("clip")
}

/// Files older than this are removed at startup.
pub const CLIP_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// At most this many files are kept.
pub const CLIP_MAX_FILES: usize = 50;

const PREFIX: &str = "paste-";

/// The extension an image is saved with: a known image type's own (`jpeg` is
/// `jpg`), lower-cased, else `bin`. Never a path, never empty.
pub fn sanitize_ext(ext: &str) -> &'static str {
    let clean: String = ext
        .trim()
        .trim_start_matches('.')
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    match clean.as_str() {
        "png" => "png",
        "gif" => "gif",
        "jpg" | "jpeg" => "jpg",
        "svg" => "svg",
        "bmp" => "bmp",
        "webp" => "webp",
        "tif" | "tiff" => "tiff",
        "ico" => "ico",
        _ => "bin",
    }
}

/// Whether `dir` lies under a `.keitora` folder (any case).
fn under_keitora_home(dir: &Path) -> bool {
    dir.components().any(|c| {
        c.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(".keitora")
    })
}

/// A name nobody else is using: the time, the PID and a counter, in hex.
fn fresh_hex() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or_default();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{nanos:x}{:x}{n:x}", std::process::id())
}

/// Save `bytes` as a new `paste-<hex>.<ext>` in `dir` (created when missing)
/// and return its path. Never overwrites a file; refuses empty bytes and a dir
/// under `.keitora`.
pub fn save_clip_image(dir: &Path, bytes: &[u8], ext: &str) -> std::io::Result<PathBuf> {
    if bytes.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty image",
        ));
    }
    if under_keitora_home(dir) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "clip images are never saved under .keitora",
        ));
    }
    std::fs::create_dir_all(dir)?;
    let ext = sanitize_ext(ext);
    loop {
        let path = dir.join(format!("{PREFIX}{}.{ext}", fresh_hex()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                f.write_all(bytes)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Whether a file name is one [`save_clip_image`] wrote.
fn is_clip_file(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|rest| rest.rsplit_once('.'))
        .is_some_and(|(hex, ext)| {
            !hex.is_empty()
                && hex.chars().all(|c| c.is_ascii_hexdigit())
                && sanitize_ext(ext) == ext
        })
}

/// What a cleanup removed.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CleanupReport {
    pub removed: usize,
    pub kept: usize,
}

/// Remove clip files older than `max_age` at `now`, then the oldest until at
/// most `max_files` are left. Only files [`save_clip_image`] names are
/// touched; a missing dir is nothing to clean.
pub fn cleanup_clip_dir(
    dir: &Path,
    now: SystemTime,
    max_age: Duration,
    max_files: usize,
) -> std::io::Result<CleanupReport> {
    let entries = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(CleanupReport::default()),
        Err(e) => return Err(e),
    };
    let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || !is_clip_file(&name) {
            continue;
        }
        files.push((meta.modified().unwrap_or(now), entry.path()));
    }
    let mut report = CleanupReport::default();
    let remove = |path: &Path, report: &mut CleanupReport| {
        if std::fs::remove_file(path).is_ok() {
            report.removed += 1;
        }
    };
    let mut fresh: Vec<(SystemTime, PathBuf)> = Vec::new();
    for (modified, path) in files {
        let age = now.duration_since(modified).unwrap_or_default();
        if age > max_age {
            remove(&path, &mut report);
        } else {
            fresh.push((modified, path));
        }
    }
    // Newest first; everything past the cap goes.
    fresh.sort_by_key(|f| std::cmp::Reverse(f.0));
    for (_, path) in fresh.iter().skip(max_files) {
        remove(path, &mut report);
    }
    report.kept = fresh.len().min(max_files);
    Ok(report)
}

/// What a paste chord takes from the clipboard: its text, its first image
/// (extension and bytes) and any copied file paths.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ClipboardContent {
    pub text: String,
    pub image: Option<(String, Vec<u8>)>,
    pub paths: Vec<String>,
}

/// What to do with the clipboard on paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PastePlan {
    /// Paste this text.
    Text(String),
    /// Save the image as a clip file, then paste its quoted path.
    SaveImage { ext: String, bytes: Vec<u8> },
    /// Nothing to paste.
    Nothing,
}

/// Text wins; with no text, an image is saved and its path pasted; with
/// neither, copied files paste as their quoted paths (as a drop would).
pub fn paste_plan(c: ClipboardContent) -> PastePlan {
    if !c.text.is_empty() {
        return PastePlan::Text(c.text);
    }
    if let Some((ext, bytes)) = c.image.filter(|(_, b)| !b.is_empty()) {
        return PastePlan::SaveImage { ext, bytes };
    }
    let paths = crate::file_drop::injection_text_for_paths(&c.paths);
    if paths.is_empty() {
        PastePlan::Nothing
    } else {
        PastePlan::Text(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_age(path: &Path, now: SystemTime, age: Duration) {
        let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        f.set_modified(now - age).unwrap();
    }

    #[test]
    fn the_clip_root_is_under_the_app_temp_folder() {
        let root = clip_root();
        assert!(root.ends_with(Path::new("keitora").join("clip")));
        assert!(!under_keitora_home(&root));
    }

    #[test]
    fn extensions_are_sanitised_to_known_image_types() {
        assert_eq!(sanitize_ext("png"), "png");
        assert_eq!(sanitize_ext(".PNG"), "png");
        assert_eq!(sanitize_ext("jpeg"), "jpg");
        assert_eq!(sanitize_ext(" Gif "), "gif");
        assert_eq!(sanitize_ext("svg"), "svg");
        assert_eq!(sanitize_ext("bmp"), "bmp");
        assert_eq!(sanitize_ext(r"..\..\evil.exe"), "bin");
        assert_eq!(sanitize_ext("p/n/g"), "png");
        assert_eq!(sanitize_ext("exe"), "bin");
        assert_eq!(sanitize_ext(""), "bin");
    }

    #[test]
    fn save_writes_a_new_file_in_its_own_format() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip");
        let a = save_clip_image(&clip, b"\x89PNG", "PNG").unwrap();
        let b = save_clip_image(&clip, b"GIF89a", "gif").unwrap();
        assert_ne!(a, b);
        assert_eq!(a.parent(), Some(clip.as_path()));
        let name = a.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("paste-") && name.ends_with(".png"),
            "{name}"
        );
        assert!(is_clip_file(&name));
        assert_eq!(std::fs::read(&a).unwrap(), b"\x89PNG");
        assert_eq!(b.extension().unwrap(), "gif");
        // The saved path is ready to paste.
        let text = crate::file_drop::injection_text_for_paths(&[a.to_string_lossy()]);
        assert!(text.ends_with(".png ") && !text.contains('\n'));
    }

    #[test]
    fn save_refuses_empty_bytes_and_a_keitora_dir() {
        let dir = tempfile::tempdir().unwrap();
        assert!(save_clip_image(dir.path(), b"", "png").is_err());
        let bad = dir.path().join(".Keitora").join("clip");
        let err = save_clip_image(&bad, b"x", "png").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(!bad.exists());
    }

    #[test]
    fn cleanup_removes_old_files_and_caps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let mut paths = Vec::new();
        for i in 0..6u64 {
            let p = save_clip_image(dir.path(), b"x", "png").unwrap();
            set_age(&p, now, Duration::from_secs(60 * (i + 1)));
            paths.push(p);
        }
        let stale = save_clip_image(dir.path(), b"x", "png").unwrap();
        set_age(&stale, now, CLIP_MAX_AGE + Duration::from_secs(1));
        // Not ours: never touched, however old.
        let foreign = dir.path().join("notes.txt");
        std::fs::write(&foreign, b"keep").unwrap();
        set_age(&foreign, now, CLIP_MAX_AGE * 10);
        let report = cleanup_clip_dir(dir.path(), now, CLIP_MAX_AGE, 4).unwrap();
        assert_eq!(
            report,
            CleanupReport {
                removed: 3,
                kept: 4
            }
        );
        assert!(!stale.exists());
        // The four newest stay; the two oldest go.
        for (i, p) in paths.iter().enumerate() {
            assert_eq!(p.exists(), i < 4, "{i}");
        }
        assert!(foreign.exists());
    }

    #[test]
    fn cleanup_of_a_missing_dir_is_a_no_op() {
        let dir = tempfile::tempdir().unwrap();
        let report = cleanup_clip_dir(
            &dir.path().join("missing"),
            SystemTime::now(),
            CLIP_MAX_AGE,
            CLIP_MAX_FILES,
        )
        .unwrap();
        assert_eq!(report, CleanupReport::default());
    }

    #[test]
    fn only_files_save_names_count_as_clip_files() {
        assert!(is_clip_file("paste-1a2b.png"));
        assert!(!is_clip_file("paste-.png"));
        assert!(!is_clip_file("paste-xyz.png"));
        assert!(!is_clip_file("paste-1a2b.exe"));
        assert!(!is_clip_file("shot-1a2b.png"));
        assert!(!is_clip_file("paste-1a2b"));
    }
    #[test]
    fn text_wins_then_an_image_then_file_paths() {
        let img = Some(("png".to_string(), vec![1, 2, 3]));
        let paths = vec![r"C:\Users\x\my file.txt".to_string(), r"D:\a.txt".into()];
        let all = ClipboardContent {
            text: "hi".into(),
            image: img.clone(),
            paths: paths.clone(),
        };
        assert_eq!(paste_plan(all), PastePlan::Text("hi".into()));
        let no_text = ClipboardContent {
            image: img,
            paths: paths.clone(),
            ..ClipboardContent::default()
        };
        assert_eq!(
            paste_plan(no_text),
            PastePlan::SaveImage {
                ext: "png".into(),
                bytes: vec![1, 2, 3]
            }
        );
        let files = ClipboardContent {
            image: Some(("png".into(), Vec::new())),
            paths,
            ..ClipboardContent::default()
        };
        assert_eq!(
            paste_plan(files),
            PastePlan::Text(if cfg!(unix) {
                r"'C:'\\'Users'\\'x'\\'my file.txt' 'D:'\\'a.txt' ".into()
            } else {
                r#""C:\Users\x\my file.txt" D:\a.txt "#.into()
            })
        );
        assert_eq!(paste_plan(ClipboardContent::default()), PastePlan::Nothing);
    }
}
