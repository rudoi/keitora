//! How a Surface call fails, and the future every call returns.
//!
//! Each call returns a boxed `'static` future, so the app can hold an `Arc<dyn Surface>`
//! and spawn the call on its own executor. Arguments are copied before the future is
//! built; nothing borrows `self`.

use std::fmt;

use futures::future::BoxFuture;

/// A backend call's future.
pub type BackendFuture<T> = BoxFuture<'static, Result<T, BackendError>>;

/// Why a backend call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendError {
    /// The project, worktree or drive named in the call does not exist.
    NotFound(String),
    /// The call's arguments don't fit the current state.
    Invalid(String),
    /// The backend can't do it right now (for example, the daemon is down).
    Unavailable(String),
    /// The call failed on the backend's side.
    Failed(String),
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BackendError::NotFound(m) => write!(f, "not found: {m}"),
            BackendError::Invalid(m) => write!(f, "invalid: {m}"),
            BackendError::Unavailable(m) => write!(f, "unavailable: {m}"),
            BackendError::Failed(m) => write!(f, "failed: {m}"),
        }
    }
}

impl BackendError {
    /// The message without its kind, as the board shows it inline.
    pub fn message(&self) -> &str {
        match self {
            BackendError::NotFound(m)
            | BackendError::Invalid(m)
            | BackendError::Unavailable(m)
            | BackendError::Failed(m) => m,
        }
    }
}

impl std::error::Error for BackendError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_render_their_kind() {
        assert_eq!(
            BackendError::NotFound("proj".into()).to_string(),
            "not found: proj"
        );
        assert_eq!(BackendError::Failed("x".into()).to_string(), "failed: x");
        assert_eq!(BackendError::Invalid("y".into()).to_string(), "invalid: y");
        assert_eq!(
            BackendError::Unavailable("z".into()).to_string(),
            "unavailable: z"
        );
        assert_eq!(BackendError::Invalid("y".into()).message(), "y");
        assert_eq!(BackendError::NotFound("n".into()).message(), "n");
    }
}
