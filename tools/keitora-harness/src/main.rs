//! `keitora-harness`: the app's demo, screenshot, perf and smoke runs, over the
//! `keitora-app` library. `keitora-harness --help` lists the commands ([`cli`]); a command
//! whose feature this build lacks (`--features perf`, `--features screenshot`) exits 2.

// The harness is its own process: it reads its environment here, in `main`, and the reports
// scrub it.
#![allow(clippy::disallowed_methods)]
// A release build opens no console window; console reattaches to a terminal it runs from.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

use keitora_app::boot::{run_app, Launch};

mod cli;
mod patched;

#[cfg(feature = "perf")]
mod board_perf;
#[cfg(feature = "perf")]
mod diff_perf;
#[cfg(feature = "perf")]
mod drive;
#[cfg(feature = "perf")]
mod live_perf;
#[cfg(feature = "perf")]
mod mock_load;
#[cfg(feature = "perf")]
mod perf;
#[cfg(feature = "perf")]
mod platform_frames;
#[cfg(feature = "perf")]
mod resume_perf;
#[cfg(feature = "perf")]
mod scale_perf;
#[cfg(feature = "screenshot")]
mod screenshot;
#[cfg(any(feature = "perf", feature = "screenshot"))]
mod scripted;
#[cfg(feature = "perf")]
mod session_smoke;
#[cfg(feature = "perf")]
mod session_start;
#[cfg(feature = "perf")]
mod stats;

fn main() {
    keitora_probe_counters::init_tracing();
    std::process::exit(run());
}

/// Parse, check the build's features, resolve the Run settings, and run the app with the
/// command's scenario.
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
    if let Some((command, feature)) = opts.missing_feature() {
        eprintln!("keitora-harness: {command} needs a build with --features {feature}");
        return 2;
    }
    // A run on a home this uninstalled harness isn't given is refused here; the demo,
    // the perf runs and the smoke have no homes.
    let settings = match cli::run_settings(&opts, launch.installed(), launch.env()) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("keitora-harness: {e}");
            return 2;
        }
    };
    run_app(launch, settings, opts.config(), opts.scenario())
}
