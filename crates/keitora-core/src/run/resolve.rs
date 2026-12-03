//! Resolving the Run settings: for each path, its flag, then the `--home` root's folder,
//! then its environment variable, then the OS default.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::guard::{self, Guard};
use super::{
    env_names, AgentDiscovery, HerdrSettings, HomePath, Homes, Knobs, Origins, OsDirs, PaneEnv,
    ProcessEnv, RunArgs, RunError, RunSettings, ServerLife, UserDirs,
};

/// The Run settings for `args` over the process environment `env` and this user's OS
/// folders. In a guarded test build (`keitora_tasks::guard_armed`) the user's real homes
/// are refused.
pub fn resolve(args: &RunArgs, env: &ProcessEnv) -> Result<RunSettings, RunError> {
    let os = OsDirs::current();
    let lookup = |k: &str| env.get(k);
    let (guard, real) = if keitora_tasks::guard_armed() {
        (Guard::Armed, guard::real_homes(&os, &lookup))
    } else {
        (Guard::Off, Vec::new())
    };
    let mut settings = resolve_with(args, &lookup, &os, &real, guard)?;
    settings.spawn_env = env.spawn_env();
    Ok(settings)
}

/// [`resolve`] over the environment `env`, the OS folders `os` and the real homes
/// `real_homes` (refused when `guard` is armed). Pure: the tests' entry point. The result's
/// `spawn_env` is empty: a closure cannot list the environment.
pub fn resolve_with(
    args: &RunArgs,
    env: &dyn Fn(&str) -> Option<OsString>,
    os: &OsDirs,
    real_homes: &[PathBuf],
    guard: Guard,
) -> Result<RunSettings, RunError> {
    let homes = homes(args, env, os)?;
    if !args.installed && !homes.origins.all_explicit() {
        return Err(RunError::NeedsHome {
            defaulted: homes.origins.defaulted(),
        });
    }
    if guard == Guard::Armed {
        if let Some(root) = &args.home_root {
            guard::refuse_overlap(root, real_homes)?;
        }
        guard::refuse_real_homes(&homes, real_homes)?;
    }
    Ok(RunSettings {
        homes: Some(homes),
        spawn_env: Default::default(),
        knobs: Knobs::from_env(env),
        app_version: args.app_version,
    })
}

impl Origins {
    fn all_explicit(self) -> bool {
        self.keitora_home && self.config_home && self.data_dir && self.user_home && self.herdr_home
    }

    /// Every path is the OS default: the run is on the user's own home.
    fn all_default(self) -> bool {
        !(self.keitora_home
            || self.config_home
            || self.data_dir
            || self.user_home
            || self.herdr_home)
    }
}

/// An environment override: unset when blank or not absolute.
fn usable(env: &dyn Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    keitora_tasks::usable_override(env(name)).map(PathBuf::from)
}

/// The profile folder as Keitora's root sees it: `USERPROFILE` on Windows, `HOME`
/// elsewhere, then the OS's.
fn profile(env: &dyn Fn(&str) -> Option<OsString>, os: &OsDirs) -> Option<PathBuf> {
    let var = if cfg!(windows) {
        env_names::USERPROFILE
    } else {
        env_names::HOME
    };
    usable(env, var).or_else(|| os.home.clone())
}

/// The first of `flag`, `root` and `var` that is set, else `path`'s OS default, and whether
/// it was explicit (anything but the OS default).
fn pick(
    flag: &Option<PathBuf>,
    root: Option<PathBuf>,
    var: Option<PathBuf>,
    default: impl FnOnce() -> Option<PathBuf>,
    path: HomePath,
) -> Result<(PathBuf, bool), RunError> {
    if let Some(p) = flag.clone().or(root).or(var) {
        return Ok((p, true));
    }
    default()
        .map(|p| (p, false))
        .ok_or(RunError::NoDefault(path.what))
}

fn homes(
    args: &RunArgs,
    env: &dyn Fn(&str) -> Option<OsString>,
    os: &OsDirs,
) -> Result<Homes, RunError> {
    let root = args.home_root.as_deref();
    let under = |sub: &str| root.map(|r| r.join(sub));

    let (keitora_home, k_explicit) = pick(
        &args.keitora_home,
        under("home"),
        usable(env, env_names::KEITORA_HOME),
        || profile(env, os).map(|p| p.join(".keitora")),
        HomePath::KEITORA_HOME,
    )?;
    let (config_home, c_explicit) = pick(
        &args.config_home,
        under("config"),
        usable(env, env_names::CONFIG_HOME),
        || os.config.clone(),
        HomePath::CONFIG_HOME,
    )?;

    // The data folder's variable is refused when relative, never silently dropped.
    let data_var = match env(env_names::DATA_DIR).filter(|v| !keitora_tasks::is_blank(v)) {
        Some(v) if !Path::new(&v).is_absolute() => {
            return Err(RunError::RelativeDataDir(PathBuf::from(v)))
        }
        v => v.map(PathBuf::from),
    };
    let state_base = usable(env, env_names::LOCALAPPDATA)
        .or_else(|| usable(env, env_names::XDG_STATE_HOME))
        .or_else(|| usable(env, env_names::HOME).map(|h| h.join(".local").join("state")))
        .or_else(|| os.data_local.clone())
        .or_else(|| os.state.clone());
    let (data_dir, d_explicit) = pick(
        &args.data_dir,
        under("data"),
        data_var,
        || state_base.as_ref().map(|b| b.join(args.data_dir_name)),
        HomePath::DATA_DIR,
    )?;

    let (user_home, u_explicit) = pick(
        &args.user_home,
        under("user"),
        usable(env, env_names::USER_HOME),
        || profile(env, os),
        HomePath::USER_HOME,
    )?;
    // Once the user home is given, the agent folders follow it: their variables could
    // otherwise reach the real profile.
    let agent_var = |name: &str| (!u_explicit).then(|| usable(env, name)).flatten();
    let os_local_data = root
        .is_none()
        .then(|| usable(env, env_names::LOCALAPPDATA).or_else(|| os.data_local.clone()));
    let os_local_data = os_local_data.flatten();
    let user = UserDirs {
        claude_config: agent_var(env_names::CLAUDE_CONFIG_DIR)
            .unwrap_or_else(|| user_home.join(".claude")),
        codex_home: agent_var(env_names::CODEX_HOME).unwrap_or_else(|| user_home.join(".codex")),
        antigravity_config: agent_var(env_names::ANTIGRAVITY_CONFIG_DIR),
        ubt_log: os_local_data
            .as_ref()
            .map(|d| d.join("UnrealBuildTool").join("Log.txt")),
        home: user_home,
    };

    // The default server home keeps the installed app's frozen layout under its data
    // folder, and is as explicit as that folder.
    let (herdr_home, h_explicit) = match (&args.herdr_home, under("herdr")) {
        (Some(p), _) => (p.clone(), true),
        (None, Some(p)) => (p, true),
        (None, None) => (super::DataLayout::new(&data_dir).herdr_home, d_explicit),
    };
    let herdr = HerdrSettings {
        bin: args.herdr_bin.clone(),
        stock_bin: usable(env, env_names::HERDR_BIN),
        home: herdr_home,
        api_socket: None,
        client_socket: None,
    };

    let agents = match (&args.agents, root) {
        (Some(a), _) => a.clone(),
        (None, Some(r)) => AgentDiscovery::Only(r.join("bin")),
        (None, None) => AgentDiscovery::Machine,
    };
    let pane_env = match (args.pane_env, root) {
        (Some(p), _) => p,
        (None, Some(_)) => PaneEnv::Process,
        (None, None) => match env(env_names::PANE_ENV) {
            None => PaneEnv::Stock,
            Some(v) => {
                let text = v.to_string_lossy().into_owned();
                PaneEnv::parse(&text).ok_or(RunError::BadPaneEnv(text))?
            }
        },
    };

    // Read under a `--home` root too: `scripts/test-home.ps1 -Launch harness` sets it to
    // `kill-on-close`, so a scripted harness run's server ends with the run (an app launch
    // there leaves it unset: detached, adopted by the next launch).
    let server_life = match env(env_names::SERVER_LIFE) {
        None => ServerLife::default(),
        Some(v) => {
            let text = v.to_string_lossy().into_owned();
            ServerLife::parse(&text).ok_or(RunError::BadServerLife(text))?
        }
    };

    let origins = Origins {
        keitora_home: k_explicit,
        config_home: c_explicit,
        data_dir: d_explicit,
        user_home: u_explicit,
        herdr_home: h_explicit,
    };
    // What only a run on the user's own home does: import the desktop app's data, leave
    // attention to another Keitora on the same hook rows, use the user's managed CLI copy
    // and say when the keitora CLI isn't on PATH.
    let own_home = origins.all_default();
    let managed_cli_base = own_home.then(|| os_local_data.clone()).flatten();
    Ok(Homes {
        keitora_home,
        config_home,
        data_dir,
        os_local_data,
        user,
        herdr,
        agents,
        pane_env,
        server_life,
        scan_processes: root.is_none(),
        first_run_import: own_home,
        defer_attention: own_home,
        managed_cli_base,
        cli_notice: own_home,
        origins,
    })
}
