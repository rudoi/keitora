//! What a home's server inherits, and so what its panes start from: the server's own spawn,
//! built exactly as a start builds it, run as the fake's pane launch (`claude server`: its
//! own role, its own args), and the variable names it records. The server takes this
//! process's env less the variables it scrubs: no stray Keitora variable, no git variable,
//! and no herdr variable but its own paths.
#![allow(clippy::disallowed_methods)] // tests of a crate that is its own process: they read their environment
#![cfg(any(windows, target_os = "macos"))]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use keitora_core::run::DataLayout;
use keitora_live::server::lifecycle::{LiveGate, LiveShellSpec, ServerHome};
use keitora_live::server::live_fakes::Unread;
use keitora_live::server::{PaneEnv, ServerSettings};

const FAKE: &str = env!("CARGO_BIN_EXE_keitora-fake-agents");

/// A synthetic Keitora variable of this process that must never reach a pane.
const PROBE: &str = "KEITORA_TEST_LEAK_PROBE";

/// The data folder the home lives in, and a separate Test home holding the fake as
/// `bin\claude.exe` (`bin/claude` on a Mac), standing in for the server binary.
fn folders(tmp: &Path) -> (PathBuf, PathBuf) {
    let data = tmp.join("data");
    std::fs::create_dir_all(tmp.join("repos")).unwrap();
    let stand_in = tmp.join("server-th");
    std::fs::create_dir_all(stand_in.join("bin")).unwrap();
    // The fake runs only inside a Test home.
    std::fs::write(stand_in.join(keitora_test_home::MARKER), "version = 1\n").unwrap();
    let exe = stand_in.join("bin").join(if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    });
    std::fs::copy(FAKE, &exe).unwrap();
    (data, exe)
}

#[test]
fn a_home_s_server_inherits_the_process_env_less_its_scrubbed_variables() {
    // Set before the home reads the env: a stray Keitora variable, a git one and a live
    // pane's herdr ones.
    std::env::set_var(PROBE, "1");
    std::env::set_var("GIT_DIR", r"D:\repos\proj\.git");
    std::env::set_var("HERDR_PANE_ID", "live-pane");
    std::env::set_var("HERDR_SOCKET_PATH", r"\\.\pipe\live-bogus");
    // A Mac's socket paths have little room.
    let tmp = if cfg!(target_os = "macos") {
        std::env::set_var("SHELL", "/bin/sh");
        tempfile::TempDir::new_in("/private/tmp").unwrap()
    } else {
        tempfile::TempDir::new().unwrap()
    };
    let (data, exe) = folders(tmp.path());
    let vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let spec = LiveShellSpec {
        rules: keitora_live::server::platform::current(),
        // The panes on the stock environment: no carrier is set.
        server: ServerSettings {
            pane_env: PaneEnv::Stock,
            ..ServerSettings::for_tests(exe.clone(), DataLayout::new(&data).herdr_home)
        },
        data_dir: &data,
        allowed: vec![tmp.path().join("repos")],
        live: &[],
        vars: &vars,
        pane_vars: vec![("KEITORA_PANE".into(), "1".into())],
        app_dir: None,
        update_home: None,
        cli_dir: None,
        login_path: None,
    };
    let home = ServerHome::live_shell(|| Ok(LiveGate::new(Arc::new(Unread))), spec).unwrap();

    std::fs::create_dir_all(home.home()).unwrap();
    let mut cmd = home.server_command().unwrap();
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{out:?}");

    let record = std::fs::read_to_string(exe.with_file_name("claude.record")).unwrap();
    let line: serde_json::Value = serde_json::from_str(record.lines().next().unwrap()).unwrap();
    assert_eq!(line["role"], "pane");
    assert_eq!(line["argv"], serde_json::json!(["server"]));
    let mut got: Vec<String> = line["env"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap().to_ascii_uppercase())
        .collect();
    got.sort();
    // It keeps what a pane needs from the process env.
    let kept: &[&str] = if cfg!(windows) {
        &["SYSTEMROOT", "PATH"]
    } else {
        &["HOME", "PATH", "SHELL"]
    };
    for k in kept {
        assert!(got.iter().any(|g| g == *k), "{k} is missing: {got:?}");
    }
    // No Keitora variable but the panes' XDG carriers the server sets itself.
    let keitora: Vec<&String> = got
        .iter()
        .filter(|k| k.starts_with("KEITORA_") && !k.starts_with("KEITORA_PANE_XDG_"))
        .collect();
    assert!(keitora.is_empty(), "{keitora:?}");
    assert!(!got.iter().any(|k| k.starts_with("GIT_")), "{got:?}");
    // The only herdr variables are the server's own paths, in its home.
    let herdr: Vec<&String> = got.iter().filter(|k| k.starts_with("HERDR_")).collect();
    assert_eq!(herdr, ["HERDR_CONFIG_PATH", "HERDR_SOCKET_PATH"]);
    let values = line["values"].as_object().unwrap();
    let own = home.home().to_string_lossy().to_ascii_lowercase();
    for k in ["HERDR_CONFIG_PATH", "HERDR_SOCKET_PATH"] {
        let v = values[k].as_str().unwrap().to_ascii_lowercase();
        assert!(v.starts_with(&own), "{k}={v}");
    }
}
