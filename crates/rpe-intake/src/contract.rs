use std::collections::HashSet;
use std::fmt;

use chrono::{DateTime, Duration, Utc};
use serde::{de::Error as _, Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const SCHEMA_VERSION: &str = "1";
pub const MAX_SHORT_TEXT_BYTES: usize = 256;
pub const MAX_LONG_TEXT_BYTES: usize = 16_384;
pub const MAX_LIST_ITEMS: usize = 20;
pub const MAX_ATTACHMENTS: usize = 8;
pub const MAX_ATTACHMENT_BYTES: u64 = 10_485_760;
pub const MAX_ATTACHMENT_TOTAL_BYTES: u64 = 20_971_520;
pub const MAX_REQUEST_BYTES: usize = 1_048_576;
pub const MAX_TELEMETRY_EVENTS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionKind {
    FeatureRequest,
    BugReport,
    CompatibilityReport,
    PerformanceReport,
    DataLossReport,
    SupportRequest,
    SecurityReport,
    DiagnosticReport,
    PanicReport,
    NativeCrashReport,
    TelemetryBatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteClass {
    General,
    Restricted,
}

impl RouteClass {
    pub fn path(self) -> &'static str {
        match self {
            Self::General => "/v1/submissions/general",
            Self::Restricted => "/v1/submissions/restricted",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Windows,
    Macos,
    Linux,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Architecture {
    X86_64,
    Aarch64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaType {
    ApplicationJson,
    Minidump,
    SpiteRoomDiagnosticsZip,
    Zip,
    TextPlain,
}

impl MediaType {
    const DIAGNOSTICS_MEDIA_TYPE: &'static str = env!("RPE_BRAND_INTAKE_DIAGNOSTICS_MEDIA_TYPE");

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ApplicationJson => "application/json",
            Self::Minidump => "application/x-minidump",
            Self::SpiteRoomDiagnosticsZip => Self::DIAGNOSTICS_MEDIA_TYPE,
            Self::Zip => "application/zip",
            Self::TextPlain => "text/plain",
        }
    }
}

impl Serialize for MediaType {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MediaType {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        match value.as_str() {
            "application/json" => Ok(Self::ApplicationJson),
            "application/x-minidump" => Ok(Self::Minidump),
            v if v == Self::DIAGNOSTICS_MEDIA_TYPE => Ok(Self::SpiteRoomDiagnosticsZip),
            "application/zip" => Ok(Self::Zip),
            "text/plain" => Ok(Self::TextPlain),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &[
                    "application/json",
                    "application/x-minidump",
                    Self::DIAGNOSTICS_MEDIA_TYPE,
                    "application/zip",
                    "text/plain",
                ],
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentRole {
    Diagnostics,
    NativeCrashDump,
    PanicBacktrace,
    SupportingText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisclosurePreference {
    Private,
    Coordinated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
    Accepted,
    Duplicate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiErrorCode {
    ValidationFailed,
    UnsupportedSchemaVersion,
    UnknownKind,
    RouteMismatch,
    InvalidSubmissionId,
    InvalidSubmittedAt,
    SubmittedAtTooFarFuture,
    InvalidUtf8,
    RequestTooLarge,
    AttachmentTotalTooLarge,
    IdempotencyConflict,
    TelemetryNotEnabled,
    RateLimited,
    TemporarilyUnavailable,
    InternalError,
}

impl ApiErrorCode {
    pub fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::RateLimited | Self::TemporarilyUnavailable | Self::InternalError
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationCode {
    ValidationFailed,
    UnsupportedSchemaVersion,
    UnknownKind,
    RouteMismatch,
    InvalidSubmissionId,
    InvalidSubmittedAt,
    SubmittedAtTooFarFuture,
    RequestTooLarge,
    AttachmentTotalTooLarge,
    DuplicateAttachmentId,
    DiagnosticConsentMismatch,
    AttachmentDeclarationMismatch,
    TelemetryNotEnabled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    pub code: ValidationCode,
    pub path: &'static str,
    pub message: String,
}

impl ValidationError {
    pub(crate) fn new(
        code: ValidationCode,
        path: &'static str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code,
            path,
            message: message.into(),
        }
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

impl std::error::Error for ValidationError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct SubmissionId(Uuid);

impl SubmissionId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    pub fn parse(value: &str) -> Result<Self, ValidationError> {
        let parsed = Uuid::parse_str(value).map_err(|_| {
            ValidationError::new(
                ValidationCode::InvalidSubmissionId,
                "$.submission_id",
                "submission ID must be a lowercase UUID v4",
            )
        })?;
        if parsed.get_version_num() != 4 || parsed.hyphenated().to_string() != value {
            return Err(ValidationError::new(
                ValidationCode::InvalidSubmissionId,
                "$.submission_id",
                "submission ID must be a lowercase UUID v4",
            ));
        }
        Ok(Self(parsed))
    }

    pub fn as_uuid(self) -> Uuid {
        self.0
    }
}

impl Default for SubmissionId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for SubmissionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl<'de> Deserialize<'de> for SubmissionId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(D::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct UtcTimestamp(String);

impl UtcTimestamp {
    pub fn new(value: impl Into<String>) -> Result<Self, ValidationError> {
        let value = value.into();
        if !value.ends_with('Z') || DateTime::parse_from_rfc3339(&value).is_err() {
            return Err(ValidationError::new(
                ValidationCode::InvalidSubmittedAt,
                "$.submitted_at",
                "timestamp must be RFC 3339 UTC ending in Z",
            ));
        }
        Ok(Self(value))
    }

    pub fn from_datetime(value: DateTime<Utc>) -> Self {
        Self(value.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_datetime(&self) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(&self.0)
            .expect("UtcTimestamp is validated at construction")
            .with_timezone(&Utc)
    }
}

impl<'de> Deserialize<'de> for UtcTimestamp {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(D::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppInfo {
    pub version: String,
    pub build_sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Consent {
    pub disclosure_version: String,
    pub actioned_at: UtcTimestamp,
    pub report_content: bool,
    pub diagnostic_attachment: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    pub attachment_id: String,
    pub media_type: MediaType,
    pub byte_length: u64,
    pub sha256: String,
    pub role: AttachmentRole,
}

macro_rules! payload {
    ($name:ident { $($field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name { $(pub $field: $ty),* }
    };
}

payload!(FeatureRequest { title: String, description: String, use_case: Option<String> });
payload!(BugReport { title: String, description: String, steps: Option<Vec<String>>, expected: Option<String>, actual: Option<String> });
payload!(CompatibilityReport { subject: String, component: String, observed: String, expected: Option<String> });
payload!(PerformanceReport {
    operation: String,
    duration_ms: u64,
    description: String
});
payload!(DataLossReport { summary: String, affected_scope: String, recovery_attempted: bool, recovery_details: Option<String> });
payload!(SupportRequest { subject: String, question: String, attempted: Option<String> });
payload!(SecurityReport { summary: String, impact: String, reproduction: Option<String>, disclosure_preference: DisclosurePreference });
payload!(DiagnosticReport {
    summary: String,
    diagnostic_attached: bool
});
payload!(PanicReport {
    summary: String,
    panic_message: String,
    backtrace_attached: bool
});
payload!(NativeCrashReport {
    summary: String,
    signal_or_exception: String,
    dump_attached: bool
});
payload!(TelemetryEvent {
    name: String,
    occurred_at: UtcTimestamp,
    count: u32
});
payload!(TelemetryBatch { events: Vec<TelemetryEvent> });

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payload {
    FeatureRequest(FeatureRequest),
    BugReport(BugReport),
    CompatibilityReport(CompatibilityReport),
    PerformanceReport(PerformanceReport),
    DataLossReport(DataLossReport),
    SupportRequest(SupportRequest),
    SecurityReport(SecurityReport),
    DiagnosticReport(DiagnosticReport),
    PanicReport(PanicReport),
    NativeCrashReport(NativeCrashReport),
    TelemetryBatch(TelemetryBatch),
}

impl Serialize for Payload {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut value = match self {
            Self::FeatureRequest(value) => serde_json::to_value(value),
            Self::BugReport(value) => serde_json::to_value(value),
            Self::CompatibilityReport(value) => serde_json::to_value(value),
            Self::PerformanceReport(value) => serde_json::to_value(value),
            Self::DataLossReport(value) => serde_json::to_value(value),
            Self::SupportRequest(value) => serde_json::to_value(value),
            Self::SecurityReport(value) => serde_json::to_value(value),
            Self::DiagnosticReport(value) => serde_json::to_value(value),
            Self::PanicReport(value) => serde_json::to_value(value),
            Self::NativeCrashReport(value) => serde_json::to_value(value),
            Self::TelemetryBatch(value) => serde_json::to_value(value),
        }
        .map_err(serde::ser::Error::custom)?;
        if let Value::Object(fields) = &mut value {
            fields.retain(|_, value| !value.is_null());
        }
        value.serialize(serializer)
    }
}

impl Payload {
    pub fn kind(&self) -> SubmissionKind {
        match self {
            Self::FeatureRequest(_) => SubmissionKind::FeatureRequest,
            Self::BugReport(_) => SubmissionKind::BugReport,
            Self::CompatibilityReport(_) => SubmissionKind::CompatibilityReport,
            Self::PerformanceReport(_) => SubmissionKind::PerformanceReport,
            Self::DataLossReport(_) => SubmissionKind::DataLossReport,
            Self::SupportRequest(_) => SubmissionKind::SupportRequest,
            Self::SecurityReport(_) => SubmissionKind::SecurityReport,
            Self::DiagnosticReport(_) => SubmissionKind::DiagnosticReport,
            Self::PanicReport(_) => SubmissionKind::PanicReport,
            Self::NativeCrashReport(_) => SubmissionKind::NativeCrashReport,
            Self::TelemetryBatch(_) => SubmissionKind::TelemetryBatch,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Submission {
    pub schema_version: String,
    pub submission_id: SubmissionId,
    pub kind: SubmissionKind,
    pub route_class: RouteClass,
    pub submitted_at: UtcTimestamp,
    pub app: AppInfo,
    pub platform: Platform,
    pub architecture: Architecture,
    pub consent: Consent,
    pub payload: Payload,
    pub attachments: Vec<Attachment>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubmission {
    schema_version: String,
    submission_id: SubmissionId,
    kind: SubmissionKind,
    route_class: RouteClass,
    submitted_at: UtcTimestamp,
    app: AppInfo,
    platform: Platform,
    architecture: Architecture,
    consent: Consent,
    payload: Value,
    attachments: Vec<Attachment>,
}

impl<'de> Deserialize<'de> for Submission {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawSubmission::deserialize(deserializer)?;
        let payload = match raw.kind {
            SubmissionKind::FeatureRequest => {
                serde_json::from_value(raw.payload).map(Payload::FeatureRequest)
            }
            SubmissionKind::BugReport => {
                serde_json::from_value(raw.payload).map(Payload::BugReport)
            }
            SubmissionKind::CompatibilityReport => {
                serde_json::from_value(raw.payload).map(Payload::CompatibilityReport)
            }
            SubmissionKind::PerformanceReport => {
                serde_json::from_value(raw.payload).map(Payload::PerformanceReport)
            }
            SubmissionKind::DataLossReport => {
                serde_json::from_value(raw.payload).map(Payload::DataLossReport)
            }
            SubmissionKind::SupportRequest => {
                serde_json::from_value(raw.payload).map(Payload::SupportRequest)
            }
            SubmissionKind::SecurityReport => {
                serde_json::from_value(raw.payload).map(Payload::SecurityReport)
            }
            SubmissionKind::DiagnosticReport => {
                serde_json::from_value(raw.payload).map(Payload::DiagnosticReport)
            }
            SubmissionKind::PanicReport => {
                serde_json::from_value(raw.payload).map(Payload::PanicReport)
            }
            SubmissionKind::NativeCrashReport => {
                serde_json::from_value(raw.payload).map(Payload::NativeCrashReport)
            }
            SubmissionKind::TelemetryBatch => {
                serde_json::from_value(raw.payload).map(Payload::TelemetryBatch)
            }
        }
        .map_err(D::Error::custom)?;
        Ok(Self {
            schema_version: raw.schema_version,
            submission_id: raw.submission_id,
            kind: raw.kind,
            route_class: raw.route_class,
            submitted_at: raw.submitted_at,
            app: raw.app,
            platform: raw.platform,
            architecture: raw.architecture,
            consent: raw.consent,
            payload,
            attachments: raw.attachments,
        })
    }
}

impl Submission {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        submission_id: SubmissionId,
        submitted_at: UtcTimestamp,
        app: AppInfo,
        platform: Platform,
        architecture: Architecture,
        consent: Consent,
        payload: Payload,
        attachments: Vec<Attachment>,
    ) -> Self {
        let kind = payload.kind();
        let route_class = expected_route(kind);
        Self {
            schema_version: SCHEMA_VERSION.to_string(),
            submission_id,
            kind,
            route_class,
            submitted_at,
            app,
            platform,
            architecture,
            consent,
            payload,
            attachments,
        }
    }

    pub fn from_json(bytes: &[u8], now: DateTime<Utc>) -> Result<Self, ValidationError> {
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(ValidationError::new(
                ValidationCode::RequestTooLarge,
                "$",
                format!("request exceeds {MAX_REQUEST_BYTES} bytes"),
            ));
        }
        let value: Value = serde_json::from_slice(bytes).map_err(|error| {
            ValidationError::new(ValidationCode::ValidationFailed, "$", error.to_string())
        })?;
        let object = value.as_object().ok_or_else(|| {
            ValidationError::new(
                ValidationCode::ValidationFailed,
                "$",
                "submission must be an object",
            )
        })?;
        if object.get("schema_version") != Some(&Value::String(SCHEMA_VERSION.to_string())) {
            return Err(ValidationError::new(
                ValidationCode::UnsupportedSchemaVersion,
                "$.schema_version",
                "only exact string version '1' is supported",
            ));
        }
        let kind = object.get("kind").and_then(Value::as_str).ok_or_else(|| {
            ValidationError::new(
                ValidationCode::UnknownKind,
                "$.kind",
                "kind is not declared by contract v1",
            )
        })?;
        if serde_json::from_value::<SubmissionKind>(Value::String(kind.to_string())).is_err() {
            return Err(ValidationError::new(
                ValidationCode::UnknownKind,
                "$.kind",
                "kind is not declared by contract v1",
            ));
        }
        let submission: Self = serde_json::from_value(value).map_err(|error| {
            let message = error.to_string();
            let code = if message.contains("submission ID") {
                ValidationCode::InvalidSubmissionId
            } else if message.contains("timestamp") {
                ValidationCode::InvalidSubmittedAt
            } else {
                ValidationCode::ValidationFailed
            };
            ValidationError::new(code, "$", message)
        })?;
        submission.validate(now, bytes.len())?;
        Ok(submission)
    }

    pub fn to_json_bytes(&self, now: DateTime<Utc>) -> Result<Vec<u8>, ValidationError> {
        let bytes = serde_json::to_vec(self).map_err(|error| {
            ValidationError::new(ValidationCode::ValidationFailed, "$", error.to_string())
        })?;
        self.validate(now, bytes.len())?;
        Ok(bytes)
    }

    pub fn validate(&self, now: DateTime<Utc>, raw_size: usize) -> Result<(), ValidationError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(ValidationError::new(
                ValidationCode::UnsupportedSchemaVersion,
                "$.schema_version",
                "only exact string version '1' is supported",
            ));
        }
        if self.kind != self.payload.kind() || self.route_class != expected_route(self.kind) {
            return Err(ValidationError::new(
                ValidationCode::RouteMismatch,
                "$.route_class",
                "kind, payload, and route must agree",
            ));
        }
        if self.submitted_at.as_datetime() > now + Duration::hours(24) {
            return Err(ValidationError::new(
                ValidationCode::SubmittedAtTooFarFuture,
                "$.submitted_at",
                "timestamp is more than 24 hours in the future",
            ));
        }
        if raw_size > MAX_REQUEST_BYTES {
            return Err(ValidationError::new(
                ValidationCode::RequestTooLarge,
                "$",
                format!("request exceeds {MAX_REQUEST_BYTES} bytes"),
            ));
        }
        validate_short(&self.app.version, "$.app.version")?;
        if self.app.build_sha.len() != 40 || !is_lower_hex(&self.app.build_sha) {
            return Err(invalid(
                "$.app.build_sha",
                "build SHA must be 40 lowercase hexadecimal characters",
            ));
        }
        validate_short(
            &self.consent.disclosure_version,
            "$.consent.disclosure_version",
        )?;
        validate_payload(&self.payload)?;
        if self.attachments.len() > MAX_ATTACHMENTS {
            return Err(invalid(
                "$.attachments",
                format!("at most {MAX_ATTACHMENTS} attachments are allowed"),
            ));
        }
        let mut ids = HashSet::new();
        let mut total = 0_u64;
        for attachment in &self.attachments {
            if !valid_attachment_id(&attachment.attachment_id) {
                return Err(invalid(
                    "$.attachments",
                    "attachment ID is not an opaque att_ identifier",
                ));
            }
            if !ids.insert(&attachment.attachment_id) {
                return Err(ValidationError::new(
                    ValidationCode::DuplicateAttachmentId,
                    "$.attachments",
                    "attachment IDs must be unique",
                ));
            }
            if attachment.byte_length > MAX_ATTACHMENT_BYTES {
                return Err(invalid(
                    "$.attachments",
                    format!("attachment exceeds {MAX_ATTACHMENT_BYTES} bytes"),
                ));
            }
            if attachment.sha256.len() != 64 || !is_lower_hex(&attachment.sha256) {
                return Err(invalid(
                    "$.attachments",
                    "attachment SHA-256 must be 64 lowercase hexadecimal characters",
                ));
            }
            total = total.saturating_add(attachment.byte_length);
        }
        if total > MAX_ATTACHMENT_TOTAL_BYTES {
            return Err(ValidationError::new(
                ValidationCode::AttachmentTotalTooLarge,
                "$.attachments",
                "aggregate attachment size exceeds the v1 limit",
            ));
        }
        let roles: HashSet<_> = self.attachments.iter().map(|item| item.role).collect();
        if roles.iter().any(|role| {
            matches!(
                role,
                AttachmentRole::Diagnostics
                    | AttachmentRole::PanicBacktrace
                    | AttachmentRole::NativeCrashDump
            )
        }) && !self.consent.diagnostic_attachment
        {
            return Err(ValidationError::new(
                ValidationCode::DiagnosticConsentMismatch,
                "$.consent.diagnostic_attachment",
                "diagnostic attachment disclosure must be true",
            ));
        }
        let declared = match &self.payload {
            Payload::DiagnosticReport(value) => {
                Some((value.diagnostic_attached, AttachmentRole::Diagnostics))
            }
            Payload::PanicReport(value) => {
                Some((value.backtrace_attached, AttachmentRole::PanicBacktrace))
            }
            Payload::NativeCrashReport(value) => {
                Some((value.dump_attached, AttachmentRole::NativeCrashDump))
            }
            _ => None,
        };
        if let Some((flag, role)) = declared {
            if flag != roles.contains(&role) {
                return Err(ValidationError::new(
                    ValidationCode::AttachmentDeclarationMismatch,
                    "$.payload",
                    "payload attachment declaration must match descriptors",
                ));
            }
        }
        Ok(())
    }
}

fn expected_route(kind: SubmissionKind) -> RouteClass {
    if kind == SubmissionKind::SecurityReport {
        RouteClass::Restricted
    } else {
        RouteClass::General
    }
}

fn validate_payload(payload: &Payload) -> Result<(), ValidationError> {
    match payload {
        Payload::FeatureRequest(v) => {
            validate_short(&v.title, "$.payload.title")?;
            validate_long(&v.description, "$.payload.description")?;
            optional_long(&v.use_case, "$.payload.use_case")?;
        }
        Payload::BugReport(v) => {
            validate_short(&v.title, "$.payload.title")?;
            validate_long(&v.description, "$.payload.description")?;
            if let Some(steps) = &v.steps {
                if steps.len() > MAX_LIST_ITEMS {
                    return Err(invalid("$.payload.steps", "too many list items"));
                }
                for step in steps {
                    validate_long(step, "$.payload.steps")?;
                }
            }
            optional_long(&v.expected, "$.payload.expected")?;
            optional_long(&v.actual, "$.payload.actual")?;
        }
        Payload::CompatibilityReport(v) => {
            validate_short(&v.subject, "$.payload.subject")?;
            validate_short(&v.component, "$.payload.component")?;
            validate_long(&v.observed, "$.payload.observed")?;
            optional_long(&v.expected, "$.payload.expected")?;
        }
        Payload::PerformanceReport(v) => {
            validate_short(&v.operation, "$.payload.operation")?;
            if v.duration_ms > 86_400_000 {
                return Err(invalid("$.payload.duration_ms", "duration exceeds one day"));
            }
            validate_long(&v.description, "$.payload.description")?;
        }
        Payload::DataLossReport(v) => {
            validate_long(&v.summary, "$.payload.summary")?;
            validate_short(&v.affected_scope, "$.payload.affected_scope")?;
            optional_long(&v.recovery_details, "$.payload.recovery_details")?;
        }
        Payload::SupportRequest(v) => {
            validate_short(&v.subject, "$.payload.subject")?;
            validate_long(&v.question, "$.payload.question")?;
            optional_long(&v.attempted, "$.payload.attempted")?;
        }
        Payload::SecurityReport(v) => {
            validate_long(&v.summary, "$.payload.summary")?;
            validate_long(&v.impact, "$.payload.impact")?;
            optional_long(&v.reproduction, "$.payload.reproduction")?;
        }
        Payload::DiagnosticReport(v) => validate_long(&v.summary, "$.payload.summary")?,
        Payload::PanicReport(v) => {
            validate_long(&v.summary, "$.payload.summary")?;
            validate_long(&v.panic_message, "$.payload.panic_message")?;
        }
        Payload::NativeCrashReport(v) => {
            validate_long(&v.summary, "$.payload.summary")?;
            validate_short(&v.signal_or_exception, "$.payload.signal_or_exception")?;
        }
        Payload::TelemetryBatch(v) => {
            if v.events.len() > MAX_TELEMETRY_EVENTS {
                return Err(invalid("$.payload.events", "too many telemetry events"));
            }
            for event in &v.events {
                validate_short(&event.name, "$.payload.events.name")?;
                if event.count == 0 {
                    return Err(invalid(
                        "$.payload.events.count",
                        "event count must be positive",
                    ));
                }
            }
        }
    }
    Ok(())
}

fn optional_long(value: &Option<String>, path: &'static str) -> Result<(), ValidationError> {
    if let Some(value) = value {
        validate_long(value, path)?;
    }
    Ok(())
}

fn validate_short(value: &str, path: &'static str) -> Result<(), ValidationError> {
    validate_text(value, MAX_SHORT_TEXT_BYTES, path)
}

fn validate_long(value: &str, path: &'static str) -> Result<(), ValidationError> {
    validate_text(value, MAX_LONG_TEXT_BYTES, path)
}

fn validate_text(value: &str, maximum: usize, path: &'static str) -> Result<(), ValidationError> {
    if value.is_empty() || value.len() > maximum || value.chars().count() > maximum {
        return Err(invalid(
            path,
            format!("text must contain 1 to {maximum} UTF-8 bytes"),
        ));
    }
    Ok(())
}

fn valid_attachment_id(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("att_") else {
        return false;
    };
    (16..=64).contains(&rest.len())
        && rest
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn is_lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn invalid(path: &'static str, message: impl Into<String>) -> ValidationError {
    ValidationError::new(ValidationCode::ValidationFailed, path, message)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub schema_version: String,
    pub receipt_id: String,
    pub submission_id: SubmissionId,
    pub received_at: UtcTimestamp,
    pub canonical_request_sha256: String,
    pub status: ReceiptStatus,
}

impl Receipt {
    pub fn from_json(bytes: &[u8]) -> Result<Self, ValidationError> {
        let receipt: Self =
            serde_json::from_slice(bytes).map_err(|error| invalid("$", error.to_string()))?;
        receipt.validate()?;
        Ok(receipt)
    }

    pub(crate) fn from_hosted_json(bytes: &[u8]) -> Result<Self, ValidationError> {
        let receipt: Self =
            serde_json::from_slice(bytes).map_err(|error| invalid("$", error.to_string()))?;
        receipt.validate_allowing_legacy_v4()?;
        Ok(receipt)
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        self.validate_receipt(false)
    }

    fn validate_allowing_legacy_v4(&self) -> Result<(), ValidationError> {
        self.validate_receipt(true)
    }

    fn validate_receipt(&self, allow_legacy_v4: bool) -> Result<(), ValidationError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(ValidationError::new(
                ValidationCode::UnsupportedSchemaVersion,
                "$.schema_version",
                "receipt schema version must be exact string '1'",
            ));
        }
        let id = Uuid::parse_str(&self.receipt_id)
            .map_err(|_| invalid("$.receipt_id", "receipt ID must be a lowercase UUID v7"))?;
        let version = id.get_version_num();
        if (version != 7 && !(allow_legacy_v4 && version == 4))
            || id.hyphenated().to_string() != self.receipt_id
        {
            return Err(invalid(
                "$.receipt_id",
                "receipt ID must be a lowercase UUID v7",
            ));
        }
        if self.canonical_request_sha256.len() != 64
            || !is_lower_hex(&self.canonical_request_sha256)
        {
            return Err(invalid(
                "$.canonical_request_sha256",
                "digest must be lowercase SHA-256",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiError {
    pub schema_version: String,
    pub error_id: String,
    pub submission_id: Option<SubmissionId>,
    pub code: ApiErrorCode,
    pub message: String,
    pub retryable: bool,
}

impl ApiError {
    pub fn from_json(bytes: &[u8]) -> Result<Self, ValidationError> {
        let error: Self =
            serde_json::from_slice(bytes).map_err(|parse| invalid("$", parse.to_string()))?;
        error.validate()?;
        Ok(error)
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(ValidationError::new(
                ValidationCode::UnsupportedSchemaVersion,
                "$.schema_version",
                "error schema version must be exact string '1'",
            ));
        }
        let id = Uuid::parse_str(&self.error_id)
            .map_err(|_| invalid("$.error_id", "error ID must be a lowercase UUID v7"))?;
        if id.get_version_num() != 7 || id.hyphenated().to_string() != self.error_id {
            return Err(invalid(
                "$.error_id",
                "error ID must be a lowercase UUID v7",
            ));
        }
        validate_short(&self.message, "$.message")?;
        if self.retryable != self.code.is_retryable() {
            return Err(invalid(
                "$.retryable",
                "retryability must agree with the stable error code",
            ));
        }
        Ok(())
    }
}

pub fn canonical_request_sha256(bytes: &[u8]) -> Result<String, ValidationError> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|error| invalid("$", error.to_string()))?;
    let normalized = normalize_line_endings(value);
    let canonical =
        serde_json::to_vec(&normalized).map_err(|error| invalid("$", error.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(canonical)))
}

fn normalize_line_endings(value: Value) -> Value {
    match value {
        Value::String(value) => Value::String(value.replace("\r\n", "\n").replace('\r', "\n")),
        Value::Array(values) => {
            Value::Array(values.into_iter().map(normalize_line_endings).collect())
        }
        Value::Object(values) => Value::Object(
            values
                .into_iter()
                .map(|(key, value)| (key, normalize_line_endings(value)))
                .collect(),
        ),
        other => other,
    }
}
