//! The CLI's path roots, read from its environment: the one place the CLI decides where
//! Keitora's home, the registry and the user's profile are.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use keitora_tasks::{PathRoots, CONFIG_HOME_ENV, KEITORA_HOME_ENV};

/// The roots this process's environment names: `$KEITORA_HOME` (else `<profile>/.keitora`),
/// `$KEITORA_CONFIG_HOME` (else the OS config dir) and the user's profile. A blank or
/// relative override counts as unset, with a note on stderr. Read once per process, by
/// `run`, which passes the roots down. A guarded test build refuses an override the test
/// did not set itself, as the library's guard does.
pub(crate) fn from_env() -> PathRoots {
    let home_over = env_override(KEITORA_HOME_ENV);
    let config_over = env_override(CONFIG_HOME_ENV);
    let (keitora_home, config_home, profile) = roots_from(
        home_over.clone(),
        config_over.clone(),
        keitora_tasks::os_profile(),
        dirs::config_dir(),
    );
    keitora_tasks::enforce_override(
        KEITORA_HOME_ENV,
        home_over.as_deref().map(Path::new),
        &keitora_home,
    );
    let roots = PathRoots::new(keitora_home, config_home, profile);
    keitora_tasks::enforce_override(
        CONFIG_HOME_ENV,
        config_over.as_deref().map(Path::new),
        &roots.registry_dir(),
    );
    roots
}

/// [`from_env`]'s folders from its inputs: the two override values, the profile (the temp
/// dir standing in when there is none) and the OS config dir (`<profile>/.config` when the
/// OS has none). Returns `(keitora home, config home, profile)`.
fn roots_from(
    home_over: Option<OsString>,
    config_over: Option<OsString>,
    profile: Option<PathBuf>,
    os_config: Option<PathBuf>,
) -> (PathBuf, PathBuf, PathBuf) {
    let profile = profile.unwrap_or_else(fallback_home);
    let keitora_home = match keitora_tasks::usable_override(home_over) {
        Some(over) => PathBuf::from(over),
        None => profile.join(".keitora"),
    };
    let config_home = match keitora_tasks::usable_override(config_over) {
        Some(over) => PathBuf::from(over),
        None => os_config.unwrap_or_else(|| profile.join(".config")),
    };
    (keitora_home, config_home, profile)
}

/// The value of the override env var `var` if it is usable (see
/// [`keitora_tasks::usable_override`]). Says once per variable on stderr when a set value
/// is ignored, so the fallback to the default path is never silent.
fn env_override(var: &'static str) -> Option<OsString> {
    let raw = std::env::var_os(var)?;
    let Some(why) = keitora_tasks::unusable_reason(&raw) else {
        return Some(raw);
    };
    if first_warning(var) {
        eprintln!("keitora: {var} is {why} ({raw:?}); using the default path");
    }
    None
}

/// True the first time it is asked about `var` in this process.
fn first_warning(var: &'static str) -> bool {
    static WARNED: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
    let mut warned = WARNED.lock().unwrap_or_else(|e| e.into_inner());
    if warned.contains(&var) {
        return false;
    }
    warned.push(var);
    true
}

fn fallback_home() -> PathBuf {
    #[cfg(windows)]
    return std::env::temp_dir();
    #[cfg(unix)]
    return PathBuf::from("/tmp");
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_tasks::test_env::EnvOverride;

    /// An absolute path on this host.
    fn abs(rel: &str) -> PathBuf {
        std::env::temp_dir().join(rel)
    }

    fn me() -> Option<PathBuf> {
        Some(abs("Users/me"))
    }

    #[test]
    fn the_environment_names_the_roots() {
        let mut env = EnvOverride::lock();
        let home = env.temp_dir_for(KEITORA_HOME_ENV);
        let config = env.temp_dir_for(CONFIG_HOME_ENV);
        let roots = from_env();
        assert_eq!(roots.keitora_home(), home);
        assert_eq!(roots.config_home(), config);
        assert_eq!(roots.status_db(), home.join("status.db"));
        assert_eq!(
            roots.registry_path(),
            config.join("keitora").join("keitora.toml")
        );
    }

    #[test]
    fn the_overrides_win_over_the_profile_and_the_os_config_dir() {
        let (home, config, profile) = roots_from(
            Some(abs("override").into()),
            Some(abs("cfg").into()),
            me(),
            Some(abs("os-config")),
        );
        assert_eq!(home, abs("override"));
        assert_eq!(config, abs("cfg"));
        assert_eq!(profile, abs("Users/me"));
    }

    #[test]
    fn without_overrides_the_roots_are_the_profile_s_and_the_os_s() {
        let (home, config, _) = roots_from(None, None, me(), Some(abs("os-config")));
        assert_eq!(home, abs("Users/me").join(".keitora"));
        assert_eq!(config, abs("os-config"));
        let (_, config, _) = roots_from(None, None, me(), None);
        assert_eq!(config, abs("Users/me").join(".config"));
    }

    #[test]
    fn a_blank_or_relative_override_falls_back_to_the_default() {
        for bad in [
            "",
            " ",
            "\t \n",
            "keitora-home",
            "~/.keitora-dev",
            ".",
            "../x",
        ] {
            let (home, config, _) = roots_from(
                Some(bad.into()),
                Some(bad.into()),
                me(),
                Some(abs("os-config")),
            );
            assert_eq!(home, abs("Users/me").join(".keitora"), "{bad:?}");
            assert_eq!(config, abs("os-config"), "{bad:?}");
        }
    }

    #[test]
    fn with_no_profile_the_temp_dir_stands_in() {
        let (home, _, profile) = roots_from(None, None, None, None);
        assert_eq!(profile, fallback_home());
        assert_eq!(home, fallback_home().join(".keitora"));
    }

    #[test]
    fn an_unusable_override_is_warned_about_once_per_variable() {
        assert!(first_warning("KEITORA_TEST_WARN_A"));
        assert!(!first_warning("KEITORA_TEST_WARN_A"));
        assert!(first_warning("KEITORA_TEST_WARN_B"));
    }

    #[test]
    fn an_ignored_override_is_read_as_unset() {
        let mut env = EnvOverride::lock();
        env.set("KEITORA_TEST_ROOTS_BLANK", " ");
        assert_eq!(env_override("KEITORA_TEST_ROOTS_BLANK"), None);
        let dir = abs("x");
        env.set("KEITORA_TEST_ROOTS_ABS", &dir);
        assert_eq!(
            env_override("KEITORA_TEST_ROOTS_ABS"),
            Some(dir.into_os_string())
        );
    }
}
