//! The managed CLI copy: where it lives per identity, the refresh (into an empty folder,
//! over an older copy, against a locked one, never outside the folder) and what
//! `version_skew` makes of the probe. Temp folders only; the "CLI" is plain test bytes and
//! `--version` a fake, so no process runs.

use keitora_core::health::{version_skew, HealthInputs, Remedy, Severity};

use super::*;

/// Give `p` a fixed modified time, so staleness is deterministic.
fn set_mtime(p: &Path, secs: u64) {
    std::fs::OpenOptions::new()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs))
        .unwrap();
}

/// The file names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

/// A shipped CLI with `bytes`, newer than anything [`set_mtime`] gives an old copy.
fn shipped(tmp: &Path, bytes: &[u8]) -> PathBuf {
    let app = tmp.join("app");
    std::fs::create_dir_all(&app).unwrap();
    let p = app.join("keitora-cli.exe");
    std::fs::write(&p, bytes).unwrap();
    set_mtime(&p, 2_000_000_000);
    p
}

// ── Where the copy lives ────────────────────────────────────────────────────

#[test]
fn only_windows_has_a_managed_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let local = tmp.path().join("local");
    assert_eq!(
        managed_dir(true, Some(local.clone())),
        Some(local.join("Keitora").join("bin")),
        "the install folder, as the brand table names it"
    );
    assert_eq!(managed_dir(false, Some(local)), None, "off Windows");
}

/// No base (a run on a given home, never the user's real one) or a relative one: no managed
/// folder, so such a run never touches the CLI on PATH.
#[test]
fn no_usable_local_app_data_means_no_managed_folder() {
    assert_eq!(managed_dir(true, None), None);
    assert_eq!(managed_dir(true, Some(PathBuf::from("relative"))), None);
}

/// The settings give the base only for a run on the user's real home.
#[test]
fn only_a_run_on_the_real_home_has_a_managed_cli_base() {
    use keitora_core::run::{resolve_with, Guard, OsDirs, RunArgs};
    let tmp = tempfile::tempdir().unwrap();
    let args = RunArgs {
        home_root: Some(tmp.path().join("root")),
        ..RunArgs::default()
    };
    let os = OsDirs {
        data_local: Some(tmp.path().join("local")),
        ..OsDirs::default()
    };
    let given = resolve_with(&args, &|_| None, &os, &[], Guard::Off).unwrap();
    assert_eq!(
        crate::real::HostEnv::from_settings(&given).managed_cli_base,
        None
    );
}

#[test]
fn a_test_build_gets_no_production_parts() {
    // A test build is never an installed one (it ships no CLI beside its exe).
    assert!(CliParts::production(&crate::real::HostEnv::for_tests()).is_none());
}

// ── The refresh ─────────────────────────────────────────────────────────────

#[test]
fn the_copy_lands_in_a_missing_managed_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let bundled = shipped(tmp.path(), b"new cli");
    let dir = tmp.path().join("Keitora").join("bin");
    let target = dir.join(MANAGED_NAME);
    assert_eq!(refresh(Some(&target), &dir, &bundled), Refresh::Refreshed);
    assert_eq!(std::fs::read(&target).unwrap(), b"new cli");
    assert_eq!(names(&dir), [MANAGED_NAME], "no temp or moved-aside files");
    assert_eq!(
        std::fs::read(&bundled).unwrap(),
        b"new cli",
        "the source stays"
    );
}

#[test]
fn an_older_copy_is_replaced_and_a_second_pass_is_fresh() {
    let tmp = tempfile::tempdir().unwrap();
    let bundled = shipped(tmp.path(), b"new cli");
    let dir = tmp.path().join("bin");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join(MANAGED_NAME);
    std::fs::write(&target, b"old cli").unwrap(); // same length, older
    set_mtime(&target, 1_000_000_000);
    assert_eq!(refresh(Some(&target), &dir, &bundled), Refresh::Refreshed);
    assert_eq!(std::fs::read(&target).unwrap(), b"new cli");
    assert_eq!(refresh(Some(&target), &dir, &bundled), Refresh::Fresh);
    assert_eq!(names(&dir), [MANAGED_NAME]);
}

#[test]
fn a_keitora_elsewhere_on_path_is_never_touched() {
    let tmp = tempfile::tempdir().unwrap();
    let bundled = shipped(tmp.path(), b"new cli");
    let dir = tmp.path().join("bin");
    let own = tmp.path().join("own");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(dir.join(MANAGED_NAME), b"old cli").unwrap();
    let users = own.join(MANAGED_NAME);
    std::fs::write(&users, b"mine").unwrap();
    for on_path in [Some(users.as_path()), None] {
        assert_eq!(refresh(on_path, &dir, &bundled), Refresh::NotManaged);
    }
    assert_eq!(std::fs::read(dir.join(MANAGED_NAME)).unwrap(), b"old cli");
    assert_eq!(std::fs::read(&users).unwrap(), b"mine");
    assert_eq!(names(&own), [MANAGED_NAME]);
}

/// A running `keitora.exe` stands in as a plain temp file held open without write or
/// delete sharing: it can be neither replaced nor moved aside, so the refresh fails and
/// leaves the old copy, with no temp file behind.
// Windows only: only a running exe is locked there, and the managed copy is Windows' alone.
#[cfg(windows)]
#[test]
fn a_locked_copy_is_kept_and_nothing_is_left_behind() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;
    let tmp = tempfile::tempdir().unwrap();
    let bundled = shipped(tmp.path(), b"new cli");
    let dir = tmp.path().join("bin");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join(MANAGED_NAME);
    std::fs::write(&target, b"old cli").unwrap();
    set_mtime(&target, 1_000_000_000);
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&target)
        .unwrap();
    let done = refresh(Some(&target), &dir, &bundled);
    assert!(matches!(done, Refresh::Failed(_)), "{done:?}");
    assert_eq!(std::fs::read(&target).unwrap(), b"old cli");
    assert_eq!(names(&dir), [MANAGED_NAME], "no temp file left");
    drop(held);
    // Once it is let go, the next refresh goes through.
    assert_eq!(refresh(Some(&target), &dir, &bundled), Refresh::Refreshed);
    assert_eq!(std::fs::read(&target).unwrap(), b"new cli");
    assert_eq!(names(&dir), [MANAGED_NAME]);
}

/// A managed folder that is a junction is left alone: the copy, its temp file and the
/// sweep would land in the folder it points at.
// Windows only: only a running exe is locked there, and the managed copy is Windows' alone.
#[cfg(windows)]
#[test]
fn a_managed_folder_that_is_a_junction_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let bundled = shipped(tmp.path(), b"new cli");
    let elsewhere = tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join(MANAGED_NAME), b"old cli").unwrap();
    let dir = tmp.path().join("bin");
    junction::create(&elsewhere, &dir).unwrap();
    let target = dir.join(MANAGED_NAME);
    let done = refresh(Some(&target), &dir, &bundled);
    assert!(matches!(done, Refresh::Failed(_)), "{done:?}");
    assert_eq!(names(&elsewhere), [MANAGED_NAME]);
    assert_eq!(
        std::fs::read(elsewhere.join(MANAGED_NAME)).unwrap(),
        b"old cli"
    );
}

// ── The probe and version_skew ──────────────────────────────────────────────

/// `--version` read from the file's bytes (`cli <version>`).
fn version_of(p: &Path) -> Option<String> {
    let text = String::from_utf8(std::fs::read(p).ok()?).ok()?;
    text.strip_prefix("cli ").map(str::to_string)
}

/// What `version_skew` makes of PATH's `keitora` at `on_path`.
fn skew(on_path: &Path, bundled: &Path, managed: &Path) -> Option<(Severity, Option<Remedy>)> {
    let path_cli = probe(on_path, bundled, version_of(bundled), managed, &version_of);
    let inputs = HealthInputs {
        path_cli,
        ..HealthInputs::default()
    };
    version_skew(&inputs).map(|f| (f.severity, f.remedy))
}

#[test]
fn the_fix_is_offered_only_for_a_skewed_managed_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let bundled = shipped(tmp.path(), b"cli 0.6.0");
    let dir = tmp.path().join("bin");
    std::fs::create_dir_all(&dir).unwrap();
    let managed = dir.join(MANAGED_NAME);
    let fix = Some((Severity::Warn, Some(Remedy::RefreshCli)));

    // Older, and stale by its stats.
    std::fs::write(&managed, b"cli 0.5.2").unwrap();
    set_mtime(&managed, 1_000_000_000);
    assert_eq!(skew(&managed, &bundled, &managed), fix);
    // The same version but another build (stale stats): still the fix.
    std::fs::write(&managed, b"cli 0.6.0").unwrap();
    set_mtime(&managed, 1_000_000_000);
    let p = probe(
        &managed,
        &bundled,
        version_of(&bundled),
        &managed,
        &version_of,
    )
    .unwrap();
    assert!(p.managed_stale && p.refreshable, "{p:?}");
    assert_eq!(skew(&managed, &bundled, &managed), fix);
    // Refreshed: no finding.
    assert_eq!(refresh(Some(&managed), &dir, &bundled), Refresh::Refreshed);
    assert_eq!(skew(&managed, &bundled, &managed), None);
    // Newer than the shipped CLI and fresh by its stats: reported, never touched.
    std::fs::write(&managed, b"cli 0.7.0").unwrap();
    set_mtime(&managed, 2_000_000_000);
    assert_eq!(
        skew(&managed, &bundled, &managed),
        Some((Severity::Info, None))
    );
}

#[test]
fn an_older_keitora_that_is_not_the_managed_copy_is_reported_without_the_fix() {
    let tmp = tempfile::tempdir().unwrap();
    let bundled = shipped(tmp.path(), b"cli 0.6.0");
    let managed = tmp.path().join("bin").join(MANAGED_NAME);
    let own = tmp.path().join("own");
    std::fs::create_dir_all(&own).unwrap();
    let users = own.join(MANAGED_NAME);
    std::fs::write(&users, b"cli 0.5.2").unwrap();
    let p = probe(
        &users,
        &bundled,
        version_of(&bundled),
        &managed,
        &version_of,
    )
    .unwrap();
    assert!(!p.refreshable && !p.managed_stale, "{p:?}");
    assert_eq!(
        skew(&users, &bundled, &managed),
        Some((Severity::Warn, None))
    );
}

#[test]
fn a_cargo_build_on_path_or_one_without_a_version_is_never_compared() {
    let tmp = tempfile::tempdir().unwrap();
    let bundled = shipped(tmp.path(), b"cli 0.6.0");
    let managed = tmp.path().join("bin").join(MANAGED_NAME);
    let build = tmp.path().join("target").join("debug");
    std::fs::create_dir_all(&build).unwrap();
    let dev = build.join(MANAGED_NAME);
    std::fs::write(&dev, b"cli 0.1.0").unwrap();
    assert_eq!(skew(&dev, &bundled, &managed), None);
    let silent = tmp.path().join("silent.exe");
    std::fs::write(&silent, b"no version here").unwrap();
    assert_eq!(probe(&silent, &bundled, None, &managed, &version_of), None);
}

#[test]
fn the_probe_runs_when_due_and_again_right_after_a_refresh() {
    let tmp = tempfile::tempdir().unwrap();
    let bundled = shipped(tmp.path(), b"cli 0.6.0");
    let dir = tmp.path().join("bin");
    std::fs::create_dir_all(&dir).unwrap();
    let managed = dir.join(MANAGED_NAME);
    std::fs::write(&managed, b"cli 0.5.2").unwrap();
    set_mtime(&managed, 1_000_000_000);
    let on_path = managed.clone();
    let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&runs);
    let mut cli = CliProbe::new(CliParts {
        dir: dir.clone(),
        bundled: bundled.clone(),
        on_path: Arc::new(move || Some(on_path.clone())),
        version: Arc::new(move |p: &Path| {
            counted.fetch_add(1, Ordering::SeqCst);
            version_of(p)
        }),
        spawn: |job| job(),
        every: Duration::from_secs(60),
    });
    assert_eq!(cli.current(), None, "nothing before the first probe");
    let t0 = Instant::now();
    cli.poll(t0);
    let first = cli.current().unwrap();
    assert_eq!(
        (first.version.as_str(), first.bundled_version.as_deref()),
        ("0.5.2", Some("0.6.0"))
    );
    assert!(first.managed_stale && first.refreshable);
    // Not due yet: no probe.
    let after_first = runs.load(Ordering::SeqCst);
    cli.poll(t0 + Duration::from_secs(1));
    assert_eq!(runs.load(Ordering::SeqCst), after_first);
    // A refresh makes the next poll probe again; the shipped CLI's version is kept.
    assert_eq!(cli.refresh(), Refresh::Refreshed);
    cli.poll(t0 + Duration::from_secs(2));
    assert_eq!(runs.load(Ordering::SeqCst), after_first + 1);
    let again = cli.current().unwrap();
    assert_eq!(again.version, "0.6.0");
    assert!(!again.managed_stale);
}

// ---- The pane mirror ----------------------------------------------------------

/// A fresh home: the CLI is mirrored into the folder with no prompt, and the
/// folder is what the panes' PATH starts with.
#[test]
fn the_pane_mirror_copies_the_cli_into_a_fresh_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let bundled = shipped(tmp.path(), b"new cli");
    let local = tmp.path().join("local");
    let dir = managed_dir(true, Some(local)).unwrap();
    assert_eq!(mirror_for_panes(&dir, &bundled), Some(dir.clone()));
    assert_eq!(std::fs::read(dir.join(MANAGED_NAME)).unwrap(), b"new cli");
    assert_eq!(names(&dir), [MANAGED_NAME], "no temp file left");
}

/// A copy whose stats match the shipped CLI is fresh: a second pass copies nothing (the
/// copy's own bytes, changed behind its back, stay as they are).
#[test]
fn a_fresh_copy_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let bundled = shipped(tmp.path(), b"new cli");
    let dir = tmp.path().join("bin");
    assert_eq!(mirror_for_panes(&dir, &bundled), Some(dir.clone()));
    let target = dir.join(MANAGED_NAME);
    std::fs::write(&target, b"NEW CLI").unwrap();
    set_mtime(&target, 2_000_000_000);
    assert_eq!(mirror_for_panes(&dir, &bundled), Some(dir.clone()));
    assert_eq!(
        std::fs::read(&target).unwrap(),
        b"NEW CLI",
        "not copied again"
    );
}

#[test]
fn a_stale_copy_is_replaced_for_the_panes() {
    let tmp = tempfile::tempdir().unwrap();
    let bundled = shipped(tmp.path(), b"new cli");
    let dir = tmp.path().join("bin");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join(MANAGED_NAME);
    std::fs::write(&target, b"old cli").unwrap();
    set_mtime(&target, 1_000_000_000);
    assert_eq!(mirror_for_panes(&dir, &bundled), Some(dir.clone()));
    assert_eq!(std::fs::read(&target).unwrap(), b"new cli");
    assert_eq!(names(&dir), [MANAGED_NAME]);
}

/// A failed mirror: with a copy already there it is kept and used; with none, the panes get
/// no folder (and open as before).
#[test]
fn a_failed_pane_mirror_keeps_a_copy_or_gives_no_folder() {
    let tmp = tempfile::tempdir().unwrap();
    // The "shipped CLI" is a folder: the copy can't be made.
    let bundled = tmp.path().join("app").join("keitora-cli.exe");
    std::fs::create_dir_all(&bundled).unwrap();
    let dir = tmp.path().join("bin");
    assert_eq!(mirror_for_panes(&dir, &bundled), None);
    assert!(!dir.join(MANAGED_NAME).exists());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(MANAGED_NAME), b"old cli").unwrap();
    assert_eq!(mirror_for_panes(&dir, &bundled), Some(dir.clone()));
    assert_eq!(std::fs::read(dir.join(MANAGED_NAME)).unwrap(), b"old cli");
}

/// A folder, or its parent, that is a junction: nothing is written where it points, and the
/// panes get no folder.
// Windows only: only a running exe is locked there, and the managed copy is Windows' alone.
#[cfg(windows)]
#[test]
fn the_pane_mirror_refuses_a_junction() {
    for parent in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let bundled = shipped(tmp.path(), b"new cli");
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let dir = tmp.path().join("Keitora").join("bin");
        if parent {
            junction::create(&elsewhere, dir.parent().unwrap()).unwrap();
        } else {
            std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
            junction::create(&elsewhere, &dir).unwrap();
        }
        assert_eq!(mirror_for_panes(&dir, &bundled), None, "parent={parent}");
        assert!(names(&elsewhere).is_empty(), "parent={parent}");
    }
}

// ── The panes' folder on Unix ───────────────────────────────────────────────

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    struct Fixture {
        tmp: tempfile::TempDir,
        bundled: PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let bundled = shipped(tmp.path(), b"cli");
        Fixture { tmp, bundled }
    }

    impl Fixture {
        fn data(&self) -> PathBuf {
            self.tmp.path().join("data")
        }
        fn dir(&self) -> PathBuf {
            self.data().join("pane-bin")
        }
        fn link(&self) -> PathBuf {
            self.dir().join("keitora")
        }
        fn made(&self) -> Option<PathBuf> {
            pane_cli_dir_in(&self.data(), &self.bundled)
        }
        fn mode(&self) -> u32 {
            std::fs::metadata(self.dir()).unwrap().permissions().mode() & 0o777
        }
    }

    #[test]
    fn the_panes_folder_is_private_and_links_the_shipped_cli() {
        let f = fixture();
        assert_eq!(f.made(), Some(f.dir()));
        assert_eq!(std::fs::read_link(f.link()).unwrap(), f.bundled);
        assert_eq!(f.mode(), 0o700);
        assert_eq!(names(&f.dir()), ["keitora"]);
        // The same again changes nothing, but the folder is private again.
        std::fs::set_permissions(f.dir(), PermissionsExt::from_mode(0o755)).unwrap();
        let before = std::fs::symlink_metadata(f.link()).unwrap();
        assert_eq!(f.made(), Some(f.dir()));
        let after = std::fs::symlink_metadata(f.link()).unwrap();
        assert_eq!(before.modified().unwrap(), after.modified().unwrap());
        assert_eq!(f.mode(), 0o700);
    }

    #[test]
    fn a_moved_app_points_the_link_again() {
        let mut f = fixture();
        f.made().unwrap();
        let moved = f.tmp.path().join("moved");
        std::fs::rename(f.tmp.path().join("app"), &moved).unwrap();
        f.bundled = moved.join("keitora-cli.exe");
        assert_eq!(f.made(), Some(f.dir()));
        assert_eq!(std::fs::read_link(f.link()).unwrap(), f.bundled);
    }

    #[test]
    fn a_folder_or_entry_that_isn_t_ours_is_left_alone() {
        let f = fixture();
        std::fs::create_dir(f.data()).unwrap();
        let other = f.tmp.path().join("other");
        std::fs::create_dir(&other).unwrap();
        symlink(&other, f.dir()).unwrap();
        assert_eq!(f.made(), None, "a link");
        assert!(names(&other).is_empty());
        std::fs::remove_file(f.dir()).unwrap();
        std::fs::write(f.dir(), "x").unwrap();
        assert_eq!(f.made(), None, "a file");
        std::fs::remove_file(f.dir()).unwrap();
        std::fs::create_dir(f.dir()).unwrap();
        std::fs::write(f.link(), "mine").unwrap();
        assert_eq!(f.made(), None, "a regular keitora");
        assert_eq!(std::fs::read(f.link()).unwrap(), b"mine");
    }

    #[test]
    fn a_build_that_ships_no_cli_makes_nothing() {
        let f = fixture();
        assert_eq!(pane_cli_dir_for_data(&f.data()), None);
        assert!(!f.data().exists());
    }
}
