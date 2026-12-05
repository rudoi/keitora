use super::*;
use std::collections::HashMap;
use std::ffi::OsStr;

fn os_vars(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect()
}

#[cfg(windows)]
const PROFILE: &str = r"C:\Users\x";
#[cfg(windows)]
const HOME: &str = concat!(
    r"C:\Users\x\AppData\Local\Temp\keitora-perf\",
    "kgp-a1b2c3d4"
);
#[cfg(windows)]
const BIN: &str = r"D:\scratch\herdr-target\release\herdr.exe";
/// The fork's release binary, as the isolated side may run it.
#[cfg(windows)]
const FORK_BIN: &str = r"D:\scratch\herdr-build\target-stream\release\keitora-herdr.exe";
#[cfg(windows)]
const LIVE_EXE: &str =
    r"C:\Users\x\.herdr\packages\standalone\releases\0.9.5-x86_64-pc-windows-msvc\herdr.exe";
#[cfg(not(windows))]
const PROFILE: &str = "/Users/x";
#[cfg(not(windows))]
const HOME: &str = "/private/tmp/keitora-perf/kgp-a1b2c3d4";
#[cfg(not(windows))]
const BIN: &str = "/opt/keitora-test/keitora-herdr";
/// The variable that names the profile.
const PROFILE_VAR: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
const CHILD_PID: u32 = 7000;

#[cfg(windows)]
fn kh() -> PathBuf {
    PathBuf::from(PROFILE).join(".keitora")
}

fn target() -> IsolatedTarget {
    target_for(BIN)
}

fn target_for(bin: &str) -> IsolatedTarget {
    IsolatedTarget::new(bin.into(), HOME.into(), &os_vars(&[(PROFILE_VAR, PROFILE)])).unwrap()
}

fn iso_env() -> HerdrEnv {
    iso_env_for(&target())
}

fn iso_env_for(target: &IsolatedTarget) -> HerdrEnv {
    isolated_env(
        target,
        &os_vars(&[
            (PROFILE_VAR, PROFILE),
            (
                "HERDR_SOCKET_PATH",
                r"C:\Users\x\.keitora\herdr\config\herdr\herdr.sock",
            ),
            ("KEITORA_PERF_TIMER", "1"),
        ]),
    )
}

#[test]
fn marker_parsing() {
    assert_eq!(
        parse_marker("4242:1732780000123456789"),
        Ok(Marker {
            pid: 4242,
            nanos: 1_732_780_000_123_456_789
        })
    );
    assert_eq!(parse_marker(" 7:0\r\n").unwrap().pid, 7);
    for bad in [
        "",
        "4242",
        ":1",
        "4242:",
        "0:1",
        "-1:1",
        "a:1",
        "1:2:3",
        "1 :2",
        "99999999999:1",
    ] {
        assert!(
            matches!(parse_marker(bad), Err(IsolationError::Marker(_))),
            "{bad:?}"
        );
    }
}

// A Mac's endpoints are the socket paths themselves.
#[cfg(windows)]
#[test]
fn pipe_names_mirror_herdr() {
    let api = PathBuf::from(HOME)
        .join("config")
        .join("herdr")
        .join("herdr.sock");
    assert_eq!(
        pipe_name(&api),
        format!(r"\\.\pipe\{HOME}\config\herdr\herdr.sock")
    );
    assert_eq!(
        client_socket_for(&api),
        PathBuf::from(format!(r"{HOME}\config\herdr\herdr-client.sock"))
    );
    // A forward-slash path keeps its spelling: the pipe is the raw string.
    assert_eq!(
        client_socket_for(Path::new("D:/iso/herdr.sock"))
            .to_string_lossy()
            .into_owned(),
        r"D:/iso\herdr-client.sock"
    );
    let iso = SocketPaths::isolated(&iso_env()).unwrap();
    assert_eq!(iso.api, api);
    let live = SocketPaths::live(&kh());
    assert_eq!(
        live.pipes()[1],
        r"\\.\pipe\C:\Users\x\.keitora\herdr\config\herdr\herdr-client.sock"
    );
    assert!(iso
        .pipes()
        .iter()
        .all(|p| !live.pipes().iter().any(|l| same_pipe(l, p))));
    assert!(same_pipe(r"\\.\pipe\C:\A", r"\\.\PIPE\c:\a"));
}

// Windows image paths; a Mac server is named by its whole path and file.
#[cfg(windows)]
#[test]
fn herdr_image_names() {
    assert!(is_herdr_image(LIVE_EXE));
    assert!(is_herdr_image(r"\\?\C:\X\HERDR.EXE"));
    assert!(!is_herdr_image(r"C:\X\herdr.exe.bak"));
    assert!(!is_herdr_image(r"C:\herdr.exe\cmd.exe"));
    // The live identity check never takes the fork.
    assert!(!is_herdr_image(FORK_BIN));
    assert!(!is_herdr_image(r"C:\X\KEITORA-HERDR.EXE"));
}

// The managed server's identity check takes the fork by file name and nothing else: never
// a stock herdr, a look-alike name or a folder named after the fork.
#[cfg(windows)]
#[test]
fn fork_image_names() {
    assert!(is_fork_image(FORK_BIN));
    assert!(is_fork_image(r"\\?\C:\X\KEITORA-HERDR.EXE"));
    assert!(is_fork_image(r"c:/x/keitora-herdr.exe"));
    assert!(!is_fork_image(LIVE_EXE));
    assert!(!is_fork_image(BIN));
    assert!(!is_fork_image(r"C:\X\keitora-herdr.exe.bak"));
    assert!(!is_fork_image(r"C:\X\keitora-herdr-dev.exe"));
    assert!(!is_fork_image(r"C:\keitora-herdr.exe\cmd.exe"));
    assert!(!is_fork_image(""));
}

// An isolated binary is stock herdr or the fork, by file name, and the build
// names the config dir its log goes to; nothing else passes.
#[test]
fn status_parsing() {
    let s = parse_status(&serde_json::json!({
        "status": "running", "running": true, "version": "0.9.5", "socket": "s",
        "capabilities": {"detached_server_daemon": false}
    }));
    assert_eq!(
        s,
        StatusFacts {
            running: true,
            detached_daemon: Some(false),
            socket: Some("s".into()),
            version: Some("0.9.5".into())
        }
    );
    let s = parse_status(
        &serde_json::json!({"status": "not_running", "running": false, "capabilities": null}),
    );
    assert!(!s.running);
    assert_eq!(s.detached_daemon, None);
}

#[test]
fn env_strips_every_herdr_and_perf_var_and_points_at_the_home() {
    let env = iso_env();
    assert!(env.remove.contains(&"HERDR_SOCKET_PATH".to_string()));
    assert!(env.remove.contains(&"KEITORA_PERF_TIMER".to_string()));
    let get = |k: &str| {
        env.set
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| PathBuf::from(v))
    };
    let hc = PathBuf::from(HOME).join("config").join("herdr");
    assert_eq!(get("HERDR_SOCKET_PATH"), Some(hc.join("herdr.sock")));
    assert_eq!(get("HERDR_CONFIG_PATH"), Some(hc.join("config.toml")));
    assert_eq!(
        get("XDG_CONFIG_HOME"),
        Some(PathBuf::from(HOME).join("config"))
    );
    assert_eq!(
        get("XDG_STATE_HOME"),
        Some(PathBuf::from(HOME).join("state"))
    );
    // A lower-case inherited var is stripped too.
    let env = isolated_env(
        &target(),
        &os_vars(&[("herdr_render_prof", "1"), ("keitora_perf_trace", "t")]),
    );
    assert_eq!(env.remove, vec!["herdr_render_prof", "keitora_perf_trace"]);
}

#[test]
fn server_vars_are_server_only_and_allowlisted() {
    let ok = vec![
        ("HERDR_RENDER_PROF".to_string(), OsString::from("1")),
        ("HERDR_LOG".to_string(), OsString::from("herdr=debug")),
        ("HERDR_WINDOWS_CONPTY".to_string(), OsString::from("system")),
        ("KEITORA_PERF_TIMER".to_string(), OsString::from("1")),
    ];
    assert_eq!(check_server_vars(&ok), Ok(()));
    for bad in [
        "HERDR_SOCKET_PATH",
        "HERDR_SESSION",
        "KEITORA_PERF_",
        "XDG_CONFIG_HOME",
        "KEITORA_HOME",
    ] {
        assert!(
            matches!(
                check_server_vars(&[(bad.to_string(), OsString::from("x"))]),
                Err(IsolationError::Refused(_))
            ),
            "{bad}"
        );
    }
    let env = iso_env();
    let cmd = server_command(&env, &ok).unwrap();
    let args: Vec<_> = cmd.get_args().collect();
    assert_eq!(args, vec![OsStr::new("server")]);
    let envs: HashMap<String, Option<String>> = cmd
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|v| v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert_eq!(envs["HERDR_RENDER_PROF"].as_deref(), Some("1"));
    assert_eq!(envs["KEITORA_PERF_TIMER"].as_deref(), Some("1"));
    assert!(envs["HERDR_SOCKET_PATH"]
        .as_deref()
        .is_some_and(|s| s.ends_with("herdr.sock") && !s.contains(".keitora")));
    // CLI calls never carry the server knobs.
    let cli = env.command(&["status", "server", "--json"]).unwrap();
    assert!(cli
        .get_envs()
        .all(|(k, v)| k != "KEITORA_PERF_TIMER" || v.is_none()));
}

/// Records the suspended-spawn steps; `fail` names the step that fails.
#[derive(Default)]
struct FakeSpawn {
    steps: Vec<&'static str>,
    fail: Option<&'static str>,
}

impl SuspendedSpawn for FakeSpawn {
    type Child = u32;
    fn spawn_suspended(&mut self) -> io::Result<u32> {
        self.steps.push("spawn");
        match self.fail {
            Some("spawn") => Err(io::Error::other("no")),
            _ => Ok(CHILD_PID),
        }
    }
    fn assign_to_job(&mut self, _child: &mut u32) -> io::Result<()> {
        self.steps.push("assign");
        match self.fail {
            Some("assign") => Err(io::Error::other("denied")),
            _ => Ok(()),
        }
    }
    fn resume(&mut self, _child: &mut u32) -> io::Result<()> {
        self.steps.push("resume");
        match self.fail {
            Some("resume") => Err(io::Error::other("stuck")),
            _ => Ok(()),
        }
    }
    fn kill(&mut self, _child: u32) {
        self.steps.push("kill");
    }
}

#[test]
fn the_server_runs_only_once_it_is_in_the_job() {
    let mut s = FakeSpawn::default();
    assert_eq!(spawn_suspended_in_job(&mut s), Ok(CHILD_PID));
    assert_eq!(s.steps, ["spawn", "assign", "resume"]);

    let mut s = FakeSpawn {
        fail: Some("assign"),
        ..FakeSpawn::default()
    };
    assert!(matches!(
        spawn_suspended_in_job(&mut s),
        Err(IsolationError::JobAssign(_))
    ));
    // Killed while still suspended: never resumed.
    assert_eq!(s.steps, ["spawn", "assign", "kill"]);

    let mut s = FakeSpawn {
        fail: Some("resume"),
        ..FakeSpawn::default()
    };
    assert!(matches!(
        spawn_suspended_in_job(&mut s),
        Err(IsolationError::Spawn(_))
    ));
    assert_eq!(s.steps, ["spawn", "assign", "resume", "kill"]);

    let mut s = FakeSpawn {
        fail: Some("spawn"),
        ..FakeSpawn::default()
    };
    assert!(matches!(
        spawn_suspended_in_job(&mut s),
        Err(IsolationError::Spawn(_))
    ));
    assert_eq!(s.steps, ["spawn"]);
}

#[test]
fn cpu_samples_subtract_in_ms() {
    let a = CpuSample {
        process: 10_000,
        job: 20_000,
    };
    let b = CpuSample {
        process: 30_000,
        job: 70_000,
    };
    assert_eq!(a.ms_until(&b), (2.0, 5.0));
    assert_eq!(b.ms_until(&a), (0.0, 0.0));
}
