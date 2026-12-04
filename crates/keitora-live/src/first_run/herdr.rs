//! The desktop app's stock herdr server, which outlives the app and may still hold agent
//! sessions. The migration never stops, restarts or adopts it, and never talks to it: its
//! panes may be agents mid-turn, and the app's real-projects run already keeps any worktree
//! that server still runs out of its own lanes. This only notes whether one may be running,
//! for the log, by a passive look at its socket file.

use std::path::{Path, PathBuf};

/// Whether the desktop app's herdr server may still be running.
pub trait StockHerdrProbe {
    fn may_be_running(&self) -> Result<bool, String>;
}

/// The passive probe: the server's socket file exists under the desktop app's herdr home
/// (`<keitora home>/herdr/config/herdr/herdr.sock`). No connection is ever made; a stale
/// file after a crash reads as "may be running", which changes nothing here.
pub struct SocketProbe {
    pub socket: PathBuf,
}

impl SocketProbe {
    /// The probe for the desktop app's Keitora home `keitora_home`.
    pub fn for_keitora_home(keitora_home: &Path) -> SocketProbe {
        SocketProbe {
            socket: keitora_home
                .join("herdr")
                .join("config")
                .join("herdr")
                .join("herdr.sock"),
        }
    }
}

impl StockHerdrProbe for SocketProbe {
    fn may_be_running(&self) -> Result<bool, String> {
        self.socket
            .try_exists()
            .map_err(|e| format!("{}: {e}", self.socket.display()))
    }
}

/// What the migration did about the desktop app's herdr server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HerdrDecision {
    /// None seems to be running.
    NoneSeen,
    /// One may be running: left exactly as it is.
    LeftRunning,
}

impl HerdrDecision {
    /// The log line.
    pub fn describe(self) -> &'static str {
        match self {
            HerdrDecision::NoneSeen => "no desktop herdr server seen",
            HerdrDecision::LeftRunning => {
                "the desktop app's herdr server may still be running; left alone (its \
                 worktrees stay out of the app's lanes until their panes end)"
            }
        }
    }
}

/// The decision, from `probe`: never anything but leaving the server alone.
pub fn decide(probe: &dyn StockHerdrProbe) -> Result<HerdrDecision, String> {
    Ok(if probe.may_be_running()? {
        HerdrDecision::LeftRunning
    } else {
        HerdrDecision::NoneSeen
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(Result<bool, String>);

    impl StockHerdrProbe for Fake {
        fn may_be_running(&self) -> Result<bool, String> {
            self.0.clone()
        }
    }

    #[test]
    fn a_running_server_is_left_alone_and_none_seen_is_noted() {
        assert_eq!(decide(&Fake(Ok(true))), Ok(HerdrDecision::LeftRunning));
        assert_eq!(decide(&Fake(Ok(false))), Ok(HerdrDecision::NoneSeen));
        assert!(decide(&Fake(Err("probe failed".into()))).is_err());
    }

    #[test]
    fn the_socket_probe_only_looks_at_the_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let probe = SocketProbe::for_keitora_home(tmp.path());
        assert_eq!(probe.may_be_running(), Ok(false));
        std::fs::create_dir_all(probe.socket.parent().unwrap()).unwrap();
        std::fs::write(&probe.socket, b"").unwrap();
        assert_eq!(probe.may_be_running(), Ok(true));
        assert_eq!(
            std::fs::read(&probe.socket).unwrap(),
            b"",
            "the file is never written"
        );
    }
}
