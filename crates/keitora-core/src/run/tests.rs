use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::*;

/// An absolute path on this OS from a `/`-separated tail.
fn abs(tail: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(format!("C:/{tail}"))
    } else {
        PathBuf::from(format!("/{tail}"))
    }
}

fn env_of(vars: Vec<(&'static str, OsString)>) -> impl Fn(&str) -> Option<OsString> {
    move |k| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone())
}

fn os() -> OsDirs {
    OsDirs {
        home: Some(abs("Users/x")),
        config: Some(abs("Users/x/AppData/Roaming")),
        data_local: Some(abs("Users/x/AppData/Local")),
        state: None,
    }
}

/// The profile variable this OS reads, set to the OS home.
fn profile_env() -> Vec<(&'static str, OsString)> {
    let var = if cfg!(windows) {
        env_names::USERPROFILE
    } else {
        env_names::HOME
    };
    vec![
        (var, abs("Users/x").into_os_string()),
        (
            env_names::LOCALAPPDATA,
            abs("Users/x/AppData/Local").into_os_string(),
        ),
    ]
}

fn args() -> RunArgs {
    RunArgs {
        data_dir_name: "com.example.app",
        ..RunArgs::default()
    }
}

fn resolved(args: &RunArgs, vars: Vec<(&'static str, OsString)>) -> Result<RunSettings, RunError> {
    resolve_with(args, &env_of(vars), &os(), &[], Guard::Off)
}

fn homes_of(s: RunSettings) -> Homes {
    s.homes.expect("settings with homes")
}

/// The settings on by default only on the user's own home: the first run's import,
/// deferred attention, the managed CLI base, the CLI notice.
fn own_home_settings(h: &Homes) -> [bool; 4] {
    [
        h.first_run_import,
        h.defer_attention,
        h.managed_cli_base.is_some(),
        h.cli_notice,
    ]
}

const ON: [bool; 4] = [true; 4];
const OFF: [bool; 4] = [false; 4];

#[test]
fn an_uninstalled_build_without_a_home_is_refused_and_names_what_is_missing() {
    let err = resolved(&args(), profile_env()).unwrap_err();
    let RunError::NeedsHome { defaulted } = &err else {
        panic!("{err:?}");
    };
    assert_eq!(defaulted.len(), 5, "{defaulted:?}");
    let text = err.to_string();
    for want in [
        "--home <dir>",
        "--keitora-home",
        "--data-dir",
        "--user-home",
        "test-home.ps1",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    // Giving some paths leaves only the others named.
    let some = RunArgs {
        keitora_home: Some(abs("t/home")),
        config_home: Some(abs("t/config")),
        ..args()
    };
    let RunError::NeedsHome { defaulted } = resolved(&some, profile_env()).unwrap_err() else {
        panic!("not NeedsHome");
    };
    assert_eq!(defaulted.len(), 3, "{defaulted:?}");
    assert!(!defaulted.contains(&HomePath::KEITORA_HOME));
}

#[test]
fn the_app_s_version_is_carried_into_the_settings() {
    let s = resolved(
        &RunArgs {
            home_root: Some(abs("t/root")),
            app_version: "9.8.7",
            ..args()
        },
        profile_env(),
    )
    .unwrap();
    assert_eq!(s.app_version, "9.8.7");
    assert_eq!(RunSettings::demo().app_version, "");
}

#[test]
fn an_uninstalled_build_given_a_home_root_derives_every_path_under_it() {
    let root = abs("t/root");
    let h = homes_of(
        resolved(
            &RunArgs {
                home_root: Some(root.clone()),
                ..args()
            },
            profile_env(),
        )
        .unwrap(),
    );
    assert_eq!(h.keitora_home, root.join("home"));
    assert_eq!(h.config_home, root.join("config"));
    assert_eq!(h.data_dir, root.join("data"));
    assert_eq!(h.user.home, root.join("user"));
    assert_eq!(h.user.claude_config, root.join("user").join(".claude"));
    assert_eq!(h.user.codex_home, root.join("user").join(".codex"));
    assert_eq!(h.user.antigravity_config, None);
    assert_eq!(h.user.ubt_log, None);
    assert_eq!(h.herdr.home, root.join("herdr"));
    assert_eq!(h.agents, AgentDiscovery::Only(root.join("bin")));
    assert_eq!(h.pane_env, PaneEnv::Process);
    assert_eq!(h.os_local_data, None);
    assert!(!h.scan_processes);
    assert_eq!(
        h.registry(),
        root.join("config").join("keitora").join("keitora.toml")
    );
    assert_eq!(h.status_db(), root.join("home").join("status.db"));
    assert_eq!(own_home_settings(&h), OFF);
}

#[test]
fn an_uninstalled_build_with_every_override_set_is_accepted() {
    let mut vars = profile_env();
    vars.extend([
        (env_names::KEITORA_HOME, abs("t/k").into_os_string()),
        (env_names::CONFIG_HOME, abs("t/c").into_os_string()),
        (env_names::DATA_DIR, abs("t/d").into_os_string()),
        (env_names::USER_HOME, abs("t/u").into_os_string()),
    ]);
    let h = homes_of(resolved(&args(), vars).unwrap());
    assert_eq!(h.keitora_home, abs("t/k"));
    assert_eq!(h.config_home, abs("t/c"));
    assert_eq!(h.data_dir, abs("t/d"));
    assert_eq!(h.user.home, abs("t/u"));
    // The server home follows the given data folder.
    assert_eq!(h.herdr.home, abs("t/d").join("live-herdr").join("herdr"));
    assert!(h.data_dir_is_explicit());
}

#[test]
fn an_installed_build_defaults_to_the_os_profile_paths() {
    let installed = RunArgs {
        installed: true,
        ..args()
    };
    let h = homes_of(resolved(&installed, profile_env()).unwrap());
    let local = abs("Users/x/AppData/Local");
    assert_eq!(h.keitora_home, abs("Users/x").join(".keitora"));
    assert_eq!(h.config_home, abs("Users/x/AppData/Roaming"));
    assert_eq!(h.data_dir, local.join("com.example.app"));
    assert_eq!(h.user.home, abs("Users/x"));
    assert_eq!(h.user.claude_config, abs("Users/x").join(".claude"));
    assert_eq!(h.user.codex_home, abs("Users/x").join(".codex"));
    assert_eq!(
        h.user.ubt_log,
        Some(local.join("UnrealBuildTool").join("Log.txt"))
    );
    assert_eq!(h.os_local_data, Some(local));
    assert_eq!(h.agents, AgentDiscovery::Machine);
    assert!(h.scan_processes);
    assert_eq!(own_home_settings(&h), ON);
    assert_eq!(h.managed_cli_base, h.os_local_data);
}

#[test]
fn a_home_root_beats_the_environment_for_every_path() {
    let root = abs("t/root");
    let mut vars = profile_env();
    vars.extend([
        (
            env_names::KEITORA_HOME,
            abs("Users/x/.keitora").into_os_string(),
        ),
        (env_names::CONFIG_HOME, abs("Users/x/cfg").into_os_string()),
        (env_names::DATA_DIR, abs("Users/x/data").into_os_string()),
        (env_names::USER_HOME, abs("Users/x").into_os_string()),
        (
            env_names::CLAUDE_CONFIG_DIR,
            abs("Users/x/.claude").into_os_string(),
        ),
        (
            env_names::CODEX_HOME,
            abs("Users/x/.codex").into_os_string(),
        ),
        (env_names::PANE_ENV, OsString::from("stock")),
    ]);
    let h = homes_of(
        resolved(
            &RunArgs {
                home_root: Some(root.clone()),
                ..args()
            },
            vars,
        )
        .unwrap(),
    );
    for p in [
        &h.keitora_home,
        &h.config_home,
        &h.data_dir,
        &h.user.home,
        &h.user.claude_config,
        &h.user.codex_home,
        &h.herdr.home,
    ] {
        assert!(p.starts_with(&root), "{p:?}");
    }
    assert_eq!(h.pane_env, PaneEnv::Process);
}

#[test]
fn a_specific_flag_beats_a_home_root() {
    let root = abs("t/root");
    let a = RunArgs {
        home_root: Some(root.clone()),
        data_dir: Some(abs("t/elsewhere")),
        herdr_home: Some(abs("t/server")),
        agents: Some(AgentDiscovery::Machine),
        pane_env: Some(PaneEnv::Stock),
        ..args()
    };
    let h = homes_of(resolved(&a, profile_env()).unwrap());
    assert_eq!(h.data_dir, abs("t/elsewhere"));
    assert_eq!(h.herdr.home, abs("t/server"));
    assert_eq!(h.agents, AgentDiscovery::Machine);
    assert_eq!(h.pane_env, PaneEnv::Stock);
    assert_eq!(h.keitora_home, root.join("home"));
}

#[test]
fn with_an_explicit_user_home_the_agent_dirs_ignore_their_env_vars() {
    let mut vars = profile_env();
    vars.extend([
        (
            env_names::CLAUDE_CONFIG_DIR,
            abs("Users/x/.claude").into_os_string(),
        ),
        (
            env_names::CODEX_HOME,
            abs("Users/x/.codex").into_os_string(),
        ),
        (
            env_names::ANTIGRAVITY_CONFIG_DIR,
            abs("Users/x/agy").into_os_string(),
        ),
    ]);
    let a = RunArgs {
        installed: true,
        user_home: Some(abs("t/u")),
        ..args()
    };
    let h = homes_of(resolved(&a, vars).unwrap());
    assert_eq!(h.user.claude_config, abs("t/u").join(".claude"));
    assert_eq!(h.user.codex_home, abs("t/u").join(".codex"));
    assert_eq!(h.user.antigravity_config, None);
    assert_eq!(
        h.user.claude_projects(),
        abs("t/u").join(".claude").join("projects")
    );
    assert!(h.user.agy_state_dir().starts_with(abs("t/u")));
}

#[test]
fn without_an_explicit_user_home_the_agent_dirs_come_from_their_env_vars() {
    let mut vars = profile_env();
    vars.extend([
        (
            env_names::CLAUDE_CONFIG_DIR,
            abs("t/claude").into_os_string(),
        ),
        (env_names::CODEX_HOME, abs("t/codex").into_os_string()),
        (
            env_names::ANTIGRAVITY_CONFIG_DIR,
            abs("t/agy").into_os_string(),
        ),
    ]);
    let a = RunArgs {
        installed: true,
        ..args()
    };
    let h = homes_of(resolved(&a, vars).unwrap());
    assert_eq!(h.user.claude_config, abs("t/claude"));
    assert_eq!(h.user.codex_home, abs("t/codex"));
    assert_eq!(h.user.antigravity_config, Some(abs("t/agy")));
}

#[test]
fn a_blank_or_relative_override_counts_as_unset() {
    for bad in ["", "   ", "relative/home", "~/x"] {
        let mut vars = profile_env();
        vars.extend([
            (env_names::KEITORA_HOME, OsString::from(bad)),
            (env_names::CONFIG_HOME, OsString::from(bad)),
            (env_names::USER_HOME, OsString::from(bad)),
            (env_names::CODEX_HOME, OsString::from(bad)),
        ]);
        let a = RunArgs {
            installed: true,
            ..args()
        };
        let h = homes_of(resolved(&a, vars).unwrap());
        assert_eq!(h.keitora_home, abs("Users/x").join(".keitora"), "{bad:?}");
        assert_eq!(h.config_home, abs("Users/x/AppData/Roaming"), "{bad:?}");
        assert_eq!(h.user.home, abs("Users/x"), "{bad:?}");
        assert_eq!(h.user.codex_home, abs("Users/x").join(".codex"), "{bad:?}");
        assert_eq!(own_home_settings(&h), ON, "{bad:?}");
    }
}

#[test]
fn a_relative_data_dir_is_an_error() {
    let mut vars = profile_env();
    vars.push((env_names::DATA_DIR, OsString::from("sandbox")));
    let err = resolved(
        &RunArgs {
            installed: true,
            ..args()
        },
        vars,
    )
    .unwrap_err();
    assert_eq!(err, RunError::RelativeDataDir(PathBuf::from("sandbox")));
    assert!(err.to_string().contains(env_names::DATA_DIR));
}

#[test]
fn the_pane_env_is_stock_by_default_and_process_under_a_home_root() {
    let installed = RunArgs {
        installed: true,
        ..args()
    };
    assert_eq!(
        homes_of(resolved(&installed, profile_env()).unwrap()).pane_env,
        PaneEnv::Stock
    );
    let mut vars = profile_env();
    vars.push((env_names::PANE_ENV, OsString::from("process")));
    assert_eq!(
        homes_of(resolved(&installed, vars).unwrap()).pane_env,
        PaneEnv::Process
    );
    let rooted = RunArgs {
        home_root: Some(abs("t/root")),
        ..args()
    };
    assert_eq!(
        homes_of(resolved(&rooted, profile_env()).unwrap()).pane_env,
        PaneEnv::Process
    );
}

#[test]
fn the_server_outlives_the_app_unless_the_launch_env_ends_it_with_the_app() {
    let installed = RunArgs {
        installed: true,
        ..args()
    };
    assert_eq!(
        homes_of(resolved(&installed, profile_env()).unwrap()).server_life,
        ServerLife::Detached
    );
    // A test launcher ends it with the app, under a `--home` root too.
    let rooted = RunArgs {
        home_root: Some(abs("t/root")),
        ..args()
    };
    for a in [&installed, &rooted] {
        let mut vars = profile_env();
        vars.push((env_names::SERVER_LIFE, OsString::from("kill-on-close")));
        let h = homes_of(resolved(a, vars).unwrap());
        assert_eq!(h.server_life, ServerLife::KillOnClose);
        let s = ServerSettings::from_homes(&h, &abs("app/herdr/keitora-herdr.exe"));
        assert_eq!(s.life, ServerLife::KillOnClose);
    }
    let mut vars = profile_env();
    vars.push((env_names::SERVER_LIFE, OsString::from("forever")));
    let err = resolved(&installed, vars).unwrap_err();
    assert_eq!(err, RunError::BadServerLife("forever".into()));
    assert!(err.to_string().contains(env_names::SERVER_LIFE));
}

#[test]
fn an_unknown_pane_env_is_an_error() {
    let mut vars = profile_env();
    vars.push((env_names::PANE_ENV, OsString::from("registry")));
    let err = resolved(
        &RunArgs {
            installed: true,
            ..args()
        },
        vars,
    )
    .unwrap_err();
    assert_eq!(err, RunError::BadPaneEnv("registry".into()));
}

#[test]
fn only_a_given_data_dir_is_explicit() {
    let installed = RunArgs {
        installed: true,
        ..args()
    };
    let h = homes_of(resolved(&installed, profile_env()).unwrap());
    assert!(!h.data_dir_is_explicit());
    let given = RunArgs {
        data_dir: Some(abs("t/d")),
        ..installed
    };
    let h = homes_of(resolved(&given, profile_env()).unwrap());
    assert!(h.data_dir_is_explicit());
}

#[test]
fn the_default_server_home_keeps_the_frozen_live_herdr_path() {
    let installed = RunArgs {
        installed: true,
        ..args()
    };
    let h = homes_of(resolved(&installed, profile_env()).unwrap());
    assert_eq!(h.herdr.home, h.data_dir.join("live-herdr").join("herdr"));
}

#[test]
fn only_a_fully_default_home_turns_on_the_own_home_settings() {
    let installed = RunArgs {
        installed: true,
        ..args()
    };
    let h = homes_of(resolved(&installed, profile_env()).unwrap());
    assert_eq!(own_home_settings(&h), ON);
    let one_flag = [
        RunArgs {
            keitora_home: Some(abs("t/k")),
            ..installed.clone()
        },
        RunArgs {
            config_home: Some(abs("t/c")),
            ..installed.clone()
        },
        RunArgs {
            data_dir: Some(abs("t/d")),
            ..installed.clone()
        },
        RunArgs {
            user_home: Some(abs("t/u")),
            ..installed.clone()
        },
        RunArgs {
            herdr_home: Some(abs("t/h")),
            ..installed.clone()
        },
    ];
    for a in one_flag {
        let h = homes_of(resolved(&a, profile_env()).unwrap());
        assert_eq!(own_home_settings(&h), OFF, "{a:?}");
    }
}

#[test]
fn demo_settings_have_no_homes() {
    assert!(RunSettings::demo().homes.is_none());
    let env = ProcessEnv::of(vec![(env_names::LOG.into(), "debug".into())]);
    let s = RunSettings::without_homes(&env);
    assert!(s.homes.is_none());
    assert_eq!(s.knobs.log_filter.as_deref(), Some("debug"));
}

#[test]
fn the_knobs_come_from_the_environment() {
    let vars: Vec<(&'static str, OsString)> = vec![
        (env_names::LOG, "warn".into()),
        (env_names::LOG_STYLE, "never".into()),
        (env_names::UPDATE_URL, "https://example.com/feed".into()),
        (env_names::REDUCED_MOTION, "1".into()),
        (env_names::MARQUEE, "off".into()),
        (env_names::A11Y, "off".into()),
        (env_names::AFTER_PID, "4242".into()),
        (env_names::NO_AGENT_INTEGRATION, "1".into()),
    ];
    let k = Knobs::from_env(&env_of(vars));
    assert_eq!(k.log_filter.as_deref(), Some("warn"));
    assert_eq!(k.log_style.as_deref(), Some("never"));
    assert_eq!(k.update_url.as_deref(), Some("https://example.com/feed"));
    assert_eq!(k.reduced_motion.as_deref(), Some("1"));
    assert_eq!(k.marquee.as_deref(), Some("off"));
    assert_eq!(k.a11y.as_deref(), Some("off"));
    assert_eq!(k.after_pid, Some(4242));
    assert!(k.no_agent_integration);
    assert_eq!(Knobs::from_env(&env_of(vec![])), Knobs::default());
}

#[test]
fn real_homes_cover_the_profile_config_and_app_data_folders() {
    let homes = real_homes(&os(), &env_of(profile_env()));
    let has = |p: PathBuf| homes.contains(&p);
    assert!(has(abs("Users/x/AppData/Roaming").join("keitora")));
    assert!(has(abs("Users/x/AppData/Local").join("keitora")));
    for sub in [".keitora", ".herdr", ".claude", ".codex", ".gemini"] {
        assert!(has(abs("Users/x").join(sub)), "{sub}");
    }
    for name in [
        "com.keitora.dispatch",
        "com.keitora.gpui-preview",
        "keitora-gpui-poc",
    ] {
        assert!(has(abs("Users/x/AppData/Local").join(name)), "{name}");
    }
    // An override variable never names a real home: a Test home sets them.
    let with_override = {
        let mut v = profile_env();
        v.push((env_names::KEITORA_HOME, abs("t/k").into_os_string()));
        real_homes(&os(), &env_of(v))
    };
    assert!(!with_override.iter().any(|h| h.starts_with(abs("t"))));
}

#[test]
fn a_data_folder_under_the_home_state_dir_is_a_real_home() {
    let homes = real_homes(&os(), &env_of(profile_env()));
    for name in [
        "com.keitora.dispatch",
        "com.keitora.gpui-preview",
        "keitora-gpui-poc",
    ] {
        let dir = abs("Users/x/.local/state").join(name);
        assert!(homes.contains(&dir), "{name}");
    }
}

#[test]
fn an_xdg_state_home_names_real_homes() {
    let with = |value: OsString| {
        let mut v = profile_env();
        v.push((env_names::XDG_STATE_HOME, value));
        real_homes(&os(), &env_of(v))
    };
    let dir = abs("s/state/com.keitora.dispatch");
    assert!(with(abs("s/state").into_os_string()).contains(&dir));
    let plain = real_homes(&os(), &env_of(profile_env()));
    for unusable in ["", "  "] {
        assert_eq!(with(unusable.into()), plain, "{unusable:?}");
    }
}

#[test]
fn an_armed_guard_refuses_the_default_mac_data_folder() {
    let data_dir = abs("Users/x/.local/state/com.keitora.dispatch");
    let a = RunArgs {
        installed: true,
        keitora_home: Some(abs("t/k")),
        config_home: Some(abs("t/c")),
        user_home: Some(abs("t/u")),
        herdr_home: Some(abs("t/h")),
        data_dir: Some(data_dir.clone()),
        ..args()
    };
    let err = resolve_with(&a, &env_of(profile_env()), &os(), &real(), Guard::Armed).unwrap_err();
    let RunError::RealHome { path, .. } = err else {
        panic!("{err:?}");
    };
    assert_eq!(path, data_dir);
}

#[test]
fn the_old_app_s_mac_folders_are_listed() {
    let folders = guard::mac_app_folders(&abs("Users/x"));
    let library = abs("Users/x/Library");
    for tail in [
        "Logs/com.keitora.dispatch",
        "Caches/com.keitora.dispatch",
        "WebKit/com.keitora.dispatch",
        "Saved Application State/com.keitora.dispatch.savedState",
    ] {
        assert!(folders.contains(&library.join(tail)), "{tail}");
    }
    let listed = real_homes(&os(), &env_of(profile_env()));
    assert_eq!(
        folders.iter().all(|f| listed.contains(f)),
        cfg!(target_os = "macos")
    );
}

fn real() -> Vec<PathBuf> {
    real_homes(&os(), &env_of(profile_env()))
}

#[test]
fn an_armed_guard_refuses_a_data_dir_inside_a_real_home() {
    let a = RunArgs {
        installed: true,
        keitora_home: Some(abs("t/k")),
        config_home: Some(abs("t/c")),
        user_home: Some(abs("t/u")),
        herdr_home: Some(abs("t/h")),
        data_dir: Some(abs("Users/x/.keitora/gpui")),
        ..args()
    };
    let err = resolve_with(&a, &env_of(profile_env()), &os(), &real(), Guard::Armed).unwrap_err();
    let RunError::RealHome { path, home } = err else {
        panic!("{err:?}");
    };
    assert_eq!(path, abs("Users/x/.keitora/gpui"));
    assert_eq!(home, abs("Users/x").join(".keitora"));
}

#[test]
fn an_armed_guard_refuses_a_home_root_that_holds_a_real_home() {
    let a = RunArgs {
        home_root: Some(abs("Users/x")),
        ..args()
    };
    let rooted = RunArgs {
        home_root: Some(abs("t/root")),
        user_home: Some(abs("Users/x")),
        ..args()
    };
    for a in [a, rooted] {
        let err =
            resolve_with(&a, &env_of(profile_env()), &os(), &real(), Guard::Armed).unwrap_err();
        assert!(matches!(err, RunError::RealHome { .. }), "{a:?}: {err:?}");
    }
}

#[test]
fn an_armed_guard_accepts_a_home_root_in_the_temp_dir() {
    let temp = tempfile::TempDir::new().expect("a temp dir");
    let a = RunArgs {
        home_root: Some(temp.path().to_path_buf()),
        ..args()
    };
    // Through `resolve`: this crate's tests run guarded, against this user's real homes.
    assert!(keitora_tasks::guard_armed());
    let s = resolve(&a, &ProcessEnv::of(Vec::new())).expect("a temp root is no real home");
    assert_eq!(homes_of(s).data_dir, temp.path().join("data"));
}

#[test]
fn the_path_roots_are_the_homes_keitora_config_and_profile_folders() {
    let temp = tempfile::TempDir::new().expect("a temp dir");
    let a = RunArgs {
        home_root: Some(temp.path().to_path_buf()),
        ..args()
    };
    let h = homes_of(resolve(&a, &ProcessEnv::of(Vec::new())).expect("a temp root"));
    let roots = h.path_roots();
    assert_eq!(roots.keitora_home(), h.keitora_home);
    assert_eq!(roots.config_home(), h.config_home);
    assert_eq!(roots.user_profile(), h.user.home);
    assert_eq!(roots.registry_path(), h.registry());
    assert_eq!(roots.status_db(), h.status_db());
    assert_eq!(
        roots.expand_tilde("~/.keitora/proj"),
        temp.path().join("home").join("proj")
    );
}

#[test]
fn a_disarmed_guard_accepts_real_homes() {
    let a = RunArgs {
        installed: true,
        ..args()
    };
    let h = homes_of(resolve_with(&a, &env_of(profile_env()), &os(), &real(), Guard::Off).unwrap());
    assert_eq!(own_home_settings(&h), ON);
    assert!(Path::new(&h.keitora_home).ends_with(".keitora"));
}

#[test]
fn an_installed_build_is_a_release_build_with_the_bundled_herdr() {
    assert!(!installed_build(None));
    let temp = tempfile::TempDir::new().expect("a temp dir");
    assert!(!installed_build(Some(&temp.path().join("app.exe"))));
}

/// Every clippy.toml that lints a crate below `main` bans the environment and OS-folder
/// reads: the workspace's, and keitora-live's own (which shadows the workspace's).
#[test]
fn every_clippy_toml_bans_env_reads() {
    const BANNED: [&str; 13] = [
        "std::env::var",
        "std::env::var_os",
        "std::env::vars",
        "std::env::vars_os",
        "std::env::set_var",
        "std::env::remove_var",
        "std::env::home_dir",
        "dirs::home_dir",
        "dirs::config_dir",
        "dirs::data_dir",
        "dirs::data_local_dir",
        "dirs::state_dir",
        "dirs::cache_dir",
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for file in ["clippy.toml", "crates/keitora-live/clippy.toml"] {
        let text =
            std::fs::read_to_string(root.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        for path in BANNED {
            assert!(
                text.contains(&format!("path = \"{path}\"")),
                "{file} does not ban {path}"
            );
        }
    }
}

#[test]
fn a_home_root_s_server_runs_in_its_herdr_folder_with_the_process_env() {
    let a = RunArgs {
        home_root: Some(abs("t/root")),
        ..args()
    };
    let h = homes_of(resolved(&a, profile_env()).unwrap());
    let bundled = abs("app/herdr/keitora-herdr.exe");
    let s = ServerSettings::from_homes(&h, &bundled);
    assert_eq!(s.home, abs("t/root").join("herdr"));
    assert_eq!(s.bin, bundled);
    assert_eq!(s.pane_env, PaneEnv::Process);
    assert_eq!(s.life, ServerLife::Detached);
    // A given herdr build wins over the bundled one.
    let a = RunArgs {
        herdr_bin: Some(abs("dev/keitora-herdr.exe")),
        ..a
    };
    let h = homes_of(resolved(&a, profile_env()).unwrap());
    assert_eq!(
        ServerSettings::from_homes(&h, &bundled).bin,
        abs("dev/keitora-herdr.exe")
    );
}
