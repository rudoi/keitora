//! Moving the old app's sessions: on a Mac's first starts after the upgrade, the old app's
//! terminal server is stopped and its sessions come back on this app's own.
//!
//! The old server is stopped only by its own `server stop`, on its own socket, after every
//! identity check, with its sessions saved and backed up and this app's server ready. Any
//! doubt leaves it running and says why. Nothing here signals a process, and the old app's
//! files are only read.

pub mod apply;
pub mod backup;
pub mod client;
pub mod driver;
#[cfg(test)]
mod fakes;
pub mod files;
pub mod identity;
pub mod journal;
pub mod keymap;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod machine;
pub mod matching;
pub mod panes;
pub mod start;
