//! Typed error taxonomy for update checks.
//!
//! Kept as distinct variants (rather than one generic "request failed") so
//! callers — eventually the GUI settings/notification surface in #180/#181 —
//! can react differently: retry silently on [`UpdateError::Offline`], surface
//! a "try again later" on [`UpdateError::RateLimited`], and log-and-ignore on
//! [`UpdateError::Malformed`] rather than nagging the user about a feed bug.

/// Errors from checking or parsing a release feed.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// The request never reached the server: DNS failure, connection
    /// refused/reset, or a timeout. Typically means the machine is offline.
    #[error("could not reach the update feed: {0}")]
    Offline(String),

    /// The server responded with an HTTP error status other than the
    /// rate-limit case below (e.g. 404, 500).
    #[error("update feed returned HTTP {status}: {message}")]
    Http { status: u16, message: String },

    /// The server responded 403 with GitHub's rate-limit signal. Split out
    /// from [`UpdateError::Http`] because it's the one failure mode worth
    /// telling the user about specifically ("try again in a bit") rather than
    /// treating as a generic feed error.
    #[error("update feed rate-limited the request (HTTP 403); try again later")]
    RateLimited,

    /// The response was reachable and successfully read, but wasn't a
    /// release feed this crate understands: invalid JSON, or valid JSON
    /// missing fields the feed parser requires.
    #[error("update feed response was malformed: {0}")]
    Malformed(String),
}

pub type Result<T> = std::result::Result<T, UpdateError>;
