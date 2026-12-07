//! `keitora-app`'s library: the Keitora app. Its public surface is [`boot`] (resolving a
//! run's settings and [`boot::run_app`], with the [`boot::Scenario`] hook a scripted run
//! plugs into), [`config`] (what a run is given beside its Run settings, and the flags both
//! command lines take) and, in a `perf` or `screenshot` build, the `harness` facade the
//! harness's runners reach the app through. Every other module is private.
//!
//! Two bins run it. `keitora-app` (`main.rs`, `cli.rs`) is the shipping app: its flags, the
//! Run settings' and the installer's `--stop-managed-server`, no subcommands.
//! `keitora-harness` (`tools/keitora-harness`) runs the demo, the screenshots, the perf runs
//! and the smokes, and is the only build that turns the `perf` and `screenshot` features
//! on.
//!
//! Keitora's focus view as a native GPUI window: the TopBar, the rail, and the selected
//! lane's terminal pane, or the board (`--view board`, or the TopBar's switch). `--view
//! rail` shows the rail alone. A run on a home (the installed build's own, or `--home DIR`)
//! is the real backend there, its lanes on the home's own terminal server; a run with no
//! homes (a development build given none, or the harness's demo) shows the Demo world's
//! named scenario.
//!
//! A demo run's terminals are scripted mock content unless the harness asks for Scratch
//! panes on a private keitora-herdr server it starts in its own Job and tears down on exit
//! (`focus::isolated` is the seam); never for a screenshot. It never touches `.keitora` or
//! the real Keitora config. A plain focus or board run is the app (`shell`): one instance,
//! OS notifications and the taskbar badge; its only state is the open groups, the terminal
//! font size, the board's "show done" and the window's placement in `state.json` in its
//! own data folder (`shell::identity`), which only the app's own run reads or writes
//! (`config::AppConfig::persists`).
//!
//! The app logs to stderr and, for a run that keeps state, to a rotating
//! `logs/keitora-app.log` beside its state file (`logging`; `KEITORA_LOG` filters it).
//!
//! The pulses run unless motion is reduced (`--reduced-motion`, `KEITORA_REDUCED_MOTION`
//! or the system setting). Screenshots always reduce motion, so they are deterministic.

mod a11y;
#[cfg(any(test, target_os = "macos"))]
mod app_menu;
mod assets;
mod banner_store;
mod banners;
mod board;
pub mod boot;
pub mod config;
mod console;
mod counters;
#[cfg(any(test, feature = "screenshot"))]
mod demo;
mod deps_ctl;
mod deps_intents;
mod dialog;
mod diff;
mod drag;
mod focus;
mod group;
#[cfg(any(feature = "perf", feature = "screenshot"))]
pub mod harness;
mod help;
mod ids;
mod intent;
mod keymap;
mod layers;
mod local_time;
mod logging;
mod managed_stop;
mod marquee;
mod menu;
mod model;
mod motion;
mod pane_overlay_store;
mod perf_overlay;
mod present;
#[cfg(any(test, feature = "perf"))]
mod proc_stats;
#[cfg(feature = "perf")]
mod process_metrics;
mod rail;
mod rail_controller;
mod relaunch;
mod settings;
mod shell;
mod spinner;
mod start_failure;
mod startup_phases;
mod state_file;
mod store;
mod theme;
mod toast;
mod updates;
#[cfg(windows)]
mod win32;
// The exe's resource script, built by `build.rs` (which includes this file).
#[cfg(test)]
mod winres;
