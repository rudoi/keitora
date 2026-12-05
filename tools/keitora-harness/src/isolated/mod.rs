//! A private fork server (`keitora-herdr`) for `--terminals isolated-patched`,
//! and every guard that keeps it away from the live one.
//!
//! This is the only place that starts a herdr server beside the home's own. It follows
//! the isolated-server safety protocol step by step:
//!
//! 1. The exact argv shapes ([`keitora_live::server::herdr::check_argv`]) still guard every CLI
//!    call; `herdr server` is built here, by [`server_command`], and nowhere else.
//! 2. [`Guards::new`] refuses a binary that is the installed herdr (or lives
//!    under a live home) and a home that is, holds, or lies under a live home,
//!    or is not `<temp>\keitora-perf\<run>` with a distinctive run id
//!    ([`is_run_id`]).
//! 3. [`Guards::capture_live`] records the two live servers ([`LiveServers`]),
//!    either of which may be absent: a stock herdr (its markers, PID, `herdr.exe`
//!    image and start time, and a `status` from the installed binary on the live
//!    socket) and the app's managed keitora-herdr server (its markers, PID,
//!    `keitora-herdr.exe` image and start time only: it gets no herdr call). No
//!    markers, or a marker whose PID has exited (or is gone or reused while the
//!    server's pipe is absent), is no server; anything doubtful (one marker,
//!    mismatched PIDs, another image, a PID that can't be opened or was reused
//!    while the pipe is there, a live stock server with no installed binary to
//!    read it) fails closed.
//! 4. [`Guards::shared_state`] records, read-only, what an isolated run must
//!    leave alone: the live markers' contents, a hash of the live
//!    `config.toml`, and names and modified times under
//!    `%USERPROFILE%\.herdr\packages`. (The live server keeps writing its
//!    logs and session files, so a whole-home snapshot cannot be compared.)
//! 5. [`isolated_env`] and [`server_command`] build the env; [`Guards::prepare_home`]
//!    writes the isolated `config.toml` with update checks off.
//! 6. [`Guards::pre_checks`] probes both isolated pipes with
//!    `WaitNamedPipeW(name, 1)` (never by opening them), checks the names differ
//!    from the live ones, that nothing already runs the isolated binary and
//!    that the isolated status reports no server.
//! 7. [`Guards::start`] spawns `herdr server` suspended, assigns it to its own
//!    kill-on-close Job and only then lets it run ([`spawn_suspended_in_job`]),
//!    so the server never runs, nor starts a child, outside the Job;
//!    [`IsolatedServer::check_alive`] (and the [`IsolatedRunner`]) check the
//!    child before every isolated call.
//! 8. [`IsolatedServer::verify_start`] matches the marker PID to the child,
//!    checks `detached_server_daemon` is false and both live servers unchanged
//!    ([`servers_changes`]: a server that restarts, appears or goes is a change),
//!    looks for positive evidence that the server writes into the isolated
//!    home ([`isolated_evidence`]; the binary is stock `herdr.exe` or the
//!    `keitora-herdr.exe` fork, [`IsolatedBuild`], which decides where its log
//!    lives), and for any trace of it in the live config dir ([`live_leaks`]).
//! 9. [`IsolatedServer::teardown`] terminates the Job (never `server stop`),
//!    checks the Job is empty, kills by PID what still runs the isolated binary
//!    **and** is this run's (in the Job, or descended from the child) and was
//!    not running before the start, never either live PID, and re-checks both
//!    live servers, the shared state and both live config dirs.
//! 10. Every failure is a typed [`IsolationError`]; the caller abandons all
//!     isolated runs on any of them.
//!
//! Every OS call goes through [`IsolationOs`], so the tests never touch a real
//! process, pipe or file outside a fake.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use keitora_core::digest::fnv1a64;
pub use keitora_live::server::gate::{marked_server, MarkedRefusal, MarkedServer};
use keitora_live::server::herdr::{
    interpret_json, is_under, normalize_path, HerdrClient, HerdrEnv, HerdrError, RawOutput, Runner,
    STATUS_DEADLINE,
};
pub use keitora_live::server::isolation::*;
use keitora_live::server::owned::OwnedPanes;
pub use keitora_live::server::paths::ServerPaths;

pub use keitora_probe::PERF_DIR;

/// The isolated `config.toml`: no background version or manifest checks.
/// Key names from herdr's `UpdateConfig` (`[update] version_check`,
/// `manifest_check`).
pub const ISOLATED_CONFIG: &str = "[update]\nversion_check = false\nmanifest_check = false\n";

/// How deep the packages snapshot goes below `.herdr\packages`
/// (`standalone\releases\<version>\conpty\x64\OpenConsole.exe` is 6).
pub const SNAPSHOT_MAX_DEPTH: usize = 8;
/// The most entries the snapshot records before it gives up (fails closed).
pub const SNAPSHOT_MAX_ENTRIES: usize = 50_000;

/// Why a capture fails closed on a live stock herdr that no installed binary can read.
pub const STOCK_UNREADABLE: &str =
    "a live stock herdr is running but no herdr binary was found to read it";

/// The env every call to the user's live herdr runs with, from this process's environment
/// `vars`: the installed herdr, discovered as the live source does.
pub fn live_herdr_env(vars: &[(OsString, OsString)]) -> Result<HerdrEnv, HerdrError> {
    use keitora_live::server::herdr::{discover_exe, DiscoveryInputs};
    let exe = discover_exe(&DiscoveryInputs::from_process(vars))
        .ok_or_else(|| HerdrError::Setup("no herdr binary found".into()))?;
    HerdrEnv::from_vars(vars, exe)
}

/// The user's live herdr, read only, in the Keitora home this process's environment `vars`
/// names, with the discovered binary.
pub fn live_target(
    vars: &[(OsString, OsString)],
) -> Result<keitora_live::server::herdr::HerdrTarget, HerdrError> {
    let kh = keitora_live::server::herdr::keitora_home(vars)
        .ok_or_else(|| HerdrError::Setup("neither KEITORA_HOME nor USERPROFILE".into()))?;
    keitora_live::server::herdr::HerdrTarget::live_with(&kh, None, vars)
}

mod guards;
mod rules;
mod session;

pub use guards::*;
pub use rules::*;
pub use session::*;

// The fixtures are Windows paths, so the tests run on Windows only.
#[cfg(all(test, windows))]
mod tests;
