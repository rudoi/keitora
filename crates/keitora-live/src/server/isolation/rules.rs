//! The pure rules of a herdr server: pipe and socket names, markers, the status
//! and the server command.

use super::*;

// ---- pure pieces ------------------------------------------------------------

/// The named pipe herdr serves a socket path on: `\\.\pipe\` + the path string,
/// exactly as interprocess's `GenericNamespaced` builds it from
/// `path.to_string_lossy()`.
pub fn pipe_name(socket: &Path) -> String {
    format!(r"\\.\pipe\{}", socket.to_string_lossy())
}

/// The client socket herdr derives from an API socket override: the same
/// directory, `<stem>-client.sock` (herdr's `derive_client_socket_from_api_socket`).
pub fn client_socket_for(api: &Path) -> PathBuf {
    let stem = api.file_stem().and_then(|s| s.to_str()).unwrap_or("herdr");
    let parent = api.parent().unwrap_or_else(|| Path::new(""));
    parent.join(format!("{stem}-client.sock"))
}

/// A server's two marker files, which also name its two pipes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocketPaths {
    pub api: PathBuf,
    pub client: PathBuf,
}

impl SocketPaths {
    /// The live server's: herdr's config dir is `<keitora home>\herdr\config\herdr`.
    pub fn live(keitora_home: &Path) -> Self {
        let dir = keitora_home.join("herdr").join("config").join("herdr");
        Self {
            api: dir.join("herdr.sock"),
            client: dir.join("herdr-client.sock"),
        }
    }

    /// An isolated server's, from the `HERDR_SOCKET_PATH` its env sets.
    pub fn isolated(env: &HerdrEnv) -> Result<Self, IsolationError> {
        let api = env
            .set
            .iter()
            .find(|(k, _)| k == "HERDR_SOCKET_PATH")
            .map(|(_, v)| PathBuf::from(v))
            .ok_or_else(|| {
                IsolationError::Refused("isolated env has no HERDR_SOCKET_PATH".into())
            })?;
        Ok(Self {
            client: client_socket_for(&api),
            api,
        })
    }

    pub fn pipes(&self) -> [String; 2] {
        [pipe_name(&self.api), pipe_name(&self.client)]
    }

    /// What `rules` serve the two sockets on, API first.
    pub fn endpoints(
        &self,
        rules: &dyn crate::server::platform::PlatformRules,
    ) -> Result<[String; 2], String> {
        Ok([rules.endpoint(&self.api)?, rules.endpoint(&self.client)?])
    }
}

/// Pipe names are case-insensitive.
pub fn same_pipe(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// A socket marker: herdr writes `<pid>:<unix_nanos>` at the socket path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marker {
    pub pid: u32,
    pub nanos: u128,
}

/// Parse a marker; surrounding whitespace is ignored, anything else is an error.
pub fn parse_marker(text: &str) -> Result<Marker, IsolationError> {
    let bad = || IsolationError::Marker(format!("malformed marker {:?}", text.trim()));
    let (pid, nanos) = text.trim().split_once(':').ok_or_else(bad)?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(pid) || !digits(nanos) {
        return Err(bad());
    }
    let pid: u32 = pid.parse().map_err(|_| bad())?;
    let nanos: u128 = nanos.parse().map_err(|_| bad())?;
    if pid == 0 {
        return Err(bad());
    }
    Ok(Marker { pid, nanos })
}

/// An image path's file name, normalised.
pub fn image_file_name(image: &str) -> String {
    normalize_path(image)
        .rsplit('\\')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// Whether an image path is the stock herdr binary (by file name). This is the
/// live server's identity check: the fork's `keitora-herdr.exe` never passes it.
pub fn is_herdr_image(image: &str) -> bool {
    image_file_name(image).eq_ignore_ascii_case(HERDR_IMAGE)
}

/// Whether an image path is the keitora-herdr fork (by file name): the managed server's
/// identity check. A stock `herdr.exe` never passes it.
pub fn is_fork_image(image: &str) -> bool {
    image_file_name(image).eq_ignore_ascii_case(FORK_IMAGE)
}

/// Whether a program path is the stock herdr, by `rules`: [`is_herdr_image`] on Windows, a
/// last part of exactly `herdr` on a Mac (`keitora-herdr` never is).
pub fn is_stock_herdr_image(
    image: &str,
    rules: &dyn crate::server::platform::PlatformRules,
) -> bool {
    use crate::server::platform::OwnershipProof;
    match rules.proof() {
        OwnershipProof::Markers => is_herdr_image(image),
        OwnershipProof::SocketPeers => image.rsplit('/').next() == Some("herdr"),
    }
}

/// What `status server --json` says, as far as the guards care.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusFacts {
    pub running: bool,
    pub detached_daemon: Option<bool>,
    pub socket: Option<String>,
    pub version: Option<String>,
}

pub fn parse_status(v: &Value) -> StatusFacts {
    StatusFacts {
        running: v.get("running").and_then(Value::as_bool).unwrap_or(false),
        detached_daemon: v
            .pointer("/capabilities/detached_server_daemon")
            .and_then(Value::as_bool),
        socket: v.get("socket").and_then(Value::as_str).map(str::to_string),
        version: v.get("version").and_then(Value::as_str).map(str::to_string),
    }
}
/// Whether a server-only variable is allowed: one of [`SERVER_HERDR_VARS`],
/// or a `KEITORA_PERF_*` switch.
pub fn check_server_vars(vars: &[(String, OsString)]) -> Result<(), IsolationError> {
    for (k, _) in vars {
        let herdr = SERVER_HERDR_VARS.iter().any(|n| n.eq_ignore_ascii_case(k));
        let perf = k.len() > PERF_VAR_PREFIX.len()
            && k.get(..PERF_VAR_PREFIX.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(PERF_VAR_PREFIX));
        if !herdr && !perf {
            return Err(IsolationError::Refused(format!(
                "`{k}` is not a server-only variable"
            )));
        }
    }
    Ok(())
}

/// `herdr server` (foreground) with the isolated env and the server-only
/// variables. The one place a server command is built; it never goes through
/// the CLI allowlist, which refuses `server`.
pub fn server_command(
    env: &HerdrEnv,
    server_vars: &[(String, OsString)],
) -> Result<Command, IsolationError> {
    check_server_vars(server_vars)?;
    let mut cmd = Command::new(&env.exe);
    cmd.arg("server");
    env.apply(&mut cmd);
    for (k, v) in server_vars {
        cmd.env(k, v);
    }
    configure_command(&mut cmd);
    cmd.stdin(Stdio::null());
    Ok(cmd)
}

/// The session file herdr writes into its config dir.
pub const SESSION_FILE: &str = "session.json";
