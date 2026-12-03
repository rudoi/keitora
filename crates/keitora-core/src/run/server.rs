//! What the home's terminal server runs with: its binary, its home and sockets, how long it
//! lives, and where its panes' environment comes from. Built from the Run settings' homes;
//! `keitora-live`'s server consumes it.

use std::path::{Path, PathBuf};

use super::{Homes, PaneEnv};

/// How long the server a run starts lives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServerLife {
    /// Started detached: the server and its panes outlive the app, and a later run adopts
    /// it. A run's default.
    #[default]
    Detached,
    /// Started in a kill-on-close Job: the server ends with the process that started it
    /// (tests and harness lanes).
    KillOnClose,
}

impl ServerLife {
    /// `detached` or `kill-on-close`.
    pub fn parse(s: &str) -> Option<ServerLife> {
        match s.trim() {
            "detached" => Some(ServerLife::Detached),
            "kill-on-close" => Some(ServerLife::KillOnClose),
            _ => None,
        }
    }
}

/// The server's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerSettings {
    /// The keitora-herdr build the server runs.
    pub bin: PathBuf,
    /// The server's home (config, state, sockets and logs live under it).
    pub home: PathBuf,
    /// `None`: derived from `home`.
    pub api_socket: Option<PathBuf>,
    /// `None`: derived from the API socket.
    pub client_socket: Option<PathBuf>,
    pub life: ServerLife,
    pub pane_env: PaneEnv,
}

impl ServerSettings {
    /// The server of a run on `homes`, running `bin` (the Run settings' herdr build, else
    /// the bundled one the caller found).
    pub fn from_homes(homes: &Homes, bundled: &Path) -> ServerSettings {
        ServerSettings {
            bin: homes
                .herdr
                .bin
                .clone()
                .unwrap_or_else(|| bundled.to_path_buf()),
            home: homes.herdr.home.clone(),
            api_socket: homes.herdr.api_socket.clone(),
            client_socket: homes.herdr.client_socket.clone(),
            life: homes.server_life,
            pane_env: homes.pane_env,
        }
    }

    /// A test's server in `home`, running `bin`: it ends with the test process, and its
    /// panes take this process's environment.
    pub fn for_tests(bin: PathBuf, home: PathBuf) -> ServerSettings {
        ServerSettings {
            bin,
            home,
            api_socket: None,
            client_socket: None,
            life: ServerLife::KillOnClose,
            pane_env: PaneEnv::Process,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_life_parses_its_two_names_only() {
        assert_eq!(ServerLife::parse("detached"), Some(ServerLife::Detached));
        assert_eq!(
            ServerLife::parse(" kill-on-close "),
            Some(ServerLife::KillOnClose)
        );
        for bad in ["", "Detached", "job", "kill_on_close"] {
            assert_eq!(ServerLife::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_server_outlives_its_app_by_default() {
        assert_eq!(ServerLife::default(), ServerLife::Detached);
    }

    #[test]
    fn a_test_server_ends_with_the_test_and_hands_panes_its_env() {
        let s = ServerSettings::for_tests("D:/b/keitora-herdr.exe".into(), "D:/t/herdr".into());
        assert_eq!(s.life, ServerLife::KillOnClose);
        assert_eq!(s.pane_env, PaneEnv::Process);
        assert_eq!((s.api_socket, s.client_socket), (None, None));
        assert_eq!(s.home, PathBuf::from("D:/t/herdr"));
    }
}
