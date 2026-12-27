//! Durable, headless client for versioned SpiteRoom Intake submissions.
//!
//! The crate owns the wire types, an injectable synchronous transport, and
//! bounded disk spools: v1 reports, and v2 feedback with images. It deliberately has no GUI dependency: callers put
//! the client on their existing worker boundary and render [`QueueState`] in
//! whichever interface initiated the submission.

mod client;
mod contract;
mod contract_v2;
mod errors;
mod image_client;
mod image_delivery;
mod image_prep;
mod image_store;
mod panic_capture;
mod panic_store;
mod spool;
mod transport;
mod transport_v2;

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
pub use contract_v2::{
    ImageAttachment, ImageConsent, ImageLimits, ImageMediaType, ImageReceipt, ImageRole,
    ImageSubmission, UploadGrant, UploadToken, MAX_IMAGES, MAX_IMAGE_BYTES, MAX_IMAGE_EDGE,
    MAX_IMAGE_PIXELS,
};
pub use image_client::{ImageEntry, ImageFeedbackClient, ImageOutcome, ImageQueueState};
pub use image_prep::{prepare_image, ColorHandling, ImageSource, PrepareError, PreparedImage};
pub use image_store::ImageSpool;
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
pub use transport_v2::{ImageRequestError, ImageTransport};
