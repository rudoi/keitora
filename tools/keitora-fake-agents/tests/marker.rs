//! The fake and `keitora-test-home` agree on the marker and the environment: the fake runs
//! in a Test home that crate builds, under exactly the launch env it hands out, and refuses
//! a folder without the marker or a home variable outside the Test home. The fake can't
//! import test-home's marker constant, so the pin is this behaviour.
#![allow(clippy::disallowed_methods)] // tests of a crate that is its own process
#![cfg(windows)]

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use keitora_test_home::{FakeSource, TestHome};

const FAKE: &str = env!("CARGO_BIN_EXE_keitora-fake-agents");

/// `exe --version` with exactly `env`.
fn version(exe: &Path, env: &[(OsString, OsString)]) -> Output {
    Command::new(exe)
        .arg("--version")
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

fn test_home(tmp: &Path) -> TestHome {
    let th = TestHome::bare(&tmp.join("th")).unwrap();
    th.install_fake_agents(FakeSource::Exe(FAKE.into()))
        .unwrap();
    th
}

#[test]
fn the_fake_accepts_the_marker_test_home_writes() {
    let tmp = tempfile::TempDir::new().unwrap();
    let th = test_home(tmp.path());
    let out = version(&th.bin().join("claude.exe"), &th.launch_env().unwrap());
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "2.0.0 (Claude Code)"
    );
}

#[test]
fn the_fake_refuses_a_folder_without_the_marker() {
    let tmp = tempfile::TempDir::new().unwrap();
    let th = test_home(tmp.path());
    let plain = tmp.path().join("plain").join("bin");
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::copy(FAKE, plain.join("claude.exe")).unwrap();
    let out = version(&plain.join("claude.exe"), &th.launch_env().unwrap());
    assert_eq!(out.status.code(), Some(65), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("is not inside a Test home"),
        "{out:?}"
    );
    assert!(!plain.join("claude.record").exists(), "nothing is written");
}

#[test]
fn the_fake_accepts_exactly_the_launch_env_it_is_given() {
    let tmp = tempfile::TempDir::new().unwrap();
    let th = test_home(tmp.path());
    let mut env = th.launch_env().unwrap();
    env.retain(|(k, _)| k != "CODEX_HOME");
    env.push(("CODEX_HOME".into(), tmp.path().join("codex-home").into()));
    let out = version(&th.bin().join("claude.exe"), &env);
    assert_eq!(out.status.code(), Some(64), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("not the Test home's env"), "{err}");
    assert!(err.contains("CODEX_HOME"), "{err}");
}
