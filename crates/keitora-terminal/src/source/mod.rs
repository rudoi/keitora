//! The terminal source seam: how a lane gets a terminal pane.
//!
//! A [`TerminalSource`] opens a pane for a lane and returns a [`PaneHandle`]:
//! where the pane's byte stream comes from ([`StreamTarget`]), how the pane
//! learns its shell is ready ([`Readiness`]), how to let it go (detach), and an
//! [`async_channel`] receiver of the source's own [`PaneEvent`]s. Scrolling and
//! history are the pane's own: its model keeps them.
//! Nothing here depends on GPUI.
//!
//! Output, input and resizes never pass through the source: the pane connects
//! a [`keitora_term::stream::ByteStream`] to the handle's target, feeds its model
//! from it, and sends keys, pastes and sizes down it.
//!
//! Two sources implement it here and beside it:
//! - `ScratchSource` (`keitora-live`'s server module): Scratch panes on a herdr server,
//!   behind the owned-pane checks, one serial create queue and a cap of live panes.
//! - [`mock::MockSource`]: a scripted fake shell behind an in-memory stream
//!   server, for tests and screenshots.

pub mod lru;
pub mod mock;

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use keitora_term::stream::{PaneId, StreamPort};

use crate::herdr::HerdrError;
pub use crate::ready_gate::GateTiming;

/// A boxed future the app can await on any executor.
pub type Pending<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// A future that is already resolved.
pub fn ready<T: Send + 'static>(value: T) -> Pending<T> {
    Box::pin(std::future::ready(value))
}

/// The pane's grid size in cells: the stream's own size, so the pane asks
/// for exactly what it measured (never zero: both clamp to 1).
pub use keitora_term::stream::Size as PaneSize;

/// What a source reports about a pane, beside its byte stream. How the pane
/// ends (exited, taken over, gone) comes through the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneEvent {
    /// The shell is at its prompt and ready for input (a source whose panes
    /// are [`Readiness::Reported`]).
    Ready,
    /// The source closed the pane to stay under its cap (or on request); the
    /// event stream ends after this.
    Evicted,
}

/// How a pane learns that its shell is ready for input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    /// The source says so on the event stream ([`PaneEvent::Ready`]).
    Reported,
    /// The pane runs the cmd ready gate on its own model
    /// ([`crate::ready_gate::ReadyGate`]): pane `n`'s marker, at `timing`.
    Gate { n: u32, timing: GateTiming },
}

/// Where a pane's byte stream comes from: the port that opens links, and the
/// Pane the hello names.
#[derive(Clone)]
pub struct StreamTarget {
    pub port: Arc<dyn StreamPort>,
    pub pane: PaneId,
}

impl fmt::Debug for StreamTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamTarget")
            .field("pane", &self.pane)
            .finish_non_exhaustive()
    }
}

/// What a source or pane call can fail with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// The lane already has a pane (open or opening).
    AlreadyOpen(String),
    /// Every slot is taken by a create still in flight; nothing can be evicted.
    AtCapacity,
    /// Creating the pane failed.
    Create(String),
    /// Attaching to the new pane failed (the pane was closed again).
    Attach(String),
    /// The lane was closed while its create was in flight.
    Cancelled,
    /// The source is shutting down.
    ShutDown,
    /// A herdr call failed (a refused one included).
    Herdr(HerdrError),
    /// The source could not start (a thread, a pool).
    Io(String),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SourceError::AlreadyOpen(lane) => write!(f, "lane {lane} already has a pane"),
            SourceError::AtCapacity => write!(f, "every pane slot is busy being created"),
            SourceError::Create(m) => write!(f, "create failed: {m}"),
            SourceError::Attach(m) => write!(f, "attach failed: {m}"),
            SourceError::Cancelled => write!(f, "closed while being created"),
            SourceError::ShutDown => write!(f, "the terminal source is shutting down"),
            SourceError::Herdr(e) => e.fmt(f),
            SourceError::Io(m) => write!(f, "terminal source: {m}"),
        }
    }
}

impl std::error::Error for SourceError {}

impl From<HerdrError> for SourceError {
    fn from(e: HerdrError) -> Self {
        SourceError::Herdr(e)
    }
}

/// What a source does when a pane is let go. Idempotent.
pub type Detach = Box<dyn Fn() + Send + Sync>;

/// One open pane: its stream target, readiness, detach hook and events.
pub struct PaneHandle {
    lane: String,
    detach: Option<Detach>,
    events: async_channel::Receiver<PaneEvent>,
    stream: StreamTarget,
    readiness: Readiness,
    cwd: Option<std::path::PathBuf>,
}

impl fmt::Debug for PaneHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaneHandle")
            .field("lane", &self.lane)
            .finish_non_exhaustive()
    }
}

impl PaneHandle {
    pub fn new(
        lane: impl Into<String>,
        events: async_channel::Receiver<PaneEvent>,
        stream: StreamTarget,
        readiness: Readiness,
    ) -> Self {
        Self {
            lane: lane.into(),
            detach: None,
            events,
            stream,
            readiness,
            cwd: None,
        }
    }

    /// The handle with a hook the source runs when the pane is let go (the
    /// stream itself goes with the pane's `ByteStream`; a source that keeps
    /// nothing else per pane sets none).
    pub fn with_detach(mut self, detach: impl Fn() + Send + Sync + 'static) -> Self {
        self.detach = Some(Box::new(detach));
        self
    }

    /// The handle with the directory the pane's shell started in (relative
    /// file links resolve against it). A source whose paths are fake leaves it
    /// unset.
    pub fn with_cwd(mut self, cwd: impl Into<std::path::PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// The directory the pane's shell started in, when the source knows a real one.
    pub fn cwd(&self) -> Option<&std::path::Path> {
        self.cwd.as_deref()
    }

    pub fn lane(&self) -> &str {
        &self.lane
    }

    /// The source's events for this pane.
    pub fn events(&self) -> &async_channel::Receiver<PaneEvent> {
        &self.events
    }

    /// Where the pane's byte stream comes from.
    pub fn stream(&self) -> &StreamTarget {
        &self.stream
    }

    /// How the pane learns that its shell is ready.
    pub fn readiness(&self) -> Readiness {
        self.readiness
    }

    pub fn detach(&self) {
        if let Some(detach) = &self.detach {
            detach();
        }
    }
}

/// Where lanes get their terminals.
pub trait TerminalSource {
    /// Open a pane for `lane` at the measured `size`. A lane has at most one
    /// pane; opening it again while it is open (or opening) is
    /// [`SourceError::AlreadyOpen`].
    fn open(&self, lane: &str, size: PaneSize) -> Pending<Result<PaneHandle, SourceError>>;
    /// Mark `lane` as just used (it is the last to be evicted).
    fn touch(&self, lane: &str);
    /// Close `lane`'s pane now: its stream gets [`PaneEvent::Evicted`] and ends.
    /// A create in flight is never interrupted; its pane is closed once the
    /// create returns.
    fn close(&self, lane: &str);
    /// Close `lane`'s pane so the next open starts a new one (Kill & Restart,
    /// Start fresh, Launch). A Scratch pane is never reused once closed, so by
    /// default this is [`TerminalSource::close`]; a source that keeps content
    /// across a close drops it here.
    fn restart(&self, lane: &str) {
        self.close(lane);
    }
    /// The lanes with a pane, open or opening, least recently used first.
    fn lanes(&self) -> Vec<String>;
    /// Whether the panes are a backend's sessions, attached rather than created: Kill &
    /// Restart and Start fresh then ask the backend to restart the session, and the pane
    /// attaches to the new one. Scratch and mock panes are the source's own.
    fn session_backed(&self) -> bool {
        false
    }
    /// A session-backed source's word, once per change, that `lane`'s session changed (a
    /// launch, a restart, a daemon restart's resume): the pane then asks
    /// [`TerminalSource::wants_reopen`]. `None` for a source's own panes.
    fn session_changes(&self, _lane: &str) -> Option<futures::stream::BoxStream<'static, ()>> {
        None
    }
    /// Whether `lane`'s pane should open again now: a session runs for it that is newer
    /// than the one it attached to (or it attached to none). Never while its open runs (that
    /// open takes the newest).
    fn wants_reopen(&self, _lane: &str) -> bool {
        false
    }
    /// Whether `lane`'s launch is still under way: a pane whose stream ends meanwhile is
    /// about to be replaced by the launch's fallback, so it waits for that pane instead of
    /// ending.
    fn launch_pending(&self, _lane: &str) -> bool {
        false
    }
}

/// The cmd line typed into a new Scratch pane's default shell: start `cmd` at a
/// bare `>` prompt and clear the screen, so nothing shows the pane's temp path.
///
/// It works whether the default shell is pwsh or cmd: inside double quotes
/// neither treats `^`, `>` or `&` specially, and there is no `$` for pwsh to
/// expand. The inner cmd strips the quotes and reads `prompt ^>&cls`.
pub const CMD_SWITCH: &str = "cmd /d /q /k \"prompt ^>&cls\"\r";

/// The ready-gate command for pane `n`. cmd drops the caret, so only cmd's
/// output (not the echoed command line, nor pwsh) prints [`gate_marker`].
pub fn gate_cmd(n: u32) -> String {
    format!("echo RDY_^{n}\r")
}

/// What the ready gate waits for at the start of a row.
pub fn gate_marker(n: u32) -> String {
    format!("RDY_{n}")
}

/// Typed once the gate passes, to clear the marker off the screen.
pub const CLEAR_AFTER_GATE: &str = "cls\r";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_strings_match_the_spike() {
        assert!(CMD_SWITCH.contains("prompt ^>&cls"));
        assert!(CMD_SWITCH.ends_with('\r'));
        assert_eq!(gate_cmd(3), "echo RDY_^3\r");
        assert_eq!(gate_marker(3), "RDY_3");
        // The echoed command line never reads as the marker.
        assert!(!gate_cmd(3).starts_with(&gate_marker(3)));
    }

    #[test]
    fn errors_read_as_text() {
        assert!(SourceError::AtCapacity.to_string().contains("busy"));
    }

    #[test]
    fn ready_resolves_at_once() {
        assert_eq!(futures::executor::block_on(ready(7)), 7);
    }
}
