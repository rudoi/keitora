//! Replacing the macOS app bundle with a verified update.
//!
//! The update is `Keitora.app.tar.gz`: one root folder (the bundle) holding everything
//! shipped together (the app, and the managed server and its files once the app bundles them).
//! It is extracted next to the installed bundle (same volume, so the swap is a rename), its
//! root component stripped, with every path checked to stay inside (no absolute paths, no `..`,
//! links that only point down from their own folder, so no chain of them can climb out; no hard
//! links or devices). The staged bundle must be
//! **whole**: the files in [`REQUIRED`] (the terminal helper among them) and every file the installed bundle has in
//! `Contents/MacOS` and in the bundled server's `Contents/Resources/herdr` (so an update can never
//! drop the server the app runs). The programs in it must be files that can run
//! ([`EXECUTABLE`] and whatever the installed bundle has in `Contents/MacOS`). Then the two are
//! swapped (`renamex_np(RENAME_SWAP)` on macOS; elsewhere, and as its fallback, two renames
//! with the old bundle restored when the second fails) and the old one is removed.
//!
//! The logic is platform-neutral and tested on every OS; only the atomic swap and the
//! permission bits are macOS's.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::UpdateError;

/// What every app bundle holds.
pub const REQUIRED: &[&str] = &[
    "Contents/Info.plist",
    "Contents/MacOS/keitora-app",
    "Contents/Resources/herdr/keitora-herdr",
];
/// The programs an update must be able to run.
pub const EXECUTABLE: &[&str] = &[
    "Contents/MacOS/keitora-app",
    "Contents/Resources/herdr/keitora-herdr",
];
/// Where a bundle keeps its programs.
const PROGRAMS_DIR: &str = "Contents/MacOS";
/// Where a bundle keeps its bundled keitora-herdr (and that build's `build-fingerprint`).
pub const HERDR_DIR: &str = "Contents/Resources/herdr";
/// The folders whose every installed file an update must carry: the app's executables and the
/// bundled keitora-herdr's folder.
const KEPT_DIRS: [&str; 2] = [PROGRAMS_DIR, HERDR_DIR];

/// The bundle `exe` runs from (`<X>.app/Contents/MacOS/<exe>` → `<X>.app`).
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let named = |p: &Path, n: &str| p.file_name().is_some_and(|f| f == n);
    let is_app = bundle.extension().is_some_and(|e| e == "app");
    (named(macos, "MacOS") && named(contents, "Contents") && is_app).then(|| bundle.to_path_buf())
}

/// Refuse a bundle the app can't replace itself in: one on a mounted disk image or a
/// translocated copy (Gatekeeper's read-only, randomized location).
pub fn check_location(bundle: &Path) -> Result<(), UpdateError> {
    let s = bundle.to_string_lossy();
    if s.starts_with("/Volumes/") || s.contains("/AppTranslocation/") {
        Err(UpdateError::Location)
    } else {
        Ok(())
    }
}

/// Where the update for `installed` is staged: a hidden sibling.
pub fn staging_path(installed: &Path) -> PathBuf {
    let name = installed
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    installed.with_file_name(format!(".{name}.update"))
}

/// Extract the update archive at `archive` as the bundle at `staged` (which must not exist),
/// then check it is whole against `installed`.
pub fn stage(archive: &Path, staged: &Path, installed: &Path) -> Result<(), UpdateError> {
    let result = extract(archive, staged).and_then(|()| check_whole(staged, installed));
    if result.is_err() {
        let _ = fs::remove_dir_all(staged);
    }
    result
}

/// Swap the staged bundle into `installed`'s place and remove the old one.
pub fn swap(installed: &Path, staged: &Path) -> Result<(), UpdateError> {
    // After a swap `staged` holds the old bundle.
    if !atomic_swap(installed, staged)? {
        let old = installed.with_file_name(format!(
            "{}.old",
            staged.file_name().unwrap_or_default().to_string_lossy()
        ));
        let _ = fs::remove_dir_all(&old);
        fs::rename(installed, &old).map_err(located)?;
        if let Err(e) = fs::rename(staged, installed) {
            // Put the old bundle back.
            let _ = fs::rename(&old, installed);
            return Err(located(e));
        }
        fs::rename(&old, staged).map_err(located)?;
    }
    let _ = fs::remove_dir_all(staged);
    Ok(())
}

#[cfg(target_os = "macos")]
fn atomic_swap(a: &Path, b: &Path) -> Result<bool, UpdateError> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|e| io_err(e.to_string()));
    let (from, to) = (c(b)?, c(a)?);
    // SAFETY: both are valid NUL-terminated paths that outlive the call.
    let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) };
    if rc == 0 {
        return Ok(true);
    }
    let e = io::Error::last_os_error();
    match e.kind() {
        io::ErrorKind::PermissionDenied => Err(UpdateError::Location),
        // The volume doesn't support swapping: fall back to renames.
        _ => Ok(false),
    }
}

#[cfg(not(target_os = "macos"))]
fn atomic_swap(_: &Path, _: &Path) -> Result<bool, UpdateError> {
    Ok(false)
}

fn extract(archive: &Path, staged: &Path) -> Result<(), UpdateError> {
    let file = fs::File::open(archive).map_err(|e| io_err(e.to_string()))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    fs::create_dir(staged).map_err(located)?;
    let mut root: Option<std::ffi::OsString> = None;
    let entries = tar.entries().map_err(bad_archive)?;
    for entry in entries {
        let mut entry = entry.map_err(bad_archive)?;
        let path = entry.path().map_err(bad_archive)?.into_owned();
        let mut parts = path.components().filter(|c| *c != Component::CurDir);
        let Some(Component::Normal(first)) = parts.next() else {
            return Err(unsafe_path(&path));
        };
        match &root {
            None => root = Some(first.to_owned()),
            Some(r) if r == first => {}
            Some(_) => return Err(unreadable("the archive has more than one root")),
        }
        let mut rel = PathBuf::new();
        for c in parts {
            match c {
                Component::Normal(n) => rel.push(n),
                _ => return Err(unsafe_path(&path)),
            }
        }
        use tar::EntryType as T;
        match entry.header().entry_type() {
            T::Directory | T::Regular | T::Continuous => {}
            T::Symlink => {
                let target = entry
                    .link_name()
                    .map_err(bad_archive)?
                    .ok_or_else(|| unsafe_path(&path))?;
                if !link_points_down(&target) {
                    return Err(unsafe_path(&path));
                }
            }
            T::XGlobalHeader | T::XHeader => continue,
            _ => return Err(unsafe_path(&path)),
        }
        if rel.as_os_str().is_empty() {
            continue; // The root folder itself.
        }
        let dest = staged.join(&rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(located)?;
        }
        entry.set_preserve_permissions(true);
        entry.unpack(&dest).map_err(bad_archive)?;
    }
    if root.is_none() {
        return Err(unreadable("the archive is empty"));
    }
    touch(staged);
    Ok(())
}

/// Whether a link's `target` only points down from the link's own folder (relative, no `..`):
/// such links, however chained, can't lead out of the bundle.
fn link_points_down(target: &Path) -> bool {
    target
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// The staged bundle holds [`REQUIRED`] and every file in `installed`'s [`KEPT_DIRS`].
fn check_whole(staged: &Path, installed: &Path) -> Result<(), UpdateError> {
    let mut need: Vec<PathBuf> = REQUIRED.iter().map(PathBuf::from).collect();
    for kept in KEPT_DIRS {
        if let Ok(dir) = fs::read_dir(installed.join(kept)) {
            need.extend(dir.flatten().map(|e| Path::new(kept).join(e.file_name())));
        }
    }
    match need.iter().find(|p| !staged.join(p).exists()) {
        Some(missing) => Err(unreadable(&format!(
            "the update has no {}",
            missing.display()
        ))),
        None => check_executable(staged, installed),
    }
}

/// The staged bundle's programs are files with an execute bit.
#[cfg(unix)]
fn check_executable(staged: &Path, installed: &Path) -> Result<(), UpdateError> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut need: Vec<PathBuf> = EXECUTABLE.iter().map(PathBuf::from).collect();
    if let Ok(dir) = fs::read_dir(installed.join(PROGRAMS_DIR)) {
        need.extend(
            dir.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| Path::new(PROGRAMS_DIR).join(e.file_name())),
        );
    }
    let runs = |p: &PathBuf| {
        fs::metadata(staged.join(p))
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    match need.iter().find(|p| !runs(p)) {
        Some(p) => Err(unreadable(&format!(
            "the update has a non-runnable {}",
            p.display()
        ))),
        None => Ok(()),
    }
}

/// Only Unix files have an execute bit.
#[cfg(not(unix))]
fn check_executable(_: &Path, _: &Path) -> Result<(), UpdateError> {
    Ok(())
}

/// Mark the bundle changed, so Launch Services reads it afresh.
#[cfg(unix)]
fn touch(bundle: &Path) {
    if let Ok(f) = fs::File::open(bundle) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}
#[cfg(not(unix))]
fn touch(_: &Path) {}

fn located(e: io::Error) -> UpdateError {
    if e.kind() == io::ErrorKind::PermissionDenied {
        UpdateError::Location
    } else {
        io_err(e.to_string())
    }
}

fn io_err(why: String) -> UpdateError {
    UpdateError::Io(why)
}

fn unreadable(why: &str) -> UpdateError {
    UpdateError::Unreadable(why.to_string())
}

fn bad_archive(e: io::Error) -> UpdateError {
    unreadable(&format!("the update archive: {e}"))
}

fn unsafe_path(p: &Path) -> UpdateError {
    unreadable(&format!(
        "the update archive holds an unsafe path {}",
        p.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An archive entry: (path, Some(contents)) for a file, (path, None) for a folder.
    type Entry<'a> = (&'a str, Option<&'a [u8]>);

    /// A `.tar.gz` of `entries`, every one runnable.
    fn archive(dir: &Path, entries: &[Entry]) -> PathBuf {
        let entries: Vec<_> = entries.iter().map(|(n, b)| (*n, *b, 0o755)).collect();
        archive_with_modes(dir, &entries)
    }

    /// A `.tar.gz` of `entries`, each with its file mode.
    fn archive_with_modes(dir: &Path, entries: &[(&str, Option<&[u8]>, u32)]) -> PathBuf {
        let path = dir.join("Keitora.app.tar.gz");
        let gz = flate2::write::GzEncoder::new(
            fs::File::create(&path).unwrap(),
            flate2::Compression::fast(),
        );
        let mut tar = tar::Builder::new(gz);
        for (name, body, mode) in entries {
            let mut h = tar::Header::new_gnu();
            match body {
                Some(b) => {
                    h.set_entry_type(tar::EntryType::Regular);
                    h.set_size(b.len() as u64);
                    h.set_mode(*mode);
                    write_name(&mut h, name);
                    h.set_cksum();
                    tar.append(&h, *b).unwrap();
                }
                None => {
                    h.set_entry_type(tar::EntryType::Directory);
                    h.set_size(0);
                    h.set_mode(0o755);
                    write_name(&mut h, name);
                    h.set_cksum();
                    tar.append(&h, &[][..]).unwrap();
                }
            }
        }
        tar.into_inner().unwrap().finish().unwrap();
        path
    }

    /// Write the name raw, so tests can build archives `tar::Builder` would refuse.
    fn write_name(h: &mut tar::Header, name: &str) {
        let field = &mut h.as_old_mut().name;
        field.fill(0);
        field[..name.len()].copy_from_slice(name.as_bytes());
    }

    fn symlink_archive(dir: &Path, link: &str, target: &str) -> PathBuf {
        let path = dir.join("Keitora.app.tar.gz");
        let gz = flate2::write::GzEncoder::new(
            fs::File::create(&path).unwrap(),
            flate2::Compression::fast(),
        );
        let mut tar = tar::Builder::new(gz);
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        write_name(&mut h, link);
        h.set_link_name(target).unwrap();
        h.set_cksum();
        tar.append(&h, &[][..]).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        path
    }

    const GOOD: &[Entry] = &[
        ("Keitora.app/", None),
        ("Keitora.app/Contents/Info.plist", Some(b"plist v2")),
        ("Keitora.app/Contents/MacOS/keitora-app", Some(b"app v2")),
        (
            "Keitora.app/Contents/Resources/herdr/keitora-herdr",
            Some(b"server v2"),
        ),
        ("Keitora.app/Contents/Resources/conpty/x.dll", Some(b"dll")),
    ];

    /// An installed bundle with the app and (optionally) the server.
    fn installed(dir: &Path, with_server: bool) -> PathBuf {
        let app = dir.join("Keitora.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(app.join("Contents/Info.plist"), b"plist v1").unwrap();
        fs::write(app.join("Contents/MacOS/keitora-app"), b"app v1").unwrap();
        if with_server {
            fs::create_dir_all(app.join("Contents/Resources/herdr")).unwrap();
            fs::write(
                app.join("Contents/Resources/herdr/keitora-herdr"),
                b"server v1",
            )
            .unwrap();
        }
        app
    }

    #[test]
    fn the_bundle_is_found_from_its_exe() {
        assert_eq!(
            bundle_of(Path::new(
                "/Applications/Keitora.app/Contents/MacOS/keitora-app"
            )),
            Some(PathBuf::from("/Applications/Keitora.app"))
        );
        assert_eq!(bundle_of(Path::new("/usr/local/bin/keitora-app")), None);
        assert_eq!(bundle_of(Path::new("/x/target/release/keitora-app")), None);
    }

    #[test]
    fn disk_images_and_translocated_copies_are_refused() {
        check_location(Path::new("/Applications/Keitora.app")).unwrap();
        check_location(Path::new("/Users/me/Applications/Keitora.app")).unwrap();
        for bad in [
            "/Volumes/Keitora/Keitora.app",
            "/private/var/folders/x/AppTranslocation/y/d/Keitora.app",
        ] {
            assert_eq!(check_location(Path::new(bad)), Err(UpdateError::Location));
        }
    }

    #[test]
    fn an_update_replaces_the_whole_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let app = installed(tmp.path(), true);
        let ar = archive(tmp.path(), GOOD);
        let staged = staging_path(&app);
        assert_eq!(staged, tmp.path().join(".Keitora.app.update"));
        stage(&ar, &staged, &app).unwrap();
        swap(&app, &staged).unwrap();
        let read = |p: &str| fs::read(app.join(p)).unwrap();
        assert_eq!(read("Contents/MacOS/keitora-app"), b"app v2");
        assert_eq!(read("Contents/Resources/herdr/keitora-herdr"), b"server v2");
        assert_eq!(read("Contents/Resources/conpty/x.dll"), b"dll");
        // Only the bundle and the archive remain: no staging or old copy.
        let mut left: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["Keitora.app", "Keitora.app.tar.gz"]);
    }

    #[test]
    fn an_update_missing_a_part_the_installed_bundle_has_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let app = installed(tmp.path(), true);
        // The server is missing.
        let ar = archive(tmp.path(), &[GOOD[0], GOOD[1], GOOD[2]]);
        let staged = staging_path(&app);
        let e = stage(&ar, &staged, &app).unwrap_err();
        assert!(e.to_string().contains("keitora-herdr"), "{e}");
        assert!(!staged.exists());
        assert_eq!(
            fs::read(app.join("Contents/MacOS/keitora-app")).unwrap(),
            b"app v1"
        );
        // Without the app itself, even against a bundle that has only the app.
        let app2 = installed(&tmp.path().join("b"), false);
        let ar = archive(tmp.path(), &[GOOD[0], GOOD[1], GOOD[3]]);
        let e = stage(&ar, &staging_path(&app2), &app2).unwrap_err();
        assert!(e.to_string().contains("keitora-app"), "{e}");
    }

    #[test]
    fn an_update_without_the_helper_is_refused_even_when_none_is_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let app = installed(tmp.path(), false);
        let ar = archive(tmp.path(), &[GOOD[0], GOOD[1], GOOD[2]]);
        let staged = staging_path(&app);
        let e = stage(&ar, &staged, &app).unwrap_err();
        assert!(e.to_string().contains("keitora-herdr"), "{e}");
        assert!(!staged.exists());
    }

    /// Staging [`GOOD`] (and `extra`) with `path` at mode 0644 is refused, naming it, and
    /// leaves nothing staged.
    #[cfg(unix)]
    fn assert_non_runnable_is_refused(app: &Path, extra: Option<&str>, path: &str) {
        let full = |p: &str| format!("Keitora.app/{p}");
        let extra = extra.map(full);
        let mut entries: Vec<_> = GOOD
            .iter()
            .copied()
            .chain(extra.as_deref().map(|p| (p, Some(&b"x"[..]))))
            .map(|(n, b)| (n, b, 0o755))
            .collect();
        let dir = app.parent().unwrap();
        stage(&archive_with_modes(dir, &entries), &staging_path(app), app).unwrap();
        fs::remove_dir_all(staging_path(app)).unwrap();
        let bad = full(path);
        entries.iter_mut().find(|e| e.0 == bad).unwrap().2 = 0o644;
        let e = stage(&archive_with_modes(dir, &entries), &staging_path(app), app).unwrap_err();
        assert!(matches!(e, UpdateError::Unreadable(_)), "{e:?}");
        assert!(
            e.to_string().contains(&format!("non-runnable {path}")),
            "{e}"
        );
        assert!(!staging_path(app).exists());
    }

    #[cfg(unix)]
    #[test]
    fn an_update_whose_app_cannot_run_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let app = installed(tmp.path(), true);
        assert_non_runnable_is_refused(&app, None, "Contents/MacOS/keitora-app");
    }

    #[cfg(unix)]
    #[test]
    fn an_update_whose_helper_cannot_run_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let app = installed(tmp.path(), false);
        assert_non_runnable_is_refused(&app, None, "Contents/Resources/herdr/keitora-herdr");
    }

    #[cfg(unix)]
    #[test]
    fn a_non_runnable_extra_file_in_macos_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let app = installed(tmp.path(), true);
        let cli = "Contents/MacOS/keitora";
        fs::write(app.join(cli), b"cli v1").unwrap();
        assert_non_runnable_is_refused(&app, Some(cli), cli);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_where_a_program_belongs_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let app = installed(tmp.path(), true);
        let folder = ("Keitora.app/Contents/MacOS/keitora-app/", None);
        let ar = archive(tmp.path(), &[GOOD[0], GOOD[1], folder, GOOD[3]]);
        let e = stage(&ar, &staging_path(&app), &app).unwrap_err();
        assert!(e.to_string().contains("non-runnable"), "{e}");
    }

    #[test]
    fn unsafe_archives_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let app = installed(tmp.path(), false);
        let cases: &[&[Entry]] = &[
            &[("Keitora.app/../../evil", Some(b"x"))],
            &[("/etc/evil", Some(b"x"))],
            &[
                ("Keitora.app/Contents/Info.plist", Some(b"x")),
                ("Other.app/Contents/Info.plist", Some(b"x")),
            ],
            &[],
        ];
        for entries in cases {
            let ar = archive(tmp.path(), entries);
            let staged = staging_path(&app);
            let e = stage(&ar, &staged, &app).unwrap_err();
            assert!(
                matches!(e, UpdateError::Unreadable(_)),
                "{entries:?}: {e:?}"
            );
            assert!(!staged.exists());
            assert!(!tmp.path().parent().unwrap().join("evil").exists());
        }
        for (link, target) in [
            ("Keitora.app/Contents/escape", "../../.."),
            ("Keitora.app/Contents/abs", "/etc/passwd"),
        ] {
            let ar = symlink_archive(tmp.path(), link, target);
            let e = stage(&ar, &staging_path(&app), &app).unwrap_err();
            assert!(e.to_string().contains("unsafe path"), "{target}: {e}");
        }
    }

    #[test]
    fn links_may_only_point_down() {
        // A framework's usual links.
        assert!(link_points_down(Path::new("Versions/A")));
        assert!(link_points_down(Path::new("Versions/Current/X")));
        assert!(link_points_down(Path::new("./A")));
        // Anything climbing, even one level that would stay inside, can be chained out.
        assert!(!link_points_down(Path::new("..")));
        assert!(!link_points_down(Path::new("a/../..")));
        assert!(!link_points_down(Path::new("/etc")));
    }

    #[test]
    fn a_failed_swap_keeps_the_installed_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let app = installed(tmp.path(), false);
        // Nothing staged: the second rename fails and the old bundle is put back.
        let e = swap(&app, &staging_path(&app));
        assert!(e.is_err());
        assert_eq!(
            fs::read(app.join("Contents/MacOS/keitora-app")).unwrap(),
            b"app v1"
        );
    }
}
