//! What `scripts/test-home.sh`, the Mac launcher, may and may not do.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Command;

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/test-home.sh")
}

#[test]
fn the_launcher_is_a_runnable_bash_script_that_takes_its_environment_from_the_binary() {
    let text = std::fs::read_to_string(script()).unwrap();
    assert!(text.starts_with("#!/usr/bin/env bash\n"));
    assert!(text.contains("env --lines"));
    assert!(text.contains("env -i"));
    let mode = std::fs::metadata(script()).unwrap().permissions().mode();
    assert_ne!(mode & 0o111, 0, "{mode:o}");
}

/// It deletes, ends and unmounts nothing itself. (`kill-on-close`, a setting's value, is its
/// own word.)
#[test]
fn the_launcher_holds_no_command_that_deletes_or_ends_anything() {
    let text = std::fs::read_to_string(script()).unwrap();
    let words: Vec<&str> = text
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .collect();
    for forbidden in ["rm", "rmdir", "kill", "pkill", "killall", "hdiutil", "sudo"] {
        assert!(!words.contains(&forbidden), "{forbidden}");
    }
}

/// A folder under a real home is refused before anything is built: `HOME` is a temp folder
/// and `PATH` has no cargo.
#[cfg(target_os = "macos")]
#[test]
fn the_launcher_refuses_a_folder_under_a_real_home() {
    let tmp = tempfile::TempDir::new().unwrap();
    for sub in [
        ".keitora",
        ".keitora/x",
        ".CLAUDE/x",
        "Library/Application Support/x",
        ".local/state",
    ] {
        let out = Command::new("/bin/bash")
            .arg(script())
            .arg("--dir")
            .arg(tmp.path().join(sub))
            .env_clear()
            .env("HOME", tmp.path())
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{sub}: {out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("it lies under the real home"), "{sub}: {err}");
    }
}
