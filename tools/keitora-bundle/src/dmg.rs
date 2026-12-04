//! The macOS disk image: the app beside an Applications link, under the app's icon, made
//! with `hdiutil` alone. The one image attached here is attached at a private mount point,
//! and the one detached is the device that attach reported, only while it is still mounted
//! there. No other disk is listed, named or touched, and nothing is ever forced.
//! Built on every host; the commands only run on macOS.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use crate::cmd::output;
use crate::plan;

/// The writable image the finished one is converted from.
pub const RW_NAME: &str = "Keitora-rw.dmg";
/// The finished image.
pub const DMG_NAME: &str = "Keitora.dmg";
/// How often a detach is tried, and the wait between tries (the Finder or Spotlight may
/// still be reading the volume).
const DETACH_TRIES: u32 = 3;
const DETACH_WAIT: Duration = Duration::from_secs(2);

/// Make the disk image of `app` in `out_dir`, with `icns` as its volume icon, signed with
/// `identity` when there is one. Its path.
pub fn make(
    app: &Path,
    icns: &Path,
    out_dir: &Path,
    identity: Option<&str>,
) -> Result<PathBuf, String> {
    let stage = out_dir.join("dmg-stage");
    let rw = out_dir.join(RW_NAME);
    let dmg = out_dir.join(DMG_NAME);
    fill_stage(app, &stage)?;
    output(Command::new("hdiutil").args(create_args(&stage, &rw)))?;
    with_attached(&rw, false, |mount| set_icon(icns, mount))?;
    output(Command::new("hdiutil").args(convert_args(&rw, &dmg)))?;
    std::fs::remove_file(&rw).map_err(|e| format!("{}: {e}", rw.display()))?;
    std::fs::remove_dir_all(&stage).map_err(|e| format!("{}: {e}", stage.display()))?;
    if let Some(identity) = identity {
        output(Command::new("codesign").args(sign_args(identity, &dmg)))?;
    }
    Ok(dmg)
}

/// What the volume shows: the app and the link to drag it onto.
pub fn stage_names() -> [String; 2] {
    [
        format!("{}.app", plan::PRODUCT_NAME),
        "Applications".to_string(),
    ]
}

/// A fresh `stage` folder holding [`stage_names`]. `ditto` keeps the app's links, modes,
/// extended attributes and signature.
fn fill_stage(app: &Path, stage: &Path) -> Result<(), String> {
    fresh(stage)?;
    let [copy, link] = stage_names();
    output(Command::new("ditto").arg(app).arg(stage.join(copy)))?;
    output(
        Command::new("ln")
            .args(["-s", "/Applications"])
            .arg(stage.join(link)),
    )?;
    Ok(())
}

/// Empty `dir`, then make it.
fn fresh(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| format!("clear {}: {e}", dir.display()))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("make {}: {e}", dir.display()))
}

/// Give the volume at `mount` the icon `icns`. Without `SetFile` (an Xcode tool) the icon
/// file is there but not shown.
fn set_icon(icns: &Path, mount: &Path) -> Result<(), String> {
    std::fs::copy(icns, mount.join(".VolumeIcon.icns"))
        .map_err(|e| format!("copy the volume icon: {e}"))?;
    match output(Command::new("xcrun").args(["--find", "SetFile"])) {
        Ok(tool) => output(Command::new(tool.trim()).args(["-a", "C"]).arg(mount)).map(drop),
        Err(_) => {
            println!("keitora-bundle: note: no SetFile here, so the volume shows no icon");
            Ok(())
        }
    }
}

/// `words`, then `paths`.
fn args(words: &[&str], paths: &[&Path]) -> Vec<OsString> {
    let words = words.iter().map(OsString::from);
    words
        .chain(paths.iter().map(|p| p.as_os_str().to_owned()))
        .collect()
}

/// Make a writable image of `stage` at `rw`.
pub fn create_args(stage: &Path, rw: &Path) -> Vec<OsString> {
    let mut a = args(
        &["create", "-volname", plan::PRODUCT_NAME, "-srcfolder"],
        &[stage],
    );
    a.extend(args(&["-fs", "HFS+", "-format", "UDRW", "-ov"], &[rw]));
    a
}

/// Attach `image` at `mount` alone: not in `/Volumes`, not in the Finder, opening nothing.
pub fn attach_args(image: &Path, mount: &Path, read_only: bool) -> Vec<OsString> {
    let access: &[&str] = if read_only {
        &["-readonly"]
    } else {
        &["-noverify"]
    };
    let mut a = args(&["attach", "-nobrowse", "-noautoopen"], &[]);
    a.extend(args(access, &[]));
    a.extend(args(&["-mountpoint"], &[mount, image]));
    a
}

/// Detach `device` (the one an attach of ours reported), never forced.
pub fn detach_args(device: &str) -> Vec<OsString> {
    args(&["detach", device], &[])
}

/// Make the compressed, read-only image `dmg` from `rw`.
pub fn convert_args(rw: &Path, dmg: &Path) -> Vec<OsString> {
    let mut a = args(&["convert"], &[rw]);
    a.extend(args(&["-format", "UDZO", "-ov", "-o"], &[dmg]));
    a
}

fn sign_args(identity: &str, dmg: &Path) -> Vec<OsString> {
    args(&["--force", "--sign", identity, "--timestamp"], &[dmg])
}

/// The device `hdiutil attach` reports mounted at `mount` (tab-separated lines: the device,
/// what it holds, where it is mounted).
pub fn attached_device(report: &str, mount: &Path) -> Option<String> {
    report.lines().find_map(|line| {
        let mut columns = line.split('\t').map(str::trim);
        let device = columns.next().filter(|d| d.starts_with("/dev/disk"))?;
        let at = columns.next_back()?;
        (Path::new(at) == mount).then(|| device.to_string())
    })
}

/// Attach `image` at a private mount point, run `work` on it, and detach that image again
/// whatever `work` did. The first failure is returned.
///
/// The mount point is a new folder in the user's temp folder: macOS lets a user mount only on
/// a folder they own, which one on an external disk (as the build's may be) often isn't.
pub fn with_attached<T>(
    image: &Path,
    read_only: bool,
    work: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    static MADE: AtomicU32 = AtomicU32::new(0);
    let mount = std::env::temp_dir().join(format!(
        "keitora-dmg-{}-{}",
        std::process::id(),
        MADE.fetch_add(1, Ordering::Relaxed)
    ));
    with_attached_at(image, &mount, read_only, work)
}

/// [`with_attached`] at `mount`, which must not exist yet.
fn with_attached_at<T>(
    image: &Path,
    mount: &Path,
    read_only: bool,
    work: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    std::fs::create_dir(mount)
        .map_err(|e| format!("make the mount point {}: {e}", mount.display()))?;
    // As `hdiutil` reports it: with no links.
    let mount = std::fs::canonicalize(mount).map_err(|e| e.to_string())?;
    let report = output(Command::new("hdiutil").args(attach_args(image, &mount, read_only)))
        .inspect_err(|_| {
            let _ = std::fs::remove_dir(&mount);
        })?;
    let device = attached_device(&report, &mount).ok_or_else(|| {
        format!(
            "{} was attached, but not at {}; detach it by hand:\n{report}",
            image.display(),
            mount.display()
        )
    })?;
    let mut attached = Attached {
        device,
        mount,
        done: false,
    };
    let worked = work(&attached.mount);
    let detached = attached.detach();
    if detached.is_ok() {
        // Only an empty folder goes: nothing is mounted on it now.
        let _ = std::fs::remove_dir(&attached.mount);
    }
    let value = worked?;
    detached?;
    Ok(value)
}

/// An image attached by [`with_attached`], detached on a panic too.
struct Attached {
    device: String,
    mount: PathBuf,
    done: bool,
}

impl Attached {
    /// Detach the image while its device is still the one mounted at our mount point.
    fn detach(&mut self) -> Result<(), String> {
        self.done = true;
        let mut last = String::new();
        for attempt in 0..DETACH_TRIES {
            if attempt > 0 {
                std::thread::sleep(DETACH_WAIT);
            }
            if !self.still_ours() {
                return Err(format!(
                    "{} is no longer mounted at {}, so it is left alone {last}",
                    self.device,
                    self.mount.display()
                ));
            }
            match output(Command::new("hdiutil").args(detach_args(&self.device))) {
                Ok(_) => return Ok(()),
                Err(e) => last = e,
            }
        }
        Err(format!("couldn't detach {}: {last}", self.device))
    }

    fn still_ours(&self) -> bool {
        output(
            Command::new("/usr/bin/stat")
                .args(["-f", "%Sd"])
                .arg(&self.mount),
        )
        .is_ok_and(|name| self.device == format!("/dev/{}", name.trim()))
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(a: Vec<OsString>) -> Vec<String> {
        a.into_iter().map(|w| w.into_string().unwrap()).collect()
    }

    #[test]
    fn the_stage_holds_the_app_and_an_applications_link() {
        assert_eq!(stage_names(), ["Keitora.app", "Applications"]);
    }

    #[test]
    fn create_args_name_the_volume_and_format() {
        assert_eq!(
            words(create_args(Path::new("o/stage"), Path::new("o/rw.dmg"))),
            [
                "create",
                "-volname",
                "Keitora",
                "-srcfolder",
                "o/stage",
                "-fs",
                "HFS+",
                "-format",
                "UDRW",
                "-ov",
                "o/rw.dmg"
            ]
        );
    }

    #[test]
    fn attach_args_use_a_private_mount_point_and_nobrowse() {
        let attach = |ro| words(attach_args(Path::new("o/rw.dmg"), Path::new("o/mount"), ro));
        assert_eq!(
            attach(false),
            [
                "attach",
                "-nobrowse",
                "-noautoopen",
                "-noverify",
                "-mountpoint",
                "o/mount",
                "o/rw.dmg"
            ]
        );
        assert!(attach(true).contains(&"-readonly".to_string()));
        for ro in [true, false] {
            assert!(!attach(ro).iter().any(|w| w.contains("/Volumes")));
        }
    }

    #[test]
    fn detach_args_name_only_the_device_and_never_force() {
        assert_eq!(
            words(detach_args("/dev/disk9s1")),
            ["detach", "/dev/disk9s1"]
        );
    }

    #[test]
    fn convert_args_make_a_compressed_image() {
        assert_eq!(
            words(convert_args(Path::new("o/rw.dmg"), Path::new("o/k.dmg"))),
            ["convert", "o/rw.dmg", "-format", "UDZO", "-ov", "-o", "o/k.dmg"]
        );
    }

    #[test]
    fn a_signed_image_is_timestamped() {
        assert_eq!(
            words(sign_args("Example Identity", Path::new("o/k.dmg"))),
            [
                "--force",
                "--sign",
                "Example Identity",
                "--timestamp",
                "o/k.dmg"
            ]
        );
    }

    /// Only the line mounted at our own mount point gives a device: another image's, and a
    /// mount point that only starts like ours, never do.
    #[test]
    fn the_device_is_the_one_reported_at_our_mount_point() {
        let mount = Path::new("/private/tmp/a b/mount");
        let report = "/dev/disk8          \tGUID_partition_scheme          \t\n\
                      /dev/disk8s1        \tApple_HFS                      \t/Volumes/Other\n\
                      /dev/disk9s1        \tApple_HFS                      \t/private/tmp/a b/mount 1\n\
                      /dev/disk9s2        \tApple_HFS                      \t/private/tmp/a b/mount\n";
        assert_eq!(
            attached_device(report, mount).as_deref(),
            Some("/dev/disk9s2")
        );
        assert_eq!(attached_device("", mount), None);
        assert_eq!(
            attached_device("/dev/disk8s1\tApple_HFS\t/Volumes/Other\n", mount),
            None
        );
        assert_eq!(
            attached_device("expected CRC\tx\t/private/tmp/a b/mount\n", mount),
            None
        );
    }

    /// A mount point that exists already is refused before anything is attached.
    #[test]
    fn an_existing_mount_point_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("kept"), "x").unwrap();
        let e =
            with_attached_at(&tmp.path().join("no.dmg"), tmp.path(), true, |_| Ok(())).unwrap_err();
        assert!(e.contains("make the mount point"), "{e}");
        assert!(tmp.path().join("kept").is_file());
    }

    /// Makes, checks and attaches a real image in a temp folder; run by hand.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "runs hdiutil; its only mounts are inside its own temp folder"]
    fn makes_a_real_dmg_in_a_temp_folder() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let app = root.join("Tiny.app");
        let exe = app.join("Contents/MacOS/keitora-app");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(app.join("Contents/Info.plist"), "<plist/>").unwrap();
        let icns = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/icons/icon.icns");

        let dmg = make(&app, &icns, &root, None).unwrap();
        assert_eq!(dmg, root.join("Keitora.dmg"));
        output(Command::new("hdiutil").arg("verify").arg(&dmg)).unwrap();
        let info = output(Command::new("hdiutil").arg("imageinfo").arg(&dmg)).unwrap();
        assert!(info.contains("UDZO"), "{info}");
        with_attached(&dmg, true, |at| {
            assert_eq!(
                std::fs::read_link(at.join("Applications")).unwrap(),
                Path::new("/Applications")
            );
            let exe = at.join("Keitora.app/Contents/MacOS/keitora-app");
            assert!(plan::is_runnable(&exe));
            assert!(at.join(".VolumeIcon.icns").is_file());
            Ok(())
        })
        .unwrap();
        // A failing step still detaches the image, and its own error is the one returned.
        let failed = with_attached(&dmg, true, |_| Err::<(), _>("no".to_string()));
        assert_eq!(failed, Err("no".to_string()));
        let mounts = output(&mut Command::new("mount")).unwrap();
        assert!(
            !mounts.contains(&format!("keitora-dmg-{}-", std::process::id())),
            "{mounts}"
        );
        assert!(!root.join(RW_NAME).exists());
    }
}
