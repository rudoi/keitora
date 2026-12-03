// Frozen: do not edit. It stands for what installed Tauri apps (up to 0.5.2) do.
// Copied from `src-tauri/src/updater/source.rs` at commit b7c30832.

use std::fmt;

const DEFAULT_OWNER: &str = "rudoi";
const DEFAULT_REPO: &str = "keitora";
/// `owner/repo` override, honoured in every build. Safe: every download must still verify
/// against the embedded public key.
const REPO_ENV: &str = "KEITORA_UPDATE_REPO";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// Connect, DNS or timeout failure.
    Offline,
    /// 403/429 from the API's unauthenticated rate limit.
    RateLimited,
    Http(u16),
    /// The response body could not be read.
    Body,
    /// The HTTP client could not be built.
    Client,
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SourceError::Offline => f.write_str("offline"),
            SourceError::RateLimited => f.write_str("rate limited by GitHub, try again later"),
            SourceError::Http(code) => write!(f, "HTTP {code}"),
            SourceError::Body => f.write_str("unreadable response"),
            SourceError::Client => f.write_str("HTTP client unavailable"),
        }
    }
}

impl std::error::Error for SourceError {}

/// Map an HTTP status (and the `x-ratelimit-remaining` header) to success or an error kind.
pub fn classify(status: u16, ratelimit_remaining: Option<&str>) -> Result<(), SourceError> {
    match status {
        200..=299 => Ok(()),
        429 => Err(SourceError::RateLimited),
        403 if ratelimit_remaining.map(str::trim) == Some("0") => Err(SourceError::RateLimited),
        code => Err(SourceError::Http(code)),
    }
}

/// Parse `owner/repo`: exactly two non-empty segments.
pub fn parse_repo(s: &str) -> Option<(String, String)> {
    let (owner, repo) = s.trim().split_once('/')?;
    if owner.is_empty() || repo.is_empty() || repo.contains('/') {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}
