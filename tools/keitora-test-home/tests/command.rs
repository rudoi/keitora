//! The `keitora-test-home` command end to end: create, env, check, reset on a temp folder.

use std::path::Path;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_keitora-test-home");

fn run(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(BIN).args(args).output().unwrap()
}

fn ok(out: &Output) -> String {
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn create_env_check_and_reset_a_test_home() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().join("th");
    // Any file stands in for the fake agents and the keitora CLI: the command only copies them.
    let fake = tmp.path().join("fake.exe");
    std::fs::write(&fake, b"fake").unwrap();
    let cli = tmp.path().join(keitora_test_home::KEITORA_CLI_EXE);
    std::fs::write(&cli, b"cli").unwrap();
    let dir = root.as_os_str();

    let out = ok(&run(&[
        "create".as_ref(),
        "--world".as_ref(),
        "bare".as_ref(),
        "--fake".as_ref(),
        fake.as_os_str(),
        "--cli".as_ref(),
        cli.as_os_str(),
        dir,
    ]));
    assert!(out.contains("Test home"), "{out}");
    assert!(root.join(keitora_test_home::MARKER).is_file());
    assert!(root
        .join("bin")
        .join(keitora_test_home::exe_name("claude"))
        .is_file());

    let env: serde_json::Value = serde_json::from_str(&ok(&run(&["env".as_ref(), dir]))).unwrap();
    let json_root = Path::new(env["root"].as_str().unwrap());
    assert!(json_root.ends_with("th"), "{env}");
    let args = env["args"].as_array().unwrap();
    assert_eq!(args[0], keitora_test_home::HOME_FLAG);
    assert!(
        env["env"]["PATH"].as_str().unwrap().contains("bin"),
        "{env}"
    );

    let lines = ok(&run(&["env".as_ref(), "--lines".as_ref(), dir]));
    assert!(lines.lines().any(|l| l.starts_with("PATH=")), "{lines}");

    ok(&run(&["check".as_ref(), dir]));
    // A second create refreshes the fakes and keeps the folder.
    ok(&run(&[
        "create".as_ref(),
        "--fake".as_ref(),
        fake.as_os_str(),
        "--cli".as_ref(),
        cli.as_os_str(),
        dir,
    ]));
    ok(&run(&["reset".as_ref(), dir]));
    assert!(!root.exists());
}

#[test]
fn create_without_the_fake_agents_builds_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().join("th");
    let missing = tmp.path().join("missing.exe");
    let out = run(&[
        "create".as_ref(),
        "--fake".as_ref(),
        missing.as_os_str(),
        root.as_os_str(),
    ]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(!root.exists());
}

#[test]
fn check_refuses_a_folder_that_is_not_a_test_home_and_bad_usage_exits_2() {
    let tmp = tempfile::TempDir::new().unwrap();
    let out = run(&["check".as_ref(), tmp.path().as_os_str()]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("not a Test home"));
    let out = run(&["--world".as_ref(), "huge".as_ref()]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}
