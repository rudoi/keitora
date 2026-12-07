//! Keitora's backend core, with no UI dependency. The app, the CLI and the harness share
//! it. What lives here:
//!
//! - [`activity`]: per-worktree activity (workflow stage, branch, build progress).
//! - [`agent_updates`]: agent CLI update tracking (versions, checks, skips, run bookkeeping).
//! - [`drive`]: the drive views (bindings with their pending prompts), the human's release,
//!   take over and pause, and the gate-free helpers of the drive request runner.
//! - [`deps`]: herdr's version floor, install preflight and installers.
//! - [`emit`]: the [`EmitSink`] seam every module reports changes through.
//! - [`projects`]: the project registry and worktrees.
//! - [`providers`]: which provider CLIs are available.
//! - [`digest`]: a stable FNV-1a digest (keitora-tasks', for the crates above it).
//! - [`diff`]: the worktree diff engine (changed-file summary, per-file diffs, the configurable
//!   base, tree-sitter highlighting, the fs watcher).
//! - [`locks`]: poison-tolerant locking for shared caches.
//! - [`session`]: a session's identity and its process-stat arithmetic.
//! - [`perf`]: the performance overlay's sampler and attribution.
//! - [`procs`]: reading the process table.
//! - [`platform`]: the force-kill of a process group, and a liveness probe for tests.
//! - [`headroom`]: how much memory the machine can still give.
//! - [`herdr_bundle`]: the keitora-herdr build an app bundles, its exact build gate and discovery.
//! - [`launch_error`]: the reason text a failed agent launch carries to the pane's screen.
//! - [`recovery`]: the policy that brings a herdr server and its sessions back.
//! - [`run`]: the Run settings: every path, home and knob a run uses, resolved once in
//!   `main` from its flags, the environment and the OS folders.
//! - [`resume`]: which conversation an agent comes back in, and its resume command line.
//! - [`server`]: a herdr server process's identity, start and death.
//! - [`transfer`]: Claude <-> Codex transfers: the in-flight registry, the Codex environment,
//!   the app-server import, the transcript lookup, the summary handoff and the switch rules.
//!
//! Nothing here depends on a UI toolkit.

pub mod activity;
pub mod agent_updates;
pub mod deps;
pub mod diff;
pub use keitora_tasks::digest;
pub mod drive;
pub mod emit;
pub mod headroom;
pub mod health;
pub mod herdr_agents;
pub mod herdr_build;
pub mod herdr_bundle;
pub mod hooks;
pub mod launch_error;
pub mod locks;
pub mod perf;
pub mod platform;
pub mod procs;
pub mod projects;
pub mod providers;
pub mod recovery;
pub mod resume;
pub mod run;
pub mod server;
pub mod session;
pub mod settings;
pub mod status;
pub mod transfer;

pub use emit::EmitSink;
