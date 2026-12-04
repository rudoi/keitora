//! The built loadgen, run as the perf runner runs it. The only load any test starts is one
//! busy thread for at most two seconds (`cpu:1`), contained, through this crate's own binary.
#![allow(clippy::disallowed_methods)] // tests of a crate that is its own process

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LOADGEN: &str = env!("CARGO_BIN_EXE_keitora-loadgen");

#[test]
fn usage_error_exits_2() {
    for args in [
        &[][..],
        &["--profile", "cpu:1"],
        &["--seconds", "2"],
        &["--profile", "cpu:1", "--seconds", "x"],
        &["--profile", "bogus", "--seconds", "2"],
        &["--profile", "io", "--seconds", "2"],
        &["--profile", "cpu:1", "--seconds", "2", "--bogus"],
        &["--child-spin-ms", "5", "--profile", "cpu:1"],
    ] {
        let out = Command::new(LOADGEN)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{args:?}: no ready line");
    }
}

#[test]
fn caps_are_refused_with_exit_3_before_any_load() {
    for args in [
        &["--profile", "churn:10", "--seconds", "2"][..],
        &["--profile", "mem:1025", "--seconds", "2"],
        &["--profile", "cpu:100000", "--seconds", "2"],
        &["--profile", "cpu:1", "--seconds", "0"],
        &["--profile", "cpu:1", "--seconds", "901"],
    ] {
        let out = Command::new(LOADGEN)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(3), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{args:?}: no ready line");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.starts_with("keitora-loadgen refused: "), "{err}");
        assert_eq!(err.trim_end().lines().count(), 1, "{err}");
    }
}

#[test]
fn scratch_refusals_exit_3_before_writing() {
    let tmp = tempfile::TempDir::new().unwrap();
    // A folder holding someone else's file is refused before anything is written.
    let foreign = tmp.path().join("foreign");
    std::fs::create_dir_all(&foreign).unwrap();
    std::fs::write(foreign.join("notes.txt"), b"keep").unwrap();
    // The working directory (and so any parent of it) is refused.
    let cwd = tmp.path().join("cwd");
    std::fs::create_dir_all(&cwd).unwrap();
    let missing = tmp.path().join("missing");
    for (dir, run_in, why) in [
        (&foreign, None, "holds files"),
        (&cwd, Some(&cwd), "working directory"),
        (&tmp.path().to_path_buf(), Some(&cwd), "working directory"),
        (&missing, None, "not an existing folder"),
    ] {
        let mut cmd = Command::new(LOADGEN);
        if let Some(d) = run_in {
            cmd.current_dir(d);
        }
        let out = cmd
            .args(["--profile", "io", "--seconds", "1", "--scratch"])
            .arg(dir)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(3), "{dir:?}: {out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(why), "{dir:?}: {err}");
        assert!(out.stdout.is_empty());
    }
    assert_eq!(
        std::fs::read_dir(&foreign).unwrap().count(),
        1,
        "nothing written"
    );
    assert!(!foreign.join("keitora-loadgen.marker").exists());
}

#[test]
fn contained_child_runs_cpu_1_and_exits_0_on_stdin_close() {
    let started = Instant::now();
    let mut child = Command::new(LOADGEN)
        .args(["--profile", "cpu:1", "--seconds", "2"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let first = lines.next().and_then(Result::ok);
    let Some(ready) = first else {
        // No ready line: the only acceptable reason is the RAM floor on a small machine.
        let status = child.wait().unwrap();
        let mut err = String::new();
        std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
        assert_eq!(status.code(), Some(3), "{err}");
        assert!(err.contains("available RAM"), "{err}");
        eprintln!("skipped the load part: {err}");
        return;
    };
    assert_eq!(
        ready,
        format!("keitora-loadgen ready profile=cpu:1 pid={pid} seconds=2")
    );
    // Closing stdin stops it.
    drop(child.stdin.take());
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if started.elapsed() > Duration::from_secs(5) {
            // This child only, by its own handle.
            let _ = child.kill();
            let _ = child.wait();
            panic!("the loadgen did not stop within 5 s");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(0));
    assert!(started.elapsed() < Duration::from_secs(5));
    // Nothing else on stdout.
    assert_eq!(lines.map_while(Result::ok).count(), 0);
}
