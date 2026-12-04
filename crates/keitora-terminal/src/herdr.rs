//! The error a herdr call reports. The calls themselves (the typed CLI, its allowlist and
//! the server) live in `keitora-live`'s server module; the pane sources and the attach
//! errors here only map what a call reported.

use std::fmt;

/// What a herdr call can fail with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HerdrError {
    /// The process could not be spawned (or its output read).
    Spawn(String),
    /// The call overran its deadline; the child was killed.
    Timeout { args: String },
    /// herdr printed a `{"error":{code,message}}` body.
    Api { code: String, message: String },
    /// A non-zero exit with no error body.
    Exit { code: Option<i32>, stderr: String },
    /// The output did not have the expected shape.
    Parse(String),
    /// The server is not running; this crate never starts one.
    Down(String),
    /// Something about the local setup (no home, no binary).
    Setup(String),
    /// The argv is not one of the allowed shapes, or names a pane or terminal
    /// this process did not create; nothing was run.
    Refused(String),
}

impl HerdrError {
    /// The API error code, if this is one.
    pub fn api_code(&self) -> Option<&str> {
        match self {
            HerdrError::Api { code, .. } => Some(code),
            _ => None,
        }
    }
}

impl fmt::Display for HerdrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HerdrError::Spawn(m) => write!(f, "herdr could not be run: {m}"),
            HerdrError::Timeout { args } => write!(f, "herdr {args} timed out"),
            HerdrError::Api { code, message } => write!(f, "herdr error {code}: {message}"),
            HerdrError::Exit { code, stderr } => {
                write!(f, "herdr exited with {code:?}: {}", stderr.trim())
            }
            HerdrError::Parse(m) => write!(f, "unexpected herdr output: {m}"),
            HerdrError::Down(m) => write!(f, "herdr server is not running: {m}"),
            HerdrError::Setup(m) => write!(f, "herdr setup: {m}"),
            HerdrError::Refused(m) => write!(f, "herdr call refused: {m}"),
        }
    }
}

impl std::error::Error for HerdrError {}
