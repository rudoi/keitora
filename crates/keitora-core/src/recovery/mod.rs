//! Bringing a herdr server and its sessions back after it dies.
//!
//! [`machine`] decides when to restart (backoff, crash-loop breaker, memory gate) and how
//! to resume sessions (bounded, staggered); [`payload`] is the `daemon://recovery` wire
//! shape and its user-facing sentences; [`driver`] is the one thread that runs the machine
//! against the world, the handle that feeds it and the gate view it publishes. The world
//! itself (the server, its sessions, the gate over the view, notifications and the
//! lifecycle log) belongs to the host that owns that server, behind the driver's
//! `Executor` and `Recorder` traits.

pub mod driver;
pub mod machine;
pub mod payload;
