//! The isolated server's binary and home, and the env every isolated call runs
//! with. Kept apart from [`crate::server::herdr::HerdrTarget`], which only ever names the
//! live server.

use super::*;
use crate::server::herdr::{is_absolute_home, keitora_home_var, lookup};

/// An isolated herdr: its own binary and its own home. Building one checks the
/// home is never the live server's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsolatedTarget {
    pub bin: PathBuf,
    pub home: PathBuf,
}

impl IsolatedTarget {
    /// Check an isolated target. The home must be absolute (on Unix in the Unix
    /// sense too) and must not be, or lie under, `%USERPROFILE%\.keitora`,
    /// `%USERPROFILE%\.herdr` (on Unix also `$HOME/.keitora` and `$HOME/.herdr`)
    /// or `%KEITORA_HOME%`. Pure: reads nothing but `vars`.
    pub fn new(
        bin: PathBuf,
        home: PathBuf,
        vars: &[(OsString, OsString)],
    ) -> Result<Self, HerdrError> {
        if bin.as_os_str().is_empty() {
            return Err(HerdrError::Setup("the isolated binary is empty".into()));
        }
        let home_s = home.to_string_lossy().into_owned();
        if !is_absolute_home(&home) {
            return Err(HerdrError::Setup(
                "the isolated home must be absolute".into(),
            ));
        }
        let mut forbidden: Vec<(&str, PathBuf)> = Vec::new();
        let profiles = if cfg!(unix) {
            ["USERPROFILE", "HOME"].as_slice()
        } else {
            ["USERPROFILE"].as_slice()
        };
        for profile in profiles.iter().filter_map(|v| lookup(vars, v)) {
            let profile = PathBuf::from(profile);
            forbidden.push((".keitora", profile.join(".keitora")));
            forbidden.push((".herdr", profile.join(".herdr")));
        }
        if let Some(kh) = keitora_home_var(vars) {
            forbidden.push(("KEITORA_HOME", PathBuf::from(kh)));
        }
        if let Some((name, _)) = forbidden
            .iter()
            .find(|(_, f)| is_under(&home_s, &f.to_string_lossy()))
        {
            return Err(HerdrError::Setup(format!(
                "the isolated home lies under the live home ({name}); refused"
            )));
        }
        Ok(Self { bin, home })
    }
}

/// The env for an isolated server's home: the live calls' base env
/// ([`HerdrEnv::base`]) on `target.home`, with every inherited `HERDR_*` and
/// `KEITORA_PERF_*` and the other XDG dirs removed, and the socket under the
/// home too. It never looks at the Keitora home.
pub fn isolated_env(target: &IsolatedTarget, vars: &[(OsString, OsString)]) -> HerdrEnv {
    let mut env = HerdrEnv::base(target.bin.clone(), target.home.clone(), vars, |_| true);
    let socket = target.home.join("config").join("herdr").join("herdr.sock");
    env.set
        .push(("HERDR_SOCKET_PATH".to_string(), socket.into_os_string()));
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_unix_home_is_absolute_and_never_the_users_live_homes() {
        let vars = os(&[("HOME", "/Users/x")]);
        let ok = IsolatedTarget::new(
            "/b/keitora-herdr".into(),
            "/Users/x/.local/state/a".into(),
            &vars,
        );
        assert!(ok.is_ok(), "{ok:?}");
        for bad in [
            "/Users/x/.keitora/h",
            "/Users/x/.herdr",
            // The disk may tell no two cases apart.
            "/Users/x/.KEITORA/h",
            "/users/X/.Herdr",
            "relative/home",
        ] {
            assert!(
                IsolatedTarget::new("/b/keitora-herdr".into(), bad.into(), &vars).is_err(),
                "{bad}"
            );
        }
    }

    fn os(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    #[test]
    fn target_refuses_live_homes() {
        let vars = os(&[("USERPROFILE", r"C:\Users\x"), ("KEITORA_HOME", r"D:\kh")]);
        let try_home = |h: &str| IsolatedTarget::new("herdr.exe".into(), h.into(), &vars);
        for bad in [
            r"C:\Users\x\.keitora",
            r"C:\Users\x\.keitora\herdr",
            r"c:/users/X/.Keitora/herdr/iso",
            r"\\?\C:\Users\x\.herdr\iso",
            r"C:\Users\x\.herdr",
            r"D:\kh",
            r"D:\KH\herdr",
            r"relative\home",
            "",
        ] {
            assert!(matches!(try_home(bad), Err(HerdrError::Setup(_))), "{bad}");
        }
        for ok in [
            r"C:\Users\x\AppData\Local\Temp\keitora-perf\r1",
            r"C:\Users\x\.keitora-other",
            r"D:\khx",
            r"\\srv\share\a",
        ] {
            assert!(try_home(ok).is_ok(), "{ok}");
        }
        assert!(matches!(
            IsolatedTarget::new(PathBuf::new(), r"D:\scratch\iso".into(), &vars),
            Err(HerdrError::Setup(_))
        ));
    }

    #[test]
    fn isolated_env_points_everything_at_the_target_home() {
        let vars = os(&[
            ("USERPROFILE", r"C:\Users\x"),
            (
                "HERDR_SOCKET_PATH",
                r"C:\Users\x\.keitora\herdr\config\herdr\herdr.sock",
            ),
            ("herdr_log", "debug"),
            ("Keitora_Perf_Trace", r"D:\scratch\t"),
            ("XDG_DATA_HOME", r"D:\elsewhere"),
            ("XDG_CACHE_HOME", r"D:\elsewhere\cache"),
            ("PATH", "x"),
        ]);
        let target = IsolatedTarget::new(
            r"D:\scratch\herdr.exe".into(),
            r"D:\scratch\iso".into(),
            &vars,
        )
        .unwrap();
        let env = isolated_env(&target, &vars);
        let home = PathBuf::from(r"D:\scratch\iso");
        assert_eq!(env.exe, PathBuf::from(r"D:\scratch\herdr.exe"));
        assert_eq!(env.home, home);
        assert_eq!(env.state_dir(), home.join("state"));
        assert_eq!(
            env.remove,
            vec![
                "HERDR_SOCKET_PATH",
                "Keitora_Perf_Trace",
                "XDG_CACHE_HOME",
                "XDG_DATA_HOME",
                "herdr_log"
            ]
        );
        let set: Vec<(&str, PathBuf)> = env
            .set
            .iter()
            .map(|(k, v)| (k.as_str(), PathBuf::from(v)))
            .collect();
        let hc = home.join("config").join("herdr");
        assert_eq!(
            set,
            vec![
                ("XDG_CONFIG_HOME", home.join("config")),
                ("XDG_STATE_HOME", home.join("state")),
                ("HERDR_CONFIG_PATH", hc.join("config.toml")),
                ("HERDR_SOCKET_PATH", hc.join("herdr.sock")),
            ]
        );
        // Nothing points at the Keitora home.
        assert!(env
            .set
            .iter()
            .all(|(_, v)| !v.to_string_lossy().contains(".keitora")));
        // The removal runs before the setting, so the socket path is ours.
        let cmd = env.command(&["status", "server", "--json"]).unwrap();
        let sock: Vec<Option<String>> = cmd
            .get_envs()
            .filter(|(k, _)| k.to_string_lossy() == "HERDR_SOCKET_PATH")
            .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(
            sock,
            vec![Some(hc.join("herdr.sock").to_string_lossy().into_owned())]
        );
    }
}
