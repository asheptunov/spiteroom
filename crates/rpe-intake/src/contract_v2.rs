//! Contract v2: feedback that carries images. Every other report stays on v1.

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::contract::{
    AppInfo, Architecture, Payload, Platform, RouteClass, Submission, SubmissionId, SubmissionKind,
    UtcTimestamp, ValidationCode, ValidationError,
};
use crate::image_prep::PreparedImage;

const SCHEMA_V2: &str = "2";
pub const MAX_IMAGES: usize = 4;
pub const MAX_IMAGE_BYTES: u64 = 358_400;
pub const MAX_IMAGE_EDGE: u32 = 4_096;
pub const MAX_IMAGE_PIXELS: u64 = 10_000_000;
const MAX_REQUEST_V2_BYTES: usize = 262_144;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageMediaType {
    #[serde(rename = "image/jpeg")]
    Jpeg,
    #[serde(rename = "image/png")]
    Png,
}

impl ImageMediaType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageRole {
    #[default]
    Screenshot,
    SupportingImage,
}

/// What the server accepts, never looser than what this app allows itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageLimits {
    pub jpeg: bool,
    pub png: bool,
    pub max_count: usize,
    pub max_bytes: u64,
    pub max_edge_pixels: u32,
    pub max_pixels: u64,
}

impl ImageLimits {
    pub const BUILT_IN: Self = Self {
        jpeg: true,
        png: true,
        max_count: MAX_IMAGES,
        max_bytes: MAX_IMAGE_BYTES,
        max_edge_pixels: MAX_IMAGE_EDGE,
        max_pixels: MAX_IMAGE_PIXELS,
    };

    /// The limits in a capabilities answer, or `None` if it doesn't have the
    /// documented shape.
    pub fn from_capabilities(body: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Capabilities {
            schema_version: String,
            images: Images,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Images {
            media_types: Vec<ImageMediaType>,
            max_count: u64,
            max_bytes: u64,
            max_edge_pixels: u64,
            max_pixels: u64,
        }
        let Capabilities {
            schema_version,
            images,
        } = serde_json::from_slice(body).ok()?;
        let counts = [
            images.max_count,
            images.max_bytes,
            images.max_edge_pixels,
            images.max_pixels,
        ];
        if schema_version != SCHEMA_V2 || images.media_types.is_empty() || counts.contains(&0) {
            return None;
        }
        Some(Self {
            jpeg: images.media_types.contains(&ImageMediaType::Jpeg),
            png: images.media_types.contains(&ImageMediaType::Png),
            max_count: images.max_count.min(MAX_IMAGES as u64) as usize,
            max_bytes: images.max_bytes.min(MAX_IMAGE_BYTES),
            max_edge_pixels: images.max_edge_pixels.min(u64::from(MAX_IMAGE_EDGE)) as u32,
            max_pixels: images.max_pixels.min(MAX_IMAGE_PIXELS),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageConsent {
    pub disclosure_version: String,
    pub actioned_at: UtcTimestamp,
    pub report_content: bool,
    pub image_attachments: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageAttachment {
    pub attachment_id: String,
    pub media_type: ImageMediaType,
    pub byte_length: u64,
    pub sha256: String,
    pub role: ImageRole,
}

/// A report with images. It is made from the text-only report that is sent in
/// its place if the server won't take images.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImageSubmission {
    pub schema_version: &'static str,
    pub submission_id: SubmissionId,
    pub kind: SubmissionKind,
    pub route_class: RouteClass,
    pub submitted_at: UtcTimestamp,
    pub app: AppInfo,
    pub platform: Platform,
    pub architecture: Architecture,
    pub consent: ImageConsent,
    pub payload: Payload,
    pub attachments: Vec<ImageAttachment>,
}

impl ImageSubmission {
    pub fn new(
        text: &Submission,
        images: &[PreparedImage],
        now: DateTime<Utc>,
    ) -> Result<Self, ValidationError> {
        text.to_json_bytes(now)?;
        if !matches!(
            text.kind,
            SubmissionKind::BugReport
                | SubmissionKind::FeatureRequest
                | SubmissionKind::SupportRequest
        ) {
            return Err(invalid("$.kind", "only feedback can carry images"));
        }
        if !text.attachments.is_empty() || !text.consent.report_content {
            return Err(invalid(
                "$",
                "the text report must be plain, agreed feedback",
            ));
        }
        if images.is_empty() || images.len() > MAX_IMAGES {
            return Err(invalid("$.attachments", "one to four images are allowed"));
        }
        let attachments = images
            .iter()
            .map(|image| {
                if image.bytes.is_empty() || image.bytes.len() as u64 > MAX_IMAGE_BYTES {
                    return Err(invalid("$.attachments", "image size is out of bounds"));
                }
                Ok(ImageAttachment {
                    attachment_id: format!("att_{}", uuid::Uuid::new_v4().simple()),
                    media_type: image.media_type,
                    byte_length: image.bytes.len() as u64,
                    sha256: sha256_hex(&image.bytes),
                    role: image.role,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            schema_version: SCHEMA_V2,
            submission_id: text.submission_id,
            kind: text.kind,
            route_class: text.route_class,
            submitted_at: text.submitted_at.clone(),
            app: text.app.clone(),
            platform: text.platform,
            architecture: text.architecture,
            consent: ImageConsent {
                disclosure_version: text.consent.disclosure_version.clone(),
                actioned_at: text.consent.actioned_at.clone(),
                report_content: true,
                image_attachments: true,
            },
            payload: text.payload.clone(),
            attachments,
        })
    }

    pub fn to_json_bytes(&self) -> Result<Vec<u8>, ValidationError> {
        let bytes = serde_json::to_vec(self).map_err(|error| invalid("$", &error.to_string()))?;
        if bytes.len() > MAX_REQUEST_V2_BYTES {
            return Err(ValidationError::new(
                ValidationCode::RequestTooLarge,
                "$",
                "the report is too long to send with images",
            ));
        }
        Ok(bytes)
    }
}

/// Lets its holder add images to one report for an hour. Kept in memory only.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct UploadToken(String);

impl UploadToken {
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for UploadToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UploadToken(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadGrant {
    pub token: UploadToken,
    pub expires_at: UtcTimestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageReceipt {
    pub schema_version: String,
    pub receipt_id: String,
    pub submission_id: SubmissionId,
    pub received_at: UtcTimestamp,
    pub canonical_request_sha256: String,
    pub status: crate::contract::ReceiptStatus,
    pub upload: UploadGrant,
}

impl ImageReceipt {
    pub fn from_json(bytes: &[u8]) -> Result<Self, ValidationError> {
        let receipt: Self =
            serde_json::from_slice(bytes).map_err(|error| invalid("$", &error.to_string()))?;
        let id = uuid::Uuid::parse_str(&receipt.receipt_id)
            .map_err(|_| invalid("$.receipt_id", "receipt ID must be a UUID v7"))?;
        let token = receipt.upload.token.expose();
        if receipt.schema_version != SCHEMA_V2
            || id.get_version_num() != 7
            || token.len() != 43
            || !token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            return Err(invalid("$", "receipt does not match contract v2"));
        }
        Ok(receipt)
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn invalid(path: &'static str, message: &str) -> ValidationError {
    ValidationError::new(ValidationCode::ValidationFailed, path, message)
}
