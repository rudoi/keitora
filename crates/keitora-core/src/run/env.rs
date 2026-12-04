//! The one place that reads the process environment and the OS profile folders: a
//! snapshot taken once in `main` ([`ProcessEnv::capture`]) and the folders `dirs` reports
//! ([`OsDirs::current`]). Everything below `main` reads these values, never the process.

// The snapshot is the process environment's one reader.
#![allow(clippy::disallowed_methods)]

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use super::env_names;

/// A snapshot of the process environment, taken once before any thread starts.
#[derive(Clone, Debug, Default)]
pub struct ProcessEnv {
    vars: Vec<(OsString, OsString)>,
}

impl ProcessEnv {
    /// Snapshot every variable, then drop [`env_names::AFTER_PID`] from the process so
    /// nothing it starts inherits it. Call it first thing in `main`, before any thread
    /// starts (removing a variable races with threads reading the environment).
    pub fn capture() -> ProcessEnv {
        let vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        if std::env::var_os(env_names::AFTER_PID).is_some() {
            std::env::remove_var(env_names::AFTER_PID);
        }
        ProcessEnv { vars }
    }

    /// A snapshot of exactly `vars` (tests, and callers that build an environment).
    pub fn of(vars: Vec<(OsString, OsString)>) -> ProcessEnv {
        ProcessEnv { vars }
    }

    /// The value of `name` (case-insensitive on Windows, as the OS treats names).
    pub fn get(&self, name: &str) -> Option<OsString> {
        lookup(&self.vars, name).map(OsStr::to_os_string)
    }

    /// What child processes inherit: the snapshot less [`env_names::AFTER_PID`].
    pub fn spawn_env(&self) -> SpawnEnv {
        SpawnEnv(
            self.vars
                .iter()
                .filter(|(k, _)| !same_name(k, env_names::AFTER_PID))
                .cloned()
                .collect(),
        )
    }
}

/// The environment child processes inherit, captured once (never looked up for settings).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpawnEnv(Vec<(OsString, OsString)>);

impl SpawnEnv {
    /// Exactly these variables.
    pub fn new(vars: Vec<(OsString, OsString)>) -> SpawnEnv {
        SpawnEnv(vars)
    }

    /// The value of `name` (case-insensitive on Windows).
    pub fn get(&self, name: &str) -> Option<&OsStr> {
        lookup(&self.0, name)
    }

    /// `PATH`.
    pub fn path(&self) -> Option<&OsStr> {
        self.get(env_names::PATH)
    }

    /// Every variable's name, for "strip what the child must not inherit".
    pub fn names(&self) -> impl Iterator<Item = &OsStr> {
        self.0.iter().map(|(k, _)| k.as_os_str())
    }

    /// Every variable, as a child's base environment.
    pub fn pairs(&self) -> &[(OsString, OsString)] {
        &self.0
    }

    /// The variables whose name and value are both UTF-8.
    pub fn string_pairs(&self) -> Vec<(String, String)> {
        self.0
            .iter()
            .filter_map(|(k, v)| Some((k.to_str()?.to_string(), v.to_str()?.to_string())))
            .collect()
    }
}

fn lookup<'a>(vars: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
    vars.iter()
        .find(|(k, _)| same_name(k, name))
        .map(|(_, v)| v.as_os_str())
}

/// Whether the variable `k` is `name`: case-insensitively on Windows.
fn same_name(k: &OsStr, name: &str) -> bool {
    if cfg!(windows) {
        k.to_str().is_some_and(|k| k.eq_ignore_ascii_case(name))
    } else {
        k == name
    }
}

/// The OS profile folders, as `dirs` reports them (on Windows these come from the known
/// folders, not from `USERPROFILE` or `APPDATA`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OsDirs {
    pub home: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub data_local: Option<PathBuf>,
    pub state: Option<PathBuf>,
}

impl OsDirs {
    /// This user's folders.
    pub fn current() -> OsDirs {
        OsDirs {
            home: dirs::home_dir(),
            config: dirs::config_dir(),
            data_local: dirs::data_local_dir(),
            state: dirs::state_dir(),
        }
    }
}

/// The PID in [`env_names::AFTER_PID`]'s value `v`: plain digits, non-zero, and never this
/// process (`own`).
pub fn parse_after_pid(v: Option<&OsStr>, own: u32) -> Option<u32> {
    let s = v?.to_str()?;
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok().filter(|&p| p != 0 && p != own)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(vars: &[(&str, &str)]) -> ProcessEnv {
        ProcessEnv::of(
            vars.iter()
                .map(|(k, v)| (OsString::from(k), OsString::from(v)))
                .collect(),
        )
    }

    #[test]
    fn windows_names_match_case_insensitively_in_the_snapshot() {
        let e = env(&[("Path", "a"), (env_names::LOG, "debug")]);
        assert_eq!(e.get(env_names::LOG), Some("debug".into()));
        assert_eq!(e.spawn_env().path().is_some(), cfg!(windows));
        assert_eq!(
            e.get(&env_names::LOG.to_lowercase()).is_some(),
            cfg!(windows)
        );
    }

    #[test]
    fn the_spawn_env_leaves_out_the_after_pid_variable() {
        let e = env(&[(env_names::AFTER_PID, "42"), ("A", "1")]);
        let spawn = e.spawn_env();
        assert_eq!(spawn.get(env_names::AFTER_PID), None);
        assert_eq!(spawn.get("A"), Some(OsStr::new("1")));
        assert_eq!(e.get(env_names::AFTER_PID), Some("42".into()));
        assert_eq!(spawn.names().count(), 1);
        assert_eq!(spawn.string_pairs(), vec![("A".into(), "1".into())]);
    }

    #[test]
    fn an_after_pid_is_plain_non_zero_digits_and_never_this_process() {
        let p = |s: &str| parse_after_pid(Some(OsStr::new(s)), 7);
        assert_eq!(p("42"), Some(42));
        for bad in ["", "0", "7", "-1", " 42", "4x", "99999999999"] {
            assert_eq!(p(bad), None, "{bad:?}");
        }
        assert_eq!(parse_after_pid(None, 7), None);
    }

    /// Selects [`capture_probe`] in a child process; unset, the probe does nothing.
    const PROBE: &str = "KEITORA_TEST_CAPTURE_PROBE";

    /// Run in a child by [`capturing_the_environment_drops_the_after_pid_variable`].
    #[test]
    #[ignore = "run in a child process by capturing_the_environment_drops_the_after_pid_variable"]
    fn capture_probe() {
        if std::env::var_os(PROBE).is_none() {
            return;
        }
        let captured = ProcessEnv::capture();
        assert_eq!(captured.get(env_names::AFTER_PID), Some("4242".into()));
        assert_eq!(std::env::var_os(env_names::AFTER_PID), None);
        assert_eq!(captured.spawn_env().get(env_names::AFTER_PID), None);
        println!("capture-probe-ok");
    }

    #[test]
    fn capturing_the_environment_drops_the_after_pid_variable() {
        let out = std::process::Command::new(std::env::current_exe().expect("the test binary"))
            .args([
                "run::env::tests::capture_probe",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(PROBE, "1")
            .env(env_names::AFTER_PID, "4242")
            .output()
            .expect("the probe child runs");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("capture-probe-ok"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
