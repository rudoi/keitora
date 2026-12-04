//! The app's perf regression harness: the pure parts (metric paths, medians, the
//! gate, the suite table and its checks, the table, the baselines file) live here
//! so they are unit-tested; the binary runs the app and writes the reports.
#![allow(clippy::disallowed_methods)] // this crate is its own process: it reads its environment

pub mod baselines;
pub mod cli;
pub mod gate;
pub mod load;
pub mod path;
pub mod report;
pub mod scale_home;
pub mod stats;
pub mod suites;
