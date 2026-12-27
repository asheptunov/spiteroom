//! What each of the crate's errors says.

use std::error::Error;
use std::fmt;

use crate::contract::ValidationError;
use crate::panic_store::PanicStoreError;
use crate::spool::SpoolError;
use crate::transport::TransportError;

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(message) => write!(f, "network request failed: {message}"),
            Self::Timeout(message) => write!(f, "request timed out: {message}"),
            Self::Http { status, .. } => write!(f, "server returned HTTP {status}"),
            Self::InvalidResponse(message) => write!(f, "server response was invalid: {message}"),
            Self::InsecureEndpoint => f.write_str(
                "endpoint must use HTTPS (HTTP is allowed only for a loopback test server)",
            ),
        }
    }
}

impl Error for TransportError {}

impl fmt::Display for SpoolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "spool I/O failed at {}: {source}", path.display())
            }
            Self::InvalidSubmission(error) => write!(f, "submission is not valid: {error}"),
            Self::ItemLimit(limit) => {
                write!(f, "spool contains the maximum of {limit} submissions")
            }
            Self::ByteLimit(limit) => write!(f, "spool would exceed its {limit}-byte disk bound"),
            Self::IdCollision => {
                f.write_str("submission ID already exists with different request bytes")
            }
            Self::NotFound(id) => write!(f, "submission {id} is not queued"),
            Self::UnsafeFileName => f.write_str("unsafe corrupt-entry file name"),
            Self::Serialize(error) => write!(f, "spool record cannot be serialized: {error}"),
        }
    }
}

impl Error for SpoolError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::InvalidSubmission(error) => Some(error),
            _ => None,
        }
    }
}

impl From<ValidationError> for SpoolError {
    fn from(error: ValidationError) -> Self {
        Self::InvalidSubmission(error)
    }
}

impl fmt::Display for PanicStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(
                f,
                "panic recovery I/O failed at {}: {source}",
                path.display()
            ),
            Self::Serialize(error) => write!(f, "panic recovery JSON is invalid: {error}"),
            Self::InvalidSubmission(error) => write!(f, "panic submission is invalid: {error}"),
            Self::MalformedCapture => f.write_str("panic capture is malformed"),
            Self::UnsafeFileName => f.write_str("panic recovery file name is unsafe"),
            Self::UnsupportedQueueRecord => {
                f.write_str("panic queue record version is unsupported")
            }
            Self::MismatchedQueueRecord => {
                f.write_str("panic queue record identity does not match its request")
            }
            Self::QueueLimit => f.write_str("panic delivery queue reached its local storage limit"),
        }
    }
}

impl Error for PanicStoreError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Serialize(error) => Some(error),
            Self::InvalidSubmission(error) => Some(error),
            _ => None,
        }
    }
}

impl From<ValidationError> for PanicStoreError {
    fn from(error: ValidationError) -> Self {
        Self::InvalidSubmission(error)
    }
}
