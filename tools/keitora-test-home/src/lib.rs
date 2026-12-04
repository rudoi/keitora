//! Test support, never bundled: a **Test home**, a throwaway Keitora home laid out under one
//! root and seeded from a [`keitora_surfaces::World`], with the fake agent CLIs on its
//! configured paths. Tests and manual checks get isolation from different Run settings on a
//! Test home, never from an app mode.
//!
//! - [`layout`]: the marker and the fake agents' names.
//! - [`TestHome`]: create, open, reset and the layout's paths; [`TempHome`] for one test.
//! - [`rails`]: the checks that keep a Test home clear of the user's real homes. They run in
//!   `create`, `open` and `reset`; production never calls them.
//! - [`FakeSource`]: what the fake agents are installed from.
//! - [`CliSource`]: what the `keitora` CLI the hooks run is installed from.
//! - [`launch`]: the Run settings, command line and environment of a run on a Test home.

pub mod agents;
pub mod cli;
mod home;
pub mod launch;
pub mod layout;
pub mod rails;
mod scale;
mod seed;
mod template;

pub use agents::{built_fake_agents, fake_agents_not_built, FakeSource, PLACEHOLDER_AGENT};
pub use cli::{built_keitora_cli, keitora_cli_not_built, CliSource};
pub use home::{TempHome, TestHome};
pub use launch::HOME_FLAG;
pub use layout::{
    default_root, exe_name, DEFAULT_DIR, FAKE_AGENTS_EXE, FAKE_AGENT_BANNER, FAKE_NAMES,
    KEITORA_CLI_EXE, MARKER,
};
pub use rails::{registry_problems, LiveHomes};
pub use scale::{
    check_free_space, churn_offset, free_space_of, ChurnAction, ChurnTotals, FreeSpace,
    ScaleSummary, SCALE_HOME_ENV, SCALE_MIN_FREE_BYTES,
};
pub use seed::{WIDE_DIRS_PER_WORKTREE, WIDE_TOPS};
