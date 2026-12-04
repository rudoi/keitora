//! A run on a Test home: the Run settings an in-process test builds its home from, and the
//! command line and environment a spawned app (or a flow's child) gets. Both re-check the
//! rails first, so every build and every spawn is refused once the Test home overlaps a real
//! home.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

// The host's system variables a run on a Test home keeps: nothing in them names a home.
use keitora_core::run::env_names::SYSTEM_VARS;
use keitora_core::run::{
    env_names, resolve_with, Guard, OsDirs, ProcessEnv, RunArgs, RunSettings, SpawnEnv,
};

use crate::rails::LiveHomes;
use crate::TestHome;

/// The flag that puts every path of a run under one root (`<root>/herdr` is the server's
/// home, and the panes take this process's environment).
pub const HOME_FLAG: &str = "--home";

impl TestHome {
    /// The Run settings of a run on this Test home: every path under its root, the agents
    /// found only in `bin`, the panes on this process's environment, and [`launch_env`] as
    /// the environment children inherit. Resolved the way the app resolves its own, with
    /// the user's real homes refused.
    ///
    /// [`launch_env`]: TestHome::launch_env
    pub fn run_settings(&self) -> Result<RunSettings, String> {
        self.run_settings_in(&LiveHomes::from_env())
    }

    pub(crate) fn run_settings_in(&self, live: &LiveHomes) -> Result<RunSettings, String> {
        self.recheck(live)?;
        let env = ProcessEnv::of(self.env_pairs());
        let mut settings = resolve_with(
            &run_args(&self.launch_args()),
            &|k| env.get(k),
            &OsDirs::default(),
            live.paths(),
            Guard::Armed,
        )
        .map_err(|e| e.to_string())?;
        settings.spawn_env = env.spawn_env();
        Ok(settings)
    }

    /// The environment a spawned `keitora-app`, harness or flow child gets on this Test
    /// home, and nothing else of this process's: the host's system variables, `PATH` led by
    /// `bin`, `TEMP`/`TMP`, the profile variables, and the Run settings' own variables.
    pub fn launch_env(&self) -> Result<Vec<(OsString, OsString)>, String> {
        self.launch_env_in(&LiveHomes::from_env())
    }

    pub(crate) fn launch_env_in(
        &self,
        live: &LiveHomes,
    ) -> Result<Vec<(OsString, OsString)>, String> {
        self.recheck(live)?;
        Ok(self.env_pairs())
    }

    /// The command line a spawned app gets: `--home <root>`.
    pub fn launch_args(&self) -> Vec<OsString> {
        vec![HOME_FLAG.into(), self.root.clone().into_os_string()]
    }

    fn env_pairs(&self) -> Vec<(OsString, OsString)> {
        let system = host_system_vars();
        let system_root = system.get("SystemRoot").map(PathBuf::from);
        let mut env = system.pairs().to_vec();
        let mut path = vec![self.bin()];
        if cfg!(windows) {
            path.extend(
                system_root
                    .map(|r| [r.join("System32"), r])
                    .into_iter()
                    .flatten(),
            );
        } else {
            path.extend(["/usr/bin", "/bin"].map(PathBuf::from));
        }
        let path = std::env::join_paths(path).unwrap_or_default();
        let appdata = self.user().join("AppData");
        let pairs: [(&str, OsString); 14] = [
            (env_names::PATH, path),
            ("TEMP", self.tmp().into()),
            ("TMP", self.tmp().into()),
            (env_names::HOME, self.user().into()),
            (env_names::USERPROFILE, self.user().into()),
            ("APPDATA", appdata.join("Roaming").into()),
            (env_names::LOCALAPPDATA, appdata.join("Local").into()),
            (env_names::KEITORA_HOME, self.home().into()),
            (env_names::CONFIG_HOME, self.config_home().into()),
            (env_names::DATA_DIR, self.data().into()),
            (env_names::USER_HOME, self.user().into()),
            (env_names::CODEX_HOME, self.codex_home().into()),
            (env_names::CLAUDE_CONFIG_DIR, self.claude_config().into()),
            (env_names::PANE_ENV, "process".into()),
        ];
        env.extend(pairs.into_iter().map(|(k, v)| (OsString::from(k), v)));
        env
    }
}

/// The host's [`SYSTEM_VARS`] that are set.
// The system variables are the one thing a Test home's environment takes from the host.
#[allow(clippy::disallowed_methods)]
fn host_system_vars() -> SpawnEnv {
    SpawnEnv::new(
        SYSTEM_VARS
            .into_iter()
            .filter_map(|k| std::env::var_os(k).map(|v| (k.into(), v)))
            .collect(),
    )
}

/// The Run-settings flags in `args` (what [`TestHome::launch_args`] passes): a development
/// build, rooted at the `--home` value.
pub(crate) fn run_args(args: &[OsString]) -> RunArgs {
    let home_root = args
        .iter()
        .position(|a| a.as_os_str() == OsStr::new(HOME_FLAG))
        .and_then(|i| args.get(i + 1))
        .map(|root| Path::new(root).to_path_buf());
    RunArgs {
        home_root,
        ..RunArgs::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_core::run::{AgentDiscovery, PaneEnv};
    use keitora_surfaces::World;
    use keitora_tasks::path_key::inside;

    fn standard(tmp: &Path) -> TestHome {
        TestHome::create(&tmp.join("th"), &World::standard()).unwrap()
    }

    #[test]
    fn the_run_settings_put_every_path_in_the_test_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let settings = th.run_settings().unwrap();
        let homes = settings.homes.as_ref().unwrap();
        assert_eq!(homes.keitora_home, th.home());
        assert_eq!(homes.config_home, th.config_home());
        assert_eq!(homes.registry(), th.registry());
        assert_eq!(homes.data_dir, th.data());
        assert_eq!(homes.user.home, th.user());
        assert_eq!(homes.user.claude_config, th.claude_config());
        assert_eq!(homes.user.codex_home, th.codex_home());
        assert_eq!(homes.herdr.home, th.herdr_home());
        assert_eq!(homes.herdr.bin, None);
        assert_eq!(homes.agents, AgentDiscovery::Only(th.bin()));
        assert_eq!(homes.pane_env, PaneEnv::Process);
        assert!(!homes.scan_processes);
        assert!(!homes.first_run_import && !homes.defer_attention && !homes.cli_notice);
        assert_eq!(homes.managed_cli_base, None);
        assert_eq!(
            settings.spawn_env.get(env_names::KEITORA_HOME),
            Some(th.home().as_os_str())
        );
    }

    #[test]
    fn launch_env_resolves_back_to_the_same_run_settings() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let settings = th.run_settings().unwrap();
        let env = ProcessEnv::of(th.launch_env().unwrap());
        // What a spawned app resolves from the command line and environment it is given.
        let spawned = resolve_with(
            &run_args(&th.launch_args()),
            &|k| env.get(k),
            &OsDirs::default(),
            &[],
            Guard::Off,
        )
        .unwrap();
        assert_eq!(spawned.homes, settings.homes);
        assert_eq!(spawned.knobs, settings.knobs);
        assert_eq!(env.spawn_env(), settings.spawn_env);
        // The environment alone names the same homes (a flow child gets no flags).
        let from_env = resolve_with(
            &RunArgs::default(),
            &|k| env.get(k),
            &OsDirs::default(),
            &[],
            Guard::Off,
        )
        .unwrap();
        let (a, b) = (
            from_env.homes.as_ref().unwrap(),
            settings.homes.as_ref().unwrap(),
        );
        assert_eq!(a.keitora_home, b.keitora_home);
        assert_eq!(a.config_home, b.config_home);
        assert_eq!(a.data_dir, b.data_dir);
        assert_eq!(a.user.home, b.user.home);
        assert_eq!(a.user.claude_config, b.user.claude_config);
        assert_eq!(a.user.codex_home, b.user.codex_home);
        assert_eq!(a.pane_env, b.pane_env);
        // Without the flag, the profile's local app data (inside the Test home) is the OS
        // local base; under `--home` there is none.
        let ubt = a.user.ubt_log.as_deref().unwrap();
        assert!(inside(th.root(), ubt), "{}", ubt.display());
    }

    #[test]
    fn launch_env_names_no_real_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let env = SpawnEnv::new(th.launch_env().unwrap());
        let system_root = env.get("SystemRoot").map(PathBuf::from);
        for (k, v) in env.pairs() {
            let name = k.to_string_lossy();
            if SYSTEM_VARS.iter().any(|s| s.eq_ignore_ascii_case(&name)) {
                continue;
            }
            if name == env_names::PANE_ENV {
                assert_eq!(v, "process");
                continue;
            }
            if name == env_names::PATH {
                let parts: Vec<PathBuf> = std::env::split_paths(v).collect();
                assert_eq!(parts[0], th.bin(), "bin leads PATH");
                for p in &parts[1..] {
                    let system = system_root.as_ref().is_some_and(|r| p.starts_with(r))
                        || (!cfg!(windows)
                            && (p == Path::new("/usr/bin") || p == Path::new("/bin")));
                    assert!(system, "PATH holds {}", p.display());
                }
                continue;
            }
            assert!(
                inside(th.root(), Path::new(v)),
                "{name} is {}, outside the Test home",
                Path::new(v).display()
            );
        }
        for absent in [
            "KEITORA_PROJECT",
            "HERDR_SOCKET_PATH",
            "HERDR_CONFIG_PATH",
            "XDG_CONFIG_HOME",
        ] {
            assert_eq!(env.get(absent), None, "{absent}");
        }
        assert_eq!(env.get(env_names::DATA_DIR), Some(th.data().as_os_str()));
    }

    /// What a Test-home launch hands its children is exactly the host's system variables
    /// and the Test home's own: nothing inherited, so no `HERDR_*` and no other home.
    #[test]
    fn launch_env_holds_only_the_system_and_test_home_variables() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let env = th.launch_env().unwrap();
        let own = [
            env_names::PATH,
            "TEMP",
            "TMP",
            env_names::HOME,
            env_names::USERPROFILE,
            "APPDATA",
            env_names::LOCALAPPDATA,
            env_names::KEITORA_HOME,
            env_names::CONFIG_HOME,
            env_names::DATA_DIR,
            env_names::USER_HOME,
            env_names::CODEX_HOME,
            env_names::CLAUDE_CONFIG_DIR,
            env_names::PANE_ENV,
        ];
        for (k, _) in &env {
            let name = k.to_string_lossy();
            let known = SYSTEM_VARS
                .iter()
                .chain(own.iter())
                .any(|n| n.eq_ignore_ascii_case(&name));
            assert!(known, "{name} is not a Test-home launch variable");
            assert!(
                !name.to_ascii_uppercase().starts_with("HERDR_"),
                "{name} leaked into the launch env"
            );
        }
        // Each one once: a child never sees two values for one name.
        let mut names: Vec<String> = env
            .iter()
            .map(|(k, _)| k.to_string_lossy().to_ascii_uppercase())
            .collect();
        names.sort();
        let n = names.len();
        names.dedup();
        assert_eq!(names.len(), n, "{names:?}");
    }

    /// The agents' homes (where Claude and Codex write their transcripts) and the profile a
    /// pane sees are the Test home's.
    #[test]
    fn launch_env_puts_the_agents_and_the_profile_in_the_test_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let env = SpawnEnv::new(th.launch_env().unwrap());
        let appdata = th.user().join("AppData");
        for (name, want) in [
            (env_names::CODEX_HOME, th.codex_home()),
            (env_names::CLAUDE_CONFIG_DIR, th.claude_config()),
            (env_names::HOME, th.user()),
            (env_names::USERPROFILE, th.user()),
            ("APPDATA", appdata.join("Roaming")),
            (env_names::LOCALAPPDATA, appdata.join("Local")),
            (env_names::KEITORA_HOME, th.home()),
            (env_names::CONFIG_HOME, th.config_home()),
        ] {
            assert_eq!(env.get(name), Some(want.as_os_str()), "{name}");
        }
    }

    #[test]
    fn launch_args_root_the_run_at_the_test_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let args = th.launch_args();
        assert_eq!(args, [OsString::from("--home"), th.root().into()]);
        assert_eq!(run_args(&args).home_root.as_deref(), Some(th.root()));
        assert!(!run_args(&args).installed);
    }

    #[test]
    fn run_settings_refuses_a_root_overlapping_a_real_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        for real in [
            tmp.path().to_path_buf(),
            th.root().to_path_buf(),
            th.claude_config(),
            th.data(),
        ] {
            let live = LiveHomes::new(vec![real.clone()]);
            let err = th.run_settings_in(&live).unwrap_err();
            assert!(err.contains("overlaps"), "{}: {err}", real.display());
            assert!(th.launch_env_in(&live).is_err(), "{}", real.display());
        }
        th.run_settings_in(&LiveHomes::new(vec![tmp.path().join("live")]))
            .unwrap();
    }

    #[test]
    fn the_settings_resolver_refuses_a_real_home_under_the_root_too() {
        // The resolver's own refusal, which the rails stand in front of: the settings for
        // this root are refused when a real home lies inside it.
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let env = ProcessEnv::of(th.env_pairs());
        let err = resolve_with(
            &run_args(&th.launch_args()),
            &|k| env.get(k),
            &OsDirs::default(),
            &[th.codex_home()],
            Guard::Armed,
        )
        .unwrap_err();
        assert!(err.to_string().contains("overlaps the real home"), "{err}");
    }

    #[test]
    fn a_test_home_whose_registry_reaches_outside_gets_no_settings() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let mut registry = keitora_tasks::UserConfig::load_from(&th.registry()).unwrap();
        registry.codex.path = Some(
            tmp.path()
                .join(crate::layout::exe_name("codex"))
                .to_string_lossy()
                .into(),
        );
        registry.save_to(&th.registry()).unwrap();
        let err = th.run_settings().unwrap_err();
        assert!(err.contains("[codex] path"), "{err}");
        assert!(th.launch_env().is_err());
    }
}
