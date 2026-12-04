//! `keitora-app`: the Keitora app. The bin parses its command line ([`cli`]), resolves the
//! run's settings and runs the library's app ([`keitora_app::boot::run_app`]);
//! `keitora-app --help` lists the flags. The demo, screenshot, perf and smoke runs are
//! `keitora-harness`'s.

// A release build opens no console window; console reattaches to a terminal it runs from.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

use keitora_app::boot::{app_settings, run_app, start_failure, stop_managed_server, Launch};

mod cli;

fn main() {
    keitora_probe_counters::init_tracing();
    std::process::exit(run());
}

/// Parse the command line, resolve the run's settings and run the app (or the installer's
/// stop).
fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let launch = Launch::capture(args.is_empty());
    // The binaries serve the user: a build made by a test run may resolve their homes.
    keitora_live::allow_live_paths();
    // Help, the version and refusals print and exit here (clap's codes: 0, or 2).
    let opts = match cli::parse_args(&args) {
        Ok(o) => o,
        Err(e) => return e.report(),
    };
    let pin = opts.home.herdr_bin.clone();
    let settings = match app_settings(opts.home, launch.installed(), launch.env()) {
        Ok(s) => Arc::new(s),
        Err(e) if args.is_empty() && launch.installed() => {
            start_failure(&launch, &opts.config, e.to_string())
        }
        Err(e) => {
            eprintln!("keitora-app: {e}");
            return 2;
        }
    };
    // The installer and uninstaller stop the managed terminal server first: no window, no
    // single-instance hand-off, no home opened, just the stop.
    if opts.stop_managed_server {
        return stop_managed_server(&settings, pin);
    }
    run_app(launch, settings, opts.config, None)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    fn parse(a: &[&str]) -> Result<super::cli::Options, String> {
        super::cli::parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
            .map_err(|e| e.to_string())
    }

    /// The harness's commands and flags are not the app's: none parses, and the app's
    /// command line has no subcommands.
    #[test]
    fn the_shipping_cli_has_no_harness_subcommands() {
        for bad in [
            &["screenshot", "x.png"][..],
            &["screenshot", "x.png", "--pane-demo", "zoom"],
            &["perf", "drag"],
            &["perf", "typing"],
            &["smoke"],
            &["session-smoke", "--home", "D:/th"],
            &["demo"],
            &["--terminals", "isolated-patched"],
            &["--herdr-patched-bin", "D:/x/h.exe"],
            &["--stop-managed-server", "--herdr-patched-bin", "D:/x/h.exe"],
            &["--scenario", "large"],
            &["--tick-ms", "250"],
            &["--expanded", "a,b"],
            &["--hints"],
            &["--width", "900"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        use clap::CommandFactory;
        assert_eq!(super::cli::Cli::command().get_subcommands().count(), 0);
    }

    /// The repo's root, from this package's.
    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// Every file under `dir` (recursively), skipping build output.
    fn files(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name()
                    .is_some_and(|n| n != "target" && n != "node_modules")
                {
                    files(&p, out);
                }
            } else {
                out.push(p);
            }
        }
    }

    /// The shipping bin and its installer build never turn on the app's perf or screenshot
    /// hooks: the features stay off by default, and nothing that builds the shipping app
    /// (the scripts, the bundler, the workflows) names them. Only `keitora-harness` does.
    #[test]
    fn the_shipping_bin_enables_neither_the_perf_nor_the_screenshot_feature() {
        let manifest = include_str!("../Cargo.toml");
        let features = manifest
            .split("\n[")
            .find(|s| s.starts_with("features]"))
            .expect("a [features] table");
        for line in features.lines().map(str::trim) {
            if line.starts_with("default") {
                assert!(
                    !line.contains("perf") && !line.contains("screenshot"),
                    "{line}"
                );
            }
        }
        let mut found = Vec::new();
        for dir in ["scripts", "tools/keitora-bundle", ".github"] {
            files(&repo().join(dir), &mut found);
        }
        assert!(!found.is_empty());
        for f in found {
            let Ok(text) = std::fs::read_to_string(&f) else {
                continue;
            };
            for bad in ["keitora-app/perf", "keitora-app/screenshot"] {
                assert!(!text.contains(bad), "{} names {bad}", f.display());
            }
        }
    }

    /// The library's public surface is `boot`, `config` and the feature-gated `harness`
    /// facade: every other module is private.
    #[test]
    fn the_app_lib_exposes_only_boot_config_and_the_harness_facade() {
        let lib = include_str!("lib.rs");
        let lines: Vec<&str> = lib.lines().collect();
        let mut public: Vec<&str> = lines
            .iter()
            .filter_map(|l| l.strip_prefix("pub mod "))
            .map(|l| l.trim_end_matches(';'))
            .collect();
        public.sort_unstable();
        assert_eq!(public, ["boot", "config", "harness"]);
        assert!(!lines.iter().any(|l| l.starts_with("pub use ")
            || l.starts_with("pub fn ")
            || l.starts_with("pub(crate) mod ")));
        let at = lines.iter().position(|l| *l == "pub mod harness;").unwrap();
        assert_eq!(
            lines[at - 1],
            r#"#[cfg(any(feature = "perf", feature = "screenshot"))]"#
        );
    }
}
