//! A test build never reaches the user's live Keitora state.
//!
//! Every [`PathRoots`] is checked when it is made ([`enforce_roots`]), and a binary's own
//! env resolver (the CLI's) calls [`enforce`] for each override it reads. In a build with
//! the guard armed — this crate's own tests, and every test build of a crate that enables
//! the `live-path-guard` feature from its dev-dependencies — roots are refused unless
//! their Keitora home and registry folder lie in the temp dir outside every live Keitora
//! home, and an override is refused unless the test set it (not inherited from the shell
//! that started it) to such a path. A refusal aborts the
//! process: a panic could be caught (a worker's `catch_unwind`, a detached thread) and
//! the test would pass with the write merely skipped.
//!
//! Binaries call [`allow_live_paths`] first thing in `main`, so one built by a test
//! run (dev-dependency features are unified there) still serves the user.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use crate::path_key::is_within;
use crate::PathRoots;

static DISARMED: AtomicBool = AtomicBool::new(false);

/// The env vars that move a per-user path.
const OVERRIDES: [&str; 2] = [
    crate::home::KEITORA_HOME_ENV,
    crate::config::CONFIG_HOME_ENV,
];

/// Let this process resolve the user's live paths even in a guarded build. Called by
/// the binaries (the app, the CLI) before anything else; never by a test.
pub fn allow_live_paths() {
    DISARMED.store(true, Ordering::Relaxed);
}

pub(crate) fn armed() -> bool {
    cfg!(any(test, feature = "live-path-guard")) && !DISARMED.load(Ordering::Relaxed)
}

/// Whether the guard is armed in this process: a guarded build (this crate's tests, or a
/// build with the `live-path-guard` feature) that has not called [`allow_live_paths`].
/// Other crates' own refusals of the user's real homes follow it, so one call disarms all.
pub fn guard_armed() -> bool {
    armed()
}

/// The override values this process inherited (an unusable one as unset), read once before a test changes them
/// (by [`crate::test_env`], or the first guarded resolution). An inherited override
/// points at someone's running home — a sandbox shell's, an isolated app's — so a test
/// resolving through it is refused like one resolving the live path.
pub(crate) fn inherited() -> &'static [(&'static str, Option<OsString>)] {
    static INHERITED: OnceLock<Vec<(&'static str, Option<OsString>)>> = OnceLock::new();
    INHERITED.get_or_init(|| {
        OVERRIDES
            .map(|v| (v, crate::home::usable_override(std::env::var_os(v))))
            .to_vec()
    })
}

/// Refuse (by aborting) a resolution of `resolved` in a guarded build unless `var`
/// overrides it with `overridden`: set by the test, inside the temp dir, outside every
/// live home. For a binary's own env resolver (the CLI's), so its tests are held to the
/// same rule as the roots they build.
pub fn enforce(var: &str, overridden: Option<&Path>, resolved: &Path) {
    if !armed() {
        return;
    }
    let inherited = inherited()
        .iter()
        .find(|(v, _)| *v == var)
        .and_then(|(_, value)| value.as_deref())
        .map(Path::new);
    refuse_on(check(
        var,
        overridden,
        inherited,
        resolved,
        &std::env::temp_dir(),
        &live_homes(),
    ));
}

/// Refuse (by aborting) roots in a guarded build unless their Keitora home and registry
/// folder lie in the temp dir and outside every live home. Called by [`PathRoots::new`].
pub(crate) fn enforce_roots(roots: &PathRoots) {
    if !armed() {
        return;
    }
    refuse_on(check_roots(roots, &std::env::temp_dir(), &live_homes()));
}

/// Why `roots` must be refused in a guarded build, if they must: their Keitora home or
/// registry folder is outside `temp` or inside one of `live`.
pub(crate) fn check_roots(roots: &PathRoots, temp: &Path, live: &[PathBuf]) -> Result<(), String> {
    for (what, dir) in [
        (
            "the roots' Keitora home",
            roots.keitora_home().to_path_buf(),
        ),
        ("the roots' registry folder", roots.registry_dir()),
    ] {
        check(what, Some(&dir), None, &dir, temp, live)?;
    }
    Ok(())
}

fn refuse_on(verdict: Result<(), String>) {
    if let Err(why) = verdict {
        // Straight to the stderr handle, not `eprintln!`: the test harness captures that
        // (worker threads inherit the capture), and the abort would drop it unprinted.
        use std::io::Write;
        let _ = writeln!(
            std::io::stderr().lock(),
            "keitora live-path guard: {why}\n{}",
            std::backtrace::Backtrace::force_capture()
        );
        std::process::abort();
    }
}

/// Why resolving `resolved` must be refused, if it must: `var`'s value `overridden` is
/// unset (or blank or relative, which the resolvers pass as unset), inherited from the starting environment, outside `temp`, or inside one of
/// `live`.
pub(crate) fn check(
    var: &str,
    overridden: Option<&Path>,
    inherited: Option<&Path>,
    resolved: &Path,
    temp: &Path,
    live: &[PathBuf],
) -> Result<(), String> {
    let hint = "pass the path explicitly, or hold keitora_tasks::test_env::EnvOverride";
    let Some(dir) = overridden else {
        return Err(format!(
            "a test build resolved the live path {} because {var} is unset, blank or not absolute: {hint}",
            resolved.display()
        ));
    };
    if inherited == Some(dir) {
        return Err(format!(
            "{var}={} was inherited from the environment that started the tests, so it \
             names a running home: {hint}",
            dir.display()
        ));
    }
    let dir_key = key(dir);
    if !is_within(&dir_key, &key(temp)) {
        return Err(format!(
            "{var}={} is outside the temp dir {}: {hint}",
            dir.display(),
            temp.display()
        ));
    }
    if let Some(home) = live.iter().find(|home| is_within(&dir_key, &key(home))) {
        return Err(format!(
            "{var}={} is inside the live Keitora home {}",
            dir.display(),
            home.display()
        ));
    }
    Ok(())
}

fn key(p: &Path) -> String {
    crate::path_key::disk_key(p)
}

/// Where the user's live Keitora state lives, by every way this crate resolves it:
/// the OS config dir's and local data dir's `keitora`, and `.keitora` under the user
/// home (both as `dirs` and as Keitora's own root sees it).
pub fn live_homes() -> Vec<PathBuf> {
    let mut homes = Vec::new();
    homes.extend(dirs::config_dir().map(|d| d.join("keitora")));
    homes.extend(dirs::data_local_dir().map(|d| d.join("keitora")));
    homes.extend(dirs::home_dir().map(|d| d.join(".keitora")));
    homes.extend(os_profile().map(|h| h.join(".keitora")));
    homes
}

/// The user's profile as the CLI sees it: `%USERPROFILE%` on Windows, `$HOME` on unix (a
/// process launched from Explorer inherits no `HOME`, so that one is not read on Windows).
/// A blank value counts as unset. Lives beside the guard, the one place in this crate that
/// reads the environment, so the guard and the CLI agree on it.
pub fn os_profile() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .filter(|v| !crate::is_blank(v))
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VAR: &str = "KEITORA_CONFIG_HOME";

    fn checked(over: Option<&str>, inherited: Option<&str>) -> Result<(), String> {
        check(
            VAR,
            over.map(Path::new),
            inherited.map(Path::new),
            Path::new("/home/me/.config/keitora/keitora.toml"),
            Path::new("/scratch/tmp"),
            &[
                PathBuf::from("/home/me/.config/keitora"),
                PathBuf::from("/scratch/tmp/shadowed/.keitora"),
            ],
        )
    }

    #[test]
    fn an_override_inside_the_temp_dir_is_allowed() {
        assert_eq!(checked(Some("/scratch/tmp/t1/config"), None), Ok(()));
    }

    #[test]
    fn an_unset_override_is_refused_and_names_the_var() {
        let err = checked(None, None).unwrap_err();
        assert!(err.contains("KEITORA_CONFIG_HOME is unset"), "{err}");
        assert!(err.contains("EnvOverride"), "{err}");
    }

    #[test]
    fn an_inherited_override_is_refused_even_inside_the_temp_dir() {
        let err = checked(Some("/scratch/tmp/sb/home"), Some("/scratch/tmp/sb/home")).unwrap_err();
        assert!(err.contains("inherited"), "{err}");
        assert_eq!(
            checked(Some("/scratch/tmp/t2"), Some("/scratch/tmp/sb/home")),
            Ok(()),
            "a test's own override is fine whatever was inherited"
        );
    }

    #[test]
    fn an_override_outside_the_temp_dir_is_refused() {
        let err = checked(Some("/home/me/elsewhere"), None).unwrap_err();
        assert!(err.contains("outside the temp dir"), "{err}");
    }

    #[test]
    fn a_temp_dir_sibling_with_a_shared_prefix_is_outside() {
        let err = checked(Some("/scratch/tmp2/x"), None).unwrap_err();
        assert!(err.contains("outside the temp dir"), "{err}");
    }

    #[test]
    fn an_override_inside_a_live_home_is_refused_even_under_temp() {
        let err = checked(Some("/scratch/tmp/shadowed/.keitora/x"), None).unwrap_err();
        assert!(err.contains("inside the live Keitora home"), "{err}");
    }

    #[test]
    fn a_folder_not_created_yet_under_temp_is_inside_it() {
        let temp = std::env::temp_dir();
        let dir = temp.join("keitora-guard-not-created").join("config");
        assert!(!dir.exists());
        assert_eq!(check(VAR, Some(&dir), None, &dir, &temp, &[]), Ok(()));
    }

    #[test]
    fn an_unset_override_says_it_may_be_blank_or_relative() {
        let err = checked(None, None).unwrap_err();
        assert!(err.contains("is unset, blank or not absolute"), "{err}");
    }

    /// Selects [`unusable_override_probe`]'s resolver in a child process; unset, the probe
    /// does nothing (so `cargo test -- --ignored` never aborts the run).
    const PROBE: &str = "KEITORA_TEST_UNUSABLE_OVERRIDE_PROBE";

    /// Run in a child by [`an_unusable_override_is_refused_in_a_guarded_build`]: resolves
    /// the path whose override the child got blank or relative, which the guard must refuse
    /// by aborting.
    #[test]
    #[ignore = "run in a child process by an_unusable_override_is_refused_in_a_guarded_build"]
    fn unusable_override_probe() {
        let var = match std::env::var(PROBE).as_deref() {
            Ok("home") => crate::home::KEITORA_HOME_ENV,
            Ok("config") => crate::config::CONFIG_HOME_ENV,
            _ => return,
        };
        // As a binary's env resolver reads an override: an unusable value counts as unset.
        let over = crate::home::usable_override(std::env::var_os(var));
        let resolved = std::env::temp_dir().join("default");
        enforce(var, over.as_deref().map(Path::new), &resolved);
        panic!(
            "the guard let an unusable {var} resolve {}",
            resolved.display()
        );
    }

    /// Run the probe for `which` in a child whose `var` is `value` and whose other override
    /// is a fresh temp dir; return its stderr after asserting it failed.
    fn probe_child(which: &str, var: &str, other: &str, value: &str) -> String {
        // Held while spawning so no other test's env change leaks into the child.
        let env = crate::test_env::EnvOverride::lock();
        let other_dir = tempfile::TempDir::new().expect("a temp dir");
        let child = std::process::Command::new(std::env::current_exe().expect("the test binary"))
            .args([
                "live_guard::tests::unusable_override_probe",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(PROBE, which)
            .env(var, value)
            .env(other, other_dir.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the probe child starts");
        drop(env);
        let out = child.wait_with_output().expect("the probe child runs");
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success(), "the probe passed: {stderr}");
        stderr
    }

    #[test]
    fn an_unusable_override_is_refused_in_a_guarded_build() {
        use crate::config::CONFIG_HOME_ENV;
        use crate::home::KEITORA_HOME_ENV;
        for value in ["", "  ", "rel/home", "~/cfg"] {
            let err = probe_child("home", KEITORA_HOME_ENV, CONFIG_HOME_ENV, value);
            assert!(
                err.contains("KEITORA_HOME is unset, blank or not absolute"),
                "{value:?}: {err}"
            );
            let err = probe_child("config", CONFIG_HOME_ENV, KEITORA_HOME_ENV, value);
            assert!(
                err.contains("KEITORA_CONFIG_HOME is unset, blank or not absolute"),
                "{value:?}: {err}"
            );
        }
    }

    #[test]
    fn roots_in_a_guarded_build_must_be_in_the_temp_dir() {
        let temp = Path::new("/scratch/tmp");
        let live = [PathBuf::from("/home/me/.keitora")];
        // Built directly: `PathRoots::new` would run the real check on these.
        let roots = |home: &str, config: &str| PathRoots {
            keitora_home: home.into(),
            config_home: config.into(),
            user_profile: "/home/me".into(),
        };
        assert_eq!(
            check_roots(
                &roots("/scratch/tmp/t/home", "/scratch/tmp/t/config"),
                temp,
                &live
            ),
            Ok(())
        );
        let err = check_roots(
            &roots("/home/me/.keitora", "/scratch/tmp/t/config"),
            temp,
            &live,
        )
        .unwrap_err();
        assert!(err.contains("Keitora home"), "{err}");
        let err = check_roots(
            &roots("/scratch/tmp/t/home", "/home/me/.config"),
            temp,
            &live,
        )
        .unwrap_err();
        assert!(
            err.contains("registry folder") && err.contains("outside the temp dir"),
            "{err}"
        );
        let err = check_roots(
            &roots("/scratch/tmp/t/home", "/scratch/tmp/t/config"),
            temp,
            &[PathBuf::from("/scratch/tmp/t/config/keitora")],
        )
        .unwrap_err();
        assert!(err.contains("inside the live Keitora home"), "{err}");
    }

    #[test]
    fn this_build_is_armed() {
        assert!(armed(), "the crate's own tests run guarded");
    }
}
