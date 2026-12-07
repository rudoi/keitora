//! The live Keitora world: every Surface over Keitora's backend core, on the home a run is on.
//!
//! - [`Live`]: every Surface over Keitora's backend core, implemented on one executor (the
//!   Diff Surface a struct over it); [`Live::keitora`] hands the app its handle. Projects,
//!   worktrees, the sessions their hooks write and the diffs are real; what is not backed
//!   yet answers empty or `Unavailable`.
//! - [`diff`]: the diff surface's target resolution, blocking pool, watch thread and the
//!   core-to-model conversions.
//! - [`Home`]: the one home a run is on, built from the Run settings ([`Home::new`]).
//! - [`flows`]: the flows that run agent CLIs, and the guard holding their children's
//!   env and paths to the home.
//! - [`opener`]: how a folder is handed to the OS (recorded in tests).
//! - [`sessions`]: sessions on the home's herdr server, through a [`SessionHost`] (the
//!   home's own is [`LiveHost`]); without one every session action is refused.
//! - `settings`: the settings drawer's dependency setup and agent update tracking, which
//!   write the home's registry.
//!
//! Every registry read and write goes through the backend's own registry file, never the
//! process-wide one; `clippy.toml` bans the process-wide forms in this crate.
//!
//! No GPUI dependency.

pub mod cli_notice;
mod deps_net;
pub mod diff;
mod drawer;
pub mod first_run;
pub mod flows;
mod health;
// It launches agents, which start on Windows only for now.
#[cfg(all(test, any(windows, target_os = "macos")))]
mod home_dispatch_gated;
pub mod hooks;
pub mod host;
pub use keitora_core::run::login_env;
mod managed_cli;
pub mod migrate;
pub mod opener;
mod poll;
pub mod real;
mod registry_view;
pub mod server;
pub mod sessions;
mod settings;
mod setup;
mod status;
mod tasks;
#[cfg(test)]
mod test_util;

pub use keitora_tasks::allow_live_paths;

pub use host::LiveHost;
pub use opener::{Opener, OsOpener, RecordingOpener};
pub use real::{Home, HostEnv, Live, ServerLanes};
/// The test host, and the quick recovery tuning over a headroom source a test switches,
/// for another crate's tests of the backend.
#[cfg(any(test, feature = "test-support"))]
pub use sessions::fake::{agent_tuning, quick_recovery, quick_tuning, FakeHost, SwitchHeadroom};
/// How a backend's recovery is tuned ([`Live::with_tuned_sessions`]).
#[cfg(any(test, feature = "test-support"))]
pub use sessions::SessionTuning;
pub use sessions::{HostError, HostPane, HostParts, HostStatus, PaneIo, SessionHost, SessionMap};
