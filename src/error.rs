//! One error type for the whole crate.
//!
//! The Python original lets exceptions escape from deep helpers and relies on
//! broad `except Exception` blocks at the edges. We keep the same resilience
//! (feed parsing never aborts a search) but make failure explicit in the type
//! system, so callers decide where to degrade instead of guessing.

use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// Malformed JSON, with a byte offset for debugging.
    Json { message: String, offset: usize },
    /// Non-2xx HTTP response.
    Http { status: u16, url: String },
    /// Transport-level failure (curl missing, timeout, TLS, DNS).
    Transport(String),
    /// Malformed document (HTML/XML/feed).
    Parse(String),
    /// Invalid or contradictory configuration.
    Config(String),
    /// Feature not compiled in or not supported on this platform.
    Unsupported(String),
}

impl Error {
    pub fn parse(msg: impl Into<String>) -> Self {
        Error::Parse(msg.into())
    }

    pub fn config(msg: impl Into<String>) -> Self {
        Error::Config(msg.into())
    }

    pub fn transport(msg: impl Into<String>) -> Self {
        Error::Transport(msg.into())
    }

    /// True for failures that are worth retrying (network hiccups), as
    /// opposed to failures that are deterministic (bad config, bad input).
    pub fn is_retryable(&self) -> bool {
        matches!(self, Error::Io(_) | Error::Transport(_))
            || matches!(self, Error::Http { status, .. } if *status == 429 || *status >= 500)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "io error: {e}"),
            Error::Json { message, offset } => write!(f, "json error at byte {offset}: {message}"),
            Error::Http { status, url } => write!(f, "http {status} for {url}"),
            Error::Transport(m) => write!(f, "transport error: {m}"),
            Error::Parse(m) => write!(f, "parse error: {m}"),
            Error::Config(m) => write!(f, "config error: {m}"),
            Error::Unsupported(m) => write!(f, "unsupported: {m}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retryable_classification() {
        assert!(Error::transport("timeout").is_retryable());
        assert!(Error::Http { status: 503, url: "u".into() }.is_retryable());
        assert!(Error::Http { status: 429, url: "u".into() }.is_retryable());
        assert!(!Error::Http { status: 404, url: "u".into() }.is_retryable());
        assert!(!Error::config("bad").is_retryable());
    }

    #[test]
    fn display_is_stable() {
        assert_eq!(
            Error::Json { message: "eof".into(), offset: 7 }.to_string(),
            "json error at byte 7: eof"
        );
    }
}
