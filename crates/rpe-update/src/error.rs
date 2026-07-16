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

    /// The server responded 403, GitHub's and GitLab's shared rate-limit
    /// signal. Split out from [`UpdateError::Http`] because it's the one
    /// failure mode worth telling the user about specifically ("try again in
    /// a bit") rather than treating as a generic feed error.
    #[error("update feed rate-limited the request (HTTP 403); try again later")]
    RateLimited,

    /// The feed was reachable and answered successfully, but has no release
    /// published yet (an empty GitLab releases list). Deliberately distinct
    /// from [`UpdateError::Malformed`]: this is an expected, valid state for
    /// a freshly created release mirror, not a feed bug — callers should
    /// treat it like [`crate::outcome::UpdateOutcome::UpToDate`] rather than
    /// surfacing an error.
    #[error("update feed has no release published yet")]
    NoRelease,

    /// The response was reachable and successfully read, but wasn't a
    /// release feed this crate understands: invalid JSON, or valid JSON
    /// missing fields the feed parser requires. Also used for an unparsable
    /// or incomplete `SHA256SUMS` file, since that's the same "the server
    /// sent us something we don't understand" failure mode.
    #[error("update feed response was malformed: {0}")]
    Malformed(String),

    /// A downloaded asset's SHA-256 digest didn't match the expected value
    /// from `SHA256SUMS`. The partial/corrupt download is deleted before
    /// this error is returned — callers never see a file left on disk that
    /// failed verification.
    #[error(
        "downloaded file {name} failed SHA-256 verification: expected {expected}, got {actual}"
    )]
    ChecksumMismatch {
        name: String,
        expected: String,
        actual: String,
    },

    /// The download failed partway through (connection reset, truncated
    /// body, or a local I/O error writing the temp file). The partial
    /// download is deleted before this error is returned.
    #[error("download of {name} failed: {message}")]
    DownloadFailed { name: String, message: String },

    /// The requested operation isn't available on this platform yet — e.g.
    /// one-click install hand-off on macOS (#184), or a platform this build
    /// ships no installer for. Distinct from a *failed* attempt: nothing was
    /// tried.
    #[error("{0}")]
    Unsupported(String),

    /// A verified installer artifact couldn't be launched (e.g. `msiexec`
    /// wasn't found, or the OS refused to spawn it). The current install is
    /// untouched — the hand-off never started.
    #[error("failed to launch installer {program}: {message}")]
    InstallLaunchFailed { program: String, message: String },
}

pub type Result<T> = std::result::Result<T, UpdateError>;
