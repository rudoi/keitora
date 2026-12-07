//! Where a server's files are: its home, its build, its config, its two sockets (and what
//! the system serves them on), its log folder and the session files the fork
//! restores from.

use std::path::PathBuf;

use crate::server::isolation::{client_socket_for, SocketPaths, SESSION_FILE};
use crate::server::platform::{app_dir, PlatformRules};

use super::ServerSettings;

/// The session files the fork restores from besides [`SESSION_FILE`]; every start deletes
/// them all.
pub const SESSION_HISTORY: &str = "session-history.json";
pub const SESSION_SNAPSHOTS: &str = "session-snapshots";

/// A server's paths, derived once from its settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerPaths {
    /// The server's home.
    pub home: PathBuf,
    /// The build it runs.
    pub bin: PathBuf,
    /// The API socket: the settings' own, else `<home>\config\keitora-herdr\herdr.sock`.
    pub api_socket: PathBuf,
    /// The client socket: the settings' own, else beside the API socket
    /// (`<stem>-client.sock`, as herdr derives it).
    pub client_socket: PathBuf,
}

impl ServerPaths {
    /// The paths of the server `settings` describe, by `rules` (where its default API
    /// socket is).
    pub fn new(rules: &dyn PlatformRules, settings: &ServerSettings) -> ServerPaths {
        let home = settings.home.clone();
        let api_socket = settings
            .api_socket
            .clone()
            .unwrap_or_else(|| rules.default_api_socket(&home));
        let client_socket = settings
            .client_socket
            .clone()
            .unwrap_or_else(|| client_socket_for(&api_socket));
        ServerPaths {
            bin: settings.bin.clone(),
            home,
            api_socket,
            client_socket,
        }
    }

    /// The two sockets, whose files are the server's markers.
    pub fn sockets(&self) -> SocketPaths {
        SocketPaths {
            api: self.api_socket.clone(),
            client: self.client_socket.clone(),
        }
    }

    /// The fork's own folder in the home: its config file, socket markers and session files.
    pub fn app_dir(&self) -> PathBuf {
        app_dir(&self.home)
    }

    /// The config file the server reads.
    pub fn config(&self) -> PathBuf {
        self.app_dir().join("config.toml")
    }

    /// Where the server's stdout and stderr go.
    pub fn log_dir(&self) -> PathBuf {
        self.home.join("logs")
    }

    /// The files the fork restores a session from.
    pub fn session_files(&self) -> [PathBuf; 3] {
        let app = self.app_dir();
        [
            app.join(SESSION_FILE),
            app.join(SESSION_HISTORY),
            app.join(SESSION_SNAPSHOTS),
        ]
    }

    /// What the two sockets are served on by `rules`, API first.
    pub fn endpoints(&self, rules: &dyn PlatformRules) -> Result<[String; 2], String> {
        Ok([
            rules.endpoint(&self.api_socket)?,
            rules.endpoint(&self.client_socket)?,
        ])
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::server::platform::{MacRules, WindowsRules};

    fn settings() -> ServerSettings {
        ServerSettings::for_tests(
            PathBuf::from(r"D:\app\herdr\keitora-herdr.exe"),
            PathBuf::from(r"D:\t\root\herdr"),
        )
    }

    #[test]
    fn a_server_keeps_its_config_sockets_and_logs_in_its_home() {
        let home = PathBuf::from(r"D:\t\root\herdr");
        let app = home.join("config").join("keitora-herdr");
        // Where the sockets are by default is the rules' call: a Mac's beside the home, a
        // Windows server's in its own folder.
        let mac = ServerPaths::new(&MacRules, &settings());
        assert_eq!(mac.api_socket, home.join("k.sock"));
        assert_eq!(mac.client_socket, home.join("k-client.sock"));
        let p = ServerPaths::new(&WindowsRules, &settings());
        assert_eq!(p.api_socket, app.join("herdr.sock"));
        assert_eq!(p.client_socket, app.join("herdr-client.sock"));
        for p in [mac, p] {
            assert_eq!(p.app_dir(), app);
            assert_eq!(p.config(), app.join("config.toml"));
            assert_eq!(p.log_dir(), home.join("logs"));
            assert_eq!(
                p.session_files(),
                [
                    app.join("session.json"),
                    app.join("session-history.json"),
                    app.join("session-snapshots"),
                ]
            );
            assert_eq!(p.bin, PathBuf::from(r"D:\app\herdr\keitora-herdr.exe"));
        }
    }

    #[test]
    fn given_sockets_win_and_name_the_endpoints() {
        let api = Path::new("D:").join("s").join("api.sock");
        let mut s = settings();
        s.api_socket = Some(api.clone());
        let p = ServerPaths::new(&WindowsRules, &s);
        let client = api.with_file_name("api-client.sock");
        assert_eq!(p.client_socket, client);
        assert_eq!(
            ServerPaths::new(&MacRules, &s),
            p,
            "given sockets win under both"
        );
        let mac = p.endpoints(&MacRules).unwrap();
        assert_eq!(mac.map(PathBuf::from), [api.clone(), client.clone()]);
        let endpoints = p.endpoints(&WindowsRules).unwrap();
        use crate::server::isolation::pipe_name;
        assert_eq!(endpoints, [pipe_name(&api), pipe_name(&client)]);
        assert!(endpoints[0].starts_with(r"\\.\pipe\"));
        let own = Path::new("D:").join("s").join("c.sock");
        s.client_socket = Some(own.clone());
        assert_eq!(ServerPaths::new(&WindowsRules, &s).client_socket, own);
    }
}
