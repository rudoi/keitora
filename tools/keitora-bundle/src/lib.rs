//! Bundling the app for release (`keitora-bundle`): the plan (pure), the run, the Windows
//! exe's resource check and the summary, under the installed Keitora's names.
#![allow(clippy::disallowed_methods)] // this crate is its own process: it reads its environment

pub mod authenticode;
pub mod cmd;
pub mod dmg;
pub mod fingerprint;
pub mod mac;
pub mod plan;
pub mod release;
pub mod release_check;
pub mod resources;
pub mod run;
pub mod summary;
