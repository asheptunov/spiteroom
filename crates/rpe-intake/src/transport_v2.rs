//! The v2 requests: what the server accepts, a report with images, one image.

use std::time::Duration;

use serde::Deserialize;

use crate::contract::SubmissionId;
use crate::contract_v2::{sha256_hex, ImageLimits, ImageMediaType, ImageReceipt, UploadToken};
use crate::transport::{map_ureq_error, SubmissionTransport, TransportError, UreqTransport};

const USER_AGENT: &str = concat!(
    env!("RPE_BRAND_INTAKE_USER_AGENT_PREFIX"),
    "/",
    env!("CARGO_PKG_VERSION")
);
const MAX_RESPONSE_BYTES: u64 = 64 * 1024;

/// A v2 request that did not succeed, and whether to try it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRequestError {
    /// Boxed to keep this small enough to return.
    pub error: Box<TransportError>,
    pub retryable: bool,
    pub retry_after: Option<Duration>,
}

impl ImageRequestError {
    /// The HTTP status, when the server answered with a refusal.
    pub fn status(&self) -> Option<u16> {
        match *self.error {
            TransportError::Http { status, .. } => Some(status),
            _ => None,
        }
    }

    fn unanswered(error: TransportError) -> Self {
        Self {
            error: Box::new(error),
            retryable: true,
            retry_after: None,
        }
    }
}

pub trait ImageTransport: SubmissionTransport {
    /// `None` means text only, whatever the reason.
    fn image_limits(&self) -> Option<ImageLimits>;

    fn submit_images(&self, request_body: &[u8]) -> Result<ImageReceipt, ImageRequestError>;

    fn upload_image(
        &self,
        submission_id: SubmissionId,
        attachment_id: &str,
        token: &UploadToken,
        media_type: ImageMediaType,
        bytes: &[u8],
    ) -> Result<(), ImageRequestError>;
}

struct Answer {
    status: u16,
    retry_after: Option<Duration>,
    body: Vec<u8>,
}

impl Answer {
    fn read(
        response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<Self, ImageRequestError> {
        let response =
            response.map_err(|error| ImageRequestError::unanswered(map_ureq_error(error)))?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse().ok())
            .map(Duration::from_secs);
        let body = response
            .into_body()
            .with_config()
            .limit(MAX_RESPONSE_BYTES)
            .read_to_vec();
        let body = match body {
            Ok(body) => body,
            Err(_) if status >= 300 => Vec::new(),
            Err(error) => return Err(invalid_response(error.to_string())),
        };
        Ok(Self {
            status,
            retry_after,
            body,
        })
    }

    /// The server's own word on retrying, or else the status.
    fn success(self) -> Result<Vec<u8>, ImageRequestError> {
        if (200..300).contains(&self.status) {
            return Ok(self.body);
        }
        #[derive(Deserialize)]
        struct Refusal {
            retryable: bool,
        }
        let retryable = serde_json::from_slice::<Refusal>(&self.body)
            .map(|refusal| refusal.retryable)
            .unwrap_or(false)
            || self.status == 429
            || self.status >= 500;
        Err(ImageRequestError {
            error: Box::new(TransportError::Http {
                status: self.status,
                error: None,
            }),
            retryable,
            retry_after: self.retry_after,
        })
    }
}

impl ImageTransport for UreqTransport {
    fn image_limits(&self) -> Option<ImageLimits> {
        let response = self
            .agent
            .get(format!("{}/v2/capabilities", self.endpoint))
            .header("User-Agent", USER_AGENT)
            .config()
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .call();
        let answer = Answer::read(response).ok()?;
        (answer.status == 200)
            .then(|| ImageLimits::from_capabilities(&answer.body))
            .flatten()
    }

    fn submit_images(&self, request_body: &[u8]) -> Result<ImageReceipt, ImageRequestError> {
        let response = self
            .agent
            .post(format!("{}/v2/submissions/general", self.endpoint))
            .header("User-Agent", USER_AGENT)
            .header("Content-Type", "application/json")
            .config()
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .send(request_body);
        let body = Answer::read(response)?.success()?;
        ImageReceipt::from_json(&body).map_err(|error| invalid_response(error.to_string()))
    }

    fn upload_image(
        &self,
        submission_id: SubmissionId,
        attachment_id: &str,
        token: &UploadToken,
        media_type: ImageMediaType,
        bytes: &[u8],
    ) -> Result<(), ImageRequestError> {
        let response = self
            .agent
            .put(format!(
                "{}/v2/submissions/general/{submission_id}/attachments/{attachment_id}",
                self.endpoint
            ))
            .header("User-Agent", USER_AGENT)
            .header("Content-Type", media_type.as_str())
            .header("Content-Length", bytes.len().to_string())
            .header(env!("RPE_BRAND_INTAKE_UPLOAD_HEADER"), token.expose())
            .config()
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .send(bytes);
        let body = Answer::read(response)?.success()?;

        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Stored {
            schema_version: String,
            submission_id: SubmissionId,
            attachment_id: String,
            sha256: String,
            status: String,
        }
        match serde_json::from_slice::<Stored>(&body) {
            Ok(stored)
                if stored.schema_version == "2"
                    && stored.submission_id == submission_id
                    && stored.attachment_id == attachment_id
                    && stored.sha256 == sha256_hex(bytes)
                    && matches!(stored.status.as_str(), "stored" | "duplicate") =>
            {
                Ok(())
            }
            _ => Err(invalid_response("upload was not acknowledged".into())),
        }
    }
}

fn invalid_response(message: String) -> ImageRequestError {
    ImageRequestError::unanswered(TransportError::InvalidResponse(message))
}
