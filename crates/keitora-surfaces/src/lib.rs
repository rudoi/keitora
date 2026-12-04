//! Keitora's Surfaces: every read and action the app makes, and the events it folds.
//!
//! - The Surface traits ([`Sessions`], [`Tasks`], [`Projects`], [`Diff`], [`Settings`],
//!   [`AgentUpdates`], [`Perf`], and the updater's [`Updates`]): every read and action the
//!   app makes, as boxed `'static` futures, one trait per thing acted on.
//! - [`Keitora`]: one world's Surfaces and its one stream of [`Event`]s.
//! - [`BackendError`] and [`BackendFuture`]: how every call fails and what it returns.
//! - [`Timer`]: the one executor service the mock needs; the app adapts its executor's
//!   timer, tests use [`ManualTimer`].
//!
//! - [`Updates`]: the app updater's own seam (the mock simulates it; [`UpdatesOff`] is none).
//! - [`World`]: a registry world both backends load (the mock as a scenario).
//! - `contract` (feature `contract`): the contract suite both worlds run, one module and
//!   one macro per Surface, and the one every updater runs.
//!
//! - [`PaneSource`]: the terminal source over a backend's sessions, read through a
//!   [`BindingFeed`] (`pane_source::contract`, feature `contract`: the feed contract).
//! - [`ACTIVITY_POLL`]: the rail's activity poll period, which the mock also ticks on.
//!
//! The types the seam speaks: [`types`] (re-exported at the root), [`tasks`], [`settings`],
//! [`agent_updates`], [`updates`], [`transfer`], [`drive`], [`perf`], [`diff`], [`providers`],
//! the keys the namespace is joined by ([`keys`]), the backend's launch error wording
//! ([`launch_error`]), and the shared helpers [`brand`], [`format`] and [`clock`].
//! [`rules`] holds the seam's refusals and the dispatch gate both backends call.
//!
//! The mock backend itself lives in `keitora-demo`.
//!
//! No GPUI dependency.

pub mod agent_updates;
pub mod brand;
pub mod clock;
#[cfg(any(test, feature = "contract"))]
pub mod contract;
pub mod diff;
pub mod drive;
mod error;
mod event;
pub mod format;
mod keitora;
pub mod keys;
pub mod launch_error;
pub mod pane_source;
pub mod perf;
pub mod providers;
pub mod rules;
pub mod settings;
pub mod surface;
pub mod tasks;
pub mod timer;
pub mod transfer;
pub mod types;
pub mod updates;
pub mod world;

pub use diff::DiffWatch;
pub use error::{BackendError, BackendFuture};
pub use event::{Event, EventReceiver, ACTIVITY_POLL};
pub use keitora::{Events, Keitora};
pub use pane_source::{BindingFeed, PaneBinding, PaneSource, StaticFeed};
pub use perf::PerfLease;
pub use rules::SWAP_NOT_WAITING;
pub use settings::SettingsSection;
pub use surface::{AgentUpdates, Diff, Perf, Projects, Sessions, Settings, Tasks};
pub use timer::{ManualTimer, Timer};
pub use types::*;
pub use updates::{Subscribers, UpdateEvent, UpdateEventReceiver, Updates, UpdatesOff};
pub use world::{
    World, WorldDrive, WorldProject, WorldSession, WorldTask, WorldWorkflow, WorldWorktree,
    APP_ACTOR, MAIN_TRANSCRIPT_FILE, MAIN_TRANSCRIPT_FIRST_LINE, SCALE_WORKTREE_COUNTS,
};
