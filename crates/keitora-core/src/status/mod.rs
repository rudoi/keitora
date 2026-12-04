//! Keitora's machine-wide status file (`status.db`) from the app side: the one writer
//! that holds its lease and heartbeats ([`publisher`]), the link to herdr it reports,
//! and which project columns go out at once ([`presence`]). The file and its readers
//! are `keitora_tasks::status_store`.

pub mod derive;
pub mod model;
pub mod pending;
pub mod presence;
pub mod publisher;
pub mod transcripts;
pub mod turns;

/// How the engine's link to herdr stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HerdrLink {
    /// The server is not up yet, or the launch decision is still pending.
    Starting,
    /// Snapshots arrive.
    Up,
    /// Recovery owns the server.
    Recovering,
    /// The server is stopped or not running.
    Down,
    /// No herdr backend at all.
    Unavailable,
}

impl HerdrLink {
    /// The `status.db` spelling (one of `keitora_tasks::HERDR_LINKS`).
    pub fn as_str(self) -> &'static str {
        match self {
            HerdrLink::Starting => "starting",
            HerdrLink::Up => "up",
            HerdrLink::Recovering => "recovering",
            HerdrLink::Down => "down",
            HerdrLink::Unavailable => "unavailable",
        }
    }
}
