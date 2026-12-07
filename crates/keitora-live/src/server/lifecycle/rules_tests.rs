//! The server module judges by the rules it is handed, not by the system it was built for:
//! each test asserts both rule sets, so they run on every system.

use super::*;
use crate::server::platform::{MacRules, WindowsRules};

const MAC_AGENT: &str = "/opt/tools/claude";
const WIN_AGENT: &str = r"C:\tools\claude.exe";

#[test]
fn a_run_line_is_judged_by_the_injected_rules() {
    let mac_line = MacRules.run_line(MAC_AGENT, &[]).unwrap();
    let win_line = WindowsRules.run_line(WIN_AGENT, &[]).unwrap();
    let run = |rules: &dyn PlatformRules, typed: &str| {
        classify_call(rules, &["pane", "run", "p1", typed]).is_ok()
    };
    assert!(run(&MacRules, &mac_line), "{mac_line}");
    assert!(!run(&WindowsRules, &mac_line), "{mac_line}");
    assert!(run(&WindowsRules, &win_line), "{win_line}");
    assert!(!run(&MacRules, &win_line), "{win_line}");
}

#[test]
fn overlap_case_folding_follows_the_injected_rules() {
    // Paths as written fold case under both sets: overlap only ever refuses.
    for rules in [&MacRules as &dyn PlatformRules, &WindowsRules] {
        assert!(overlaps(
            rules,
            Path::new("/t/Repos/a"),
            Path::new("/t/repos/a/b")
        ));
        assert!(!overlaps(
            rules,
            Path::new("/t/repos/a"),
            Path::new("/t/repos/ab")
        ));
    }
    // Where the disk names the folder in another case (through a link), only the rules that
    // fold case on overlap count it. A Windows build's own path keys always fold case.
    #[cfg(unix)]
    {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("Real");
        std::fs::create_dir_all(&real).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let (a, b) = (link.join("x"), tmp.path().join("real"));
        assert!(overlaps(&MacRules, &a, &b));
        assert!(!overlaps(&WindowsRules, &a, &b));
    }
}

/// A scope no check here reads: the home is refused before it is made.
fn no_scope() -> Result<HomeScope, ServerError> {
    Ok(HomeScope::empty(Flavor::Unix))
}

#[test]
fn a_home_built_by_one_family_refuses_the_other_s_paths() {
    let vars: Vec<(OsString, OsString)> = [
        ("HOME", "/Users/x"),
        ("SHELL", "/bin/sh"),
        ("SystemRoot", r"C:\Windows"),
    ]
    .iter()
    .map(|(k, v)| (OsString::from(k), OsString::from(v)))
    .collect();
    let settings = |bin: &str, home: &str| ServerSettings::for_tests(bin.into(), home.into());
    let built = |rules: &'static dyn PlatformRules, s: ServerSettings| {
        ServerHome::assemble_with(rules, false, s, &[], &vars, Vec::new(), no_scope)
    };
    let mac = || settings("/b/keitora-herdr", "/t/h");
    let win = || settings(r"C:\b\keitora-herdr.exe", r"C:\t\h");
    assert!(built(&WindowsRules, mac()).is_err());
    assert!(built(&MacRules, win()).is_err());
    assert!(ServerHome::to_stop(&WindowsRules, mac(), &vars).is_err());
    assert!(ServerHome::to_stop(&MacRules, win(), &vars).is_err());
}

#[test]
fn the_managed_cli_folder_follows_the_injected_rules() {
    let get = |rules: &dyn PlatformRules, dir: &'static str| {
        CliDir::new(move || Some(PathBuf::from(dir)))
            .get(rules)
            .map(str::to_string)
    };
    let posix = "/opt/keitora/bin";
    let drive = r"C:\keitora\bin";
    assert_eq!(get(&MacRules, posix).as_deref(), Some(posix));
    assert_eq!(get(&WindowsRules, posix), None);
    assert_eq!(get(&WindowsRules, drive).as_deref(), Some(drive));
    assert_eq!(get(&MacRules, drive), None);
}
