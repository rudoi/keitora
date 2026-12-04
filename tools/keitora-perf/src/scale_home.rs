//! `--live scale-home`: the scale Test home on its own keitora-herdr server.
//!
//! Every app run of a scale-home suite (and its churn child) starts in a cleared
//! environment: [`Command::env_clear`], then the Test home's own launch environment, then
//! `KEITORA_SERVER_LIFE=kill-on-close`. Nothing of this process's passes, so no `HERDR_*`
//! or `XDG_*` of the shell the runner sits in can point the app at the live server. The app
//! gets the suite's arguments, then `--home <root>`, `--herdr-patched-bin <bin>` and (for the
//! measured run) `--perf-out <file>`.
//!
//! Three refusals stand in front of it, all before any app run: the [`live_guard`] (on
//! Windows only `scripts/perf.ps1`'s live-snapshot bracket may start one), the Test home's
//! rails and a registry of exactly the scale world's projects, and a fork binary that is
//! there with its ConPTY set.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use keitora_core::herdr_bundle::CONPTY_FILES;
use keitora_probe::{FORK_BUILD_DIR, FORK_IMAGE};
use keitora_test_home::TestHome;

use crate::suites::{all_groups, SCALE};

/// Set to `1` by `scripts/perf.ps1` inside its live-snapshot bracket, and nowhere else.
pub const BRACKETED_ENV: &str = "KEITORA_PERF_BRACKETED";

/// What the app's server does when the app closes: on a scale-home run, it goes too.
pub const SERVER_LIFE: (&str, &str) = ("KEITORA_SERVER_LIFE", "kill-on-close");

/// The rule for starting a scale-home run on `os` (`std::env::consts::OS`): on Windows
/// only inside the perf script's bracket (`bracketed`: [`BRACKETED_ENV`] is `1`); on macOS
/// and Linux, where nothing brackets the run, only when a person passed
/// `--allow-unguarded-live`.
pub fn live_guard(os: &str, bracketed: bool, allow_unguarded: bool) -> Result<(), String> {
    if os == "windows" {
        if bracketed {
            Ok(())
        } else {
            Err(format!(
                "--live scale-home runs only inside scripts/perf.ps1's live-snapshot bracket \
                 ({BRACKETED_ENV}=1 is not set): run it through scripts/perf.ps1"
            ))
        }
    } else if allow_unguarded {
        Ok(())
    } else {
        Err(format!(
            "--live scale-home on {os} has no live-snapshot bracket: a person who has checked \
             no live server can be reached passes --allow-unguarded-live"
        ))
    }
}

/// Whether `value` (the runner's own [`BRACKETED_ENV`]) marks a bracketed run.
pub fn is_bracketed(value: Option<&OsStr>) -> bool {
    value == Some(OsStr::new("1"))
}

/// The keitora-herdr a scale-home run starts: `flag` (`--herdr-patched-bin`), else on
/// Windows the fork's stream build under `localappdata`. The file must be there, and on
/// Windows its `conpty/` set beside it. A miss names the path tried.
pub fn resolve_fork_bin(
    flag: Option<&str>,
    windows: bool,
    localappdata: Option<&OsStr>,
    is_file: impl Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    let bin = match (flag, localappdata) {
        (Some(f), _) => PathBuf::from(f),
        (None, Some(d)) if windows && !d.is_empty() => {
            PathBuf::from(d).join(FORK_BUILD_DIR).join(FORK_IMAGE)
        }
        (None, _) if windows => {
            return Err(
                "--live scale-home: no --herdr-patched-bin and no %LOCALAPPDATA% to find the \
                 fork build under"
                    .into(),
            )
        }
        (None, _) => {
            return Err("--live scale-home needs --herdr-patched-bin on this OS".into());
        }
    };
    if !is_file(&bin) {
        return Err(format!(
            "--live scale-home: no keitora-herdr at {} (build the fork, or pass \
             --herdr-patched-bin)",
            bin.display()
        ));
    }
    if windows {
        let dir = bin.parent().unwrap_or(Path::new(""));
        for f in CONPTY_FILES {
            let p = dir.join(f);
            if !is_file(&p) {
                return Err(format!(
                    "--live scale-home: the fork's ConPTY set is incomplete: no {}",
                    p.display()
                ));
            }
        }
    }
    Ok(bin)
}

/// Refuse a registry that is not exactly the scale world's projects (`proj-01` on).
pub fn check_scale_registry(keys: &[String], root: &Path) -> Result<(), String> {
    let mut have: Vec<&str> = keys.iter().map(String::as_str).collect();
    have.sort_unstable();
    let want = all_groups(SCALE);
    if have == want.split(',').collect::<Vec<_>>() {
        Ok(())
    } else {
        Err(format!(
            "{} is not a scale Test home (its registry holds {}): build it with \
             `keitora-test-home create --world scale <DIR>`",
            root.display(),
            if keys.is_empty() {
                "no projects".to_string()
            } else {
                keys.join(", ")
            }
        ))
    }
}

/// Whether `key` may never reach a scale-home child: the terminal server's and the XDG
/// base-directory variables (either could point the app at the live server or the user's
/// own config), and the bracket's marker.
fn withheld(key: &OsStr) -> bool {
    let k = key.to_string_lossy().to_ascii_uppercase();
    k.starts_with("HERDR_") || k.starts_with("XDG_") || k == BRACKETED_ENV || k == SERVER_LIFE.0
}

/// A scale-home child's whole environment from the Test home's launch environment:
/// without any `HERDR_*` or `XDG_*`, plus [`SERVER_LIFE`].
pub fn child_env(launch_env: Vec<(OsString, OsString)>) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = launch_env
        .into_iter()
        .filter(|(k, _)| !withheld(k))
        .collect();
    env.push((SERVER_LIFE.0.into(), SERVER_LIFE.1.into()));
    env
}

/// A scale-home app run's arguments: the suite's, then `--home <root>`,
/// `--herdr-patched-bin <bin>`, and `--perf-out <out>` for a measured run.
pub fn harness_args(
    suite_args: &[String],
    root: &Path,
    bin: &Path,
    out: Option<&Path>,
) -> Vec<OsString> {
    let mut a: Vec<OsString> = suite_args.iter().map(OsString::from).collect();
    a.push("--home".into());
    a.push(root.as_os_str().to_owned());
    a.push("--herdr-patched-bin".into());
    a.push(bin.as_os_str().to_owned());
    if let Some(out) = out {
        a.push("--perf-out".into());
        a.push(out.as_os_str().to_owned());
    }
    a
}

/// `program` with `args`, in exactly `env` and nothing else.
pub fn command(program: &Path, args: &[OsString], env: &[(OsString, OsString)]) -> Command {
    let mut c = Command::new(program);
    c.env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .args(args);
    c
}

/// The churn child's arguments: `churn --per-sec N --seconds S <root>`.
pub fn churn_args(per_sec: u32, seconds: u64, root: &Path) -> Vec<OsString> {
    vec![
        "churn".into(),
        "--per-sec".into(),
        per_sec.to_string().into(),
        "--seconds".into(),
        seconds.to_string().into(),
        root.as_os_str().to_owned(),
    ]
}

/// `keitora-test-home` beside `exe` (this runner's own executable): the churn's program.
pub fn churn_program(exe: &Path, is_file: impl Fn(&Path) -> bool) -> Result<PathBuf, String> {
    let p = exe
        .parent()
        .unwrap_or(Path::new(""))
        .join(format!("keitora-test-home{}", std::env::consts::EXE_SUFFIX));
    if is_file(&p) {
        Ok(p)
    } else {
        Err(format!(
            "--churn: no keitora-test-home at {} (scripts/perf.ps1 builds it when given --churn)",
            p.display()
        ))
    }
}

/// An opened scale home: the Test home (its rails passed, its registry the scale world's)
/// and the server binary every run gets.
pub struct ScaleHome {
    home: TestHome,
    bin: PathBuf,
}

impl ScaleHome {
    /// Open `dir` as a scale home for runs on `bin` (already resolved).
    pub fn open(dir: &Path, bin: PathBuf) -> Result<ScaleHome, String> {
        let home = TestHome::open(dir)?;
        check_scale_registry(&home.registry_keys()?, home.root())?;
        Ok(ScaleHome { home, bin })
    }

    pub fn root(&self) -> &Path {
        self.home.root()
    }

    pub fn bin(&self) -> &Path {
        &self.bin
    }

    /// The child environment, rebuilt (and the home's rails rechecked) for each run.
    pub fn env(&self) -> Result<Vec<(OsString, OsString)>, String> {
        Ok(child_env(self.home.launch_env()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suites::{live_suites, run_steps, Source, Step, SCALE_HOME_RESUME};
    use std::collections::HashSet;

    #[test]
    fn missing_fork_binary_is_exit_2() {
        // Exit 2 is the runner's answer to any `Err` here (a broken run); each miss names
        // the path it tried.
        let none = |_: &Path| false;
        let e =
            resolve_fork_bin(Some("D:/scratch/h/keitora-herdr.exe"), true, None, none).unwrap_err();
        assert!(e.contains("D:/scratch/h/keitora-herdr.exe"), "{e}");
        let local = OsStr::new("C:/Users/x/AppData/Local");
        let e = resolve_fork_bin(None, true, Some(local), none).unwrap_err();
        assert!(
            e.contains("keitora-gpui-poc") && e.contains("keitora-herdr.exe"),
            "{e}"
        );
        // The binary without its ConPTY set: the missing file is named.
        let only_bin = |p: &Path| p.ends_with("keitora-herdr.exe");
        let e = resolve_fork_bin(Some("D:/scratch/h/keitora-herdr.exe"), true, None, only_bin)
            .unwrap_err();
        assert!(e.contains("conpty"), "{e}");
        // Everything there: the flag wins over the default.
        let all = |_: &Path| true;
        assert_eq!(
            resolve_fork_bin(
                Some("D:/scratch/h/keitora-herdr.exe"),
                true,
                Some(local),
                all
            )
            .unwrap(),
            PathBuf::from("D:/scratch/h/keitora-herdr.exe")
        );
        let d = resolve_fork_bin(None, true, Some(local), all).unwrap();
        assert!(d.starts_with(local) && d.ends_with(FORK_IMAGE));
        // Off Windows there is no default, and no ConPTY set to check.
        assert!(resolve_fork_bin(None, false, Some(local), all).is_err());
        assert!(resolve_fork_bin(Some("/u/me/keitora-herdr"), false, None, only_bin).is_err());
        let unix = |p: &Path| p == Path::new("/u/me/keitora-herdr");
        assert!(resolve_fork_bin(Some("/u/me/keitora-herdr"), false, None, unix).is_ok());
    }

    #[test]
    fn live_guard_windows_needs_bracketed() {
        assert!(live_guard("windows", true, false).is_ok());
        let e = live_guard("windows", false, false).unwrap_err();
        assert!(e.contains(BRACKETED_ENV) && e.contains("perf.ps1"), "{e}");
        // The unguarded flag is no way around the bracket on Windows.
        assert!(live_guard("windows", false, true).is_err());
        assert!(is_bracketed(Some(OsStr::new("1"))));
        for v in [None, Some(""), Some("0"), Some("true"), Some(" 1")] {
            assert!(!is_bracketed(v.map(OsStr::new)), "{v:?}");
        }
    }

    #[test]
    fn live_guard_unix_needs_allow_flag_and_proceeds_with_it() {
        for os in ["macos", "linux"] {
            let e = live_guard(os, false, false).unwrap_err();
            assert!(e.contains("--allow-unguarded-live"), "{e}");
            // A bracket marker means nothing off Windows.
            assert!(live_guard(os, true, false).is_err());
            assert!(live_guard(os, false, true).is_ok());
        }
    }

    #[test]
    fn scale_home_env_has_the_contract_and_no_herdr_or_xdg() {
        let th = TestHome::temp(&keitora_surfaces::world::World::standard());
        let mut launch = th.launch_env().unwrap();
        // What a careless launch environment could carry: none of it passes.
        for k in [
            "HERDR_SOCKET_PATH",
            "herdr_config_path",
            "XDG_CONFIG_HOME",
            "Xdg_Data_Home",
            BRACKETED_ENV,
        ] {
            launch.push((k.into(), "D:/scratch/x".into()));
        }
        launch.push((SERVER_LIFE.0.into(), "detach".into()));
        let env = child_env(launch.clone());
        let keys: Vec<String> = env
            .iter()
            .map(|(k, _)| k.to_string_lossy().to_ascii_uppercase())
            .collect();
        assert!(
            keys.iter()
                .all(|k| !k.starts_with("HERDR_") && !k.starts_with("XDG_")),
            "{keys:?}"
        );
        assert!(!keys.contains(&BRACKETED_ENV.to_string()));
        let life: Vec<_> = env
            .iter()
            .filter(|(k, _)| k == SERVER_LIFE.0)
            .map(|(_, v)| v.clone())
            .collect();
        assert_eq!(life, vec![OsString::from("kill-on-close")]);
        // Everything else of the home's own environment is kept, as it was.
        for (k, v) in th
            .launch_env()
            .unwrap()
            .into_iter()
            .filter(|(k, _)| !withheld(k))
        {
            assert!(env.contains(&(k.clone(), v)), "{k:?}");
        }
        // And the command carries exactly that environment, with nothing inherited.
        let c = command(Path::new("D:/scratch/keitora-harness.exe"), &[], &env);
        let set: HashSet<_> = c.get_envs().map(|(k, _)| k.to_owned()).collect();
        assert_eq!(set.len(), env.len());
    }

    #[test]
    fn scale_home_args_order_is_suite_args_home_bin_out() {
        let suite = vec![
            "perf".to_string(),
            "startup".into(),
            "--view".into(),
            "rail".into(),
        ];
        let root = Path::new("D:/scratch/scale");
        let bin = Path::new("D:/scratch/fork/keitora-herdr.exe");
        let out = Path::new("D:/scratch/out/run-1.json");
        let a = harness_args(&suite, root, bin, Some(out));
        let want: Vec<OsString> = [
            "perf",
            "startup",
            "--view",
            "rail",
            "--home",
            "D:/scratch/scale",
            "--herdr-patched-bin",
            "D:/scratch/fork/keitora-herdr.exe",
            "--perf-out",
            "D:/scratch/out/run-1.json",
        ]
        .map(OsString::from)
        .to_vec();
        assert_eq!(a, want);
        // A prepare run has no report.
        assert_eq!(harness_args(&suite, root, bin, None), want[..8].to_vec());
        assert_eq!(
            churn_args(4, 180, root),
            [
                "churn",
                "--per-sec",
                "4",
                "--seconds",
                "180",
                "D:/scratch/scale"
            ]
            .map(OsString::from)
            .to_vec()
        );
    }

    #[test]
    fn registry_must_hold_exactly_eleven_projects() {
        let root = Path::new("D:/scratch/scale");
        let keys = |n: usize| -> Vec<String> { (1..=n).map(|i| format!("proj-{i:02}")).collect() };
        assert!(check_scale_registry(&keys(11), root).is_ok());
        let mut shuffled = keys(11);
        shuffled.reverse();
        assert!(check_scale_registry(&shuffled, root).is_ok());
        for bad in [
            keys(10),
            keys(12),
            vec![],
            vec!["proj".to_string(), "other-proj".into()],
            {
                let mut k = keys(10);
                k.push("proj-1".into());
                k
            },
        ] {
            let e = check_scale_registry(&bad, root).unwrap_err();
            assert!(
                e.contains("keitora-test-home create --world scale <DIR>"),
                "{e}"
            );
        }
        // A real (non-scale) Test home is refused the same way.
        let th = TestHome::temp(&keitora_surfaces::world::World::standard());
        let e = ScaleHome::open(th.root(), PathBuf::from("D:/scratch/h.exe"))
            .err()
            .expect("a standard home is not a scale home");
        assert!(e.contains("--world scale"), "{e}");
    }

    #[test]
    fn prepare_runs_first_and_a_failing_prepare_is_a_broken_run() {
        let resume = live_suites(Source::ScaleHome, None)
            .into_iter()
            .find(|s| s.name == SCALE_HOME_RESUME)
            .unwrap();
        let mut seen: Vec<String> = Vec::new();
        let code = run_steps(&resume, |step| {
            seen.push(match step {
                Step::Prepare(a) => format!("prepare {}", a.join(" ")),
                Step::Measured => "measured".into(),
            });
            Ok(Some(0))
        })
        .unwrap();
        assert_eq!(code, Some(0));
        assert_eq!(
            seen,
            vec![
                "prepare perf resume --phase seed --sessions 12".to_string(),
                "measured".into()
            ]
        );
        // A prepare that fails (or a signal ends) stops the run before the measured one.
        for bad in [Some(1), None] {
            let mut measured = false;
            let e = run_steps(&resume, |step| {
                Ok(match step {
                    Step::Prepare(_) => bad,
                    Step::Measured => {
                        measured = true;
                        Some(0)
                    }
                })
            })
            .unwrap_err();
            assert!(e.contains("broken") && e.contains("prepare"), "{e}");
            assert!(!measured);
        }
        // A suite with no prepare runs only the measured run, and gives its code.
        let plain = live_suites(Source::ScaleHome, None).remove(0);
        let mut steps = 0;
        assert_eq!(
            run_steps(&plain, |s| {
                steps += 1;
                assert_eq!(s, Step::Measured);
                Ok(Some(3))
            })
            .unwrap(),
            Some(3)
        );
        assert_eq!(steps, 1);
    }

    #[test]
    fn churn_program_sits_beside_the_runner() {
        let exe = Path::new("D:/scratch/target/release/keitora-perf.exe");
        let e = churn_program(exe, |_| false).unwrap_err();
        assert!(e.contains("keitora-test-home"), "{e}");
        let p = churn_program(exe, |_| true).unwrap();
        assert_eq!(p.parent(), exe.parent());
    }
}
