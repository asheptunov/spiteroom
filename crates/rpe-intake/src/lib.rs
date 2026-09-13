//! Durable, headless client for versioned SpiteRoom Intake submissions.
//!
//! The crate owns the v1 wire types, an injectable synchronous transport, and
//! a bounded disk spool. It deliberately has no GUI dependency: callers put
//! the client on their existing worker boundary and render [`QueueState`] in
//! whichever interface initiated the submission.

mod client;
mod contract;
mod panic_capture;
mod panic_store;
mod spool;
mod transport;

pub use client::{
    BackoffPolicy, Clock, DeliveryOutcome, JitterSource, SubmissionClient, SystemClock,
    XorShiftJitter,
};
pub use contract::{
    canonical_request_sha256, ApiError, ApiErrorCode, AppInfo, Architecture, Attachment,
    AttachmentRole, BugReport, CompatibilityReport, Consent, DataLossReport, DiagnosticReport,
    DisclosurePreference, FeatureRequest, MediaType, NativeCrashReport, PanicReport, Payload,
    PerformanceReport, Platform, Receipt, ReceiptStatus, RouteClass, SecurityReport, Submission,
    SubmissionId, SubmissionKind, SupportRequest, TelemetryBatch, TelemetryEvent, UtcTimestamp,
    ValidationCode, ValidationError, MAX_LONG_TEXT_BYTES,
};
pub use panic_capture::{
    current_architecture, current_platform, write_panic_capture, PanicCapture,
};
pub use panic_store::{
    PanicLog, PanicRecoveryPolicy, PanicRecoverySnapshot, PanicRecoveryStore, PanicStoreError,
    QueuedPanic,
};
pub use spool::{
    CorruptEntry, QueueEntry, QueueEntryStatus, QueueState, SpoolError, SpoolPolicy, SpoolStore,
};
pub use transport::{
    resolve_endpoint, RetryClass, RetryClassifier, SubmissionTransport, TransportError,
    UreqTransport, DEFAULT_ENDPOINT,
};
