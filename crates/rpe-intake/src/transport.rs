use std::net::IpAddr;
use std::time::Duration;

use ureq::http::Uri;

use crate::contract::{ApiError, Receipt, RouteClass};

const HOSTED_ENDPOINT: &str = env!("RPE_BRAND_INTAKE_ENDPOINT");

pub const DEFAULT_ENDPOINT: &str = match option_env!("RPE_INTAKE_ENDPOINT") {
    Some(value) => value,
    None => HOSTED_ENDPOINT,
};

pub fn resolve_endpoint(test_override: Option<&str>) -> String {
    test_override
        .unwrap_or(DEFAULT_ENDPOINT)
        .trim_end_matches('/')
        .to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    Network(String),
    Timeout(String),
    Http {
        status: u16,
        error: Option<ApiError>,
    },
    InvalidResponse(String),
    InsecureEndpoint,
}

pub trait SubmissionTransport {
    fn submit(&self, route: RouteClass, request_body: &[u8]) -> Result<Receipt, TransportError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryClass {
    Retryable,
    Permanent,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RetryClassifier;

impl RetryClassifier {
    pub fn classify(self, error: &TransportError) -> RetryClass {
        match error {
            TransportError::Network(_)
            | TransportError::Timeout(_)
            | TransportError::InvalidResponse(_) => RetryClass::Retryable,
            TransportError::Http { status, .. } if *status == 429 || *status >= 500 => {
                RetryClass::Retryable
            }
            TransportError::Http {
                error: Some(error), ..
            } if error.retryable => RetryClass::Retryable,
            TransportError::Http { .. } | TransportError::InsecureEndpoint => RetryClass::Permanent,
        }
    }
}

#[derive(Debug, Clone)]
pub struct UreqTransport {
    pub(crate) endpoint: String,
    pub(crate) agent: ureq::Agent,
}

impl UreqTransport {
    pub fn production() -> Result<Self, TransportError> {
        Self::new(resolve_endpoint(None), Duration::from_secs(30))
    }

    pub fn new(endpoint: impl Into<String>, timeout: Duration) -> Result<Self, TransportError> {
        let endpoint = endpoint.into().trim_end_matches('/').to_string();
        validate_endpoint(&endpoint)?;
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .build();
        Ok(Self {
            endpoint,
            agent: config.into(),
        })
    }

    fn url(&self, route: RouteClass) -> String {
        format!("{}{}", self.endpoint, route.path())
    }
}

impl SubmissionTransport for UreqTransport {
    fn submit(&self, route: RouteClass, request_body: &[u8]) -> Result<Receipt, TransportError> {
        let response = self
            .agent
            .post(self.url(route))
            .header(
                "User-Agent",
                concat!(
                    env!("RPE_BRAND_INTAKE_USER_AGENT_PREFIX"),
                    "/",
                    env!("CARGO_PKG_VERSION")
                ),
            )
            .header("Content-Type", "application/json")
            .send(request_body)
            .map_err(map_ureq_error)?;
        let status = response.status().as_u16();
        let body = response
            .into_body()
            .read_to_vec()
            .map_err(|error| TransportError::InvalidResponse(error.to_string()))?;
        if (200..300).contains(&status) {
            return parse_success_response(&self.endpoint, &body);
        }
        let error = ApiError::from_json(&body).ok();
        Err(TransportError::Http { status, error })
    }
}

fn parse_success_response(endpoint: &str, body: &[u8]) -> Result<Receipt, TransportError> {
    // Intake #33 corrected hosted receipt generation to UUID v7. Existing durable
    // records retain their original UUID v4, so the official endpoint must accept
    // those opaque IDs long enough for already-queued submissions to reconcile.
    let parsed = if endpoint == HOSTED_ENDPOINT {
        Receipt::from_hosted_json(body)
    } else {
        Receipt::from_json(body)
    };
    parsed.map_err(|error| TransportError::InvalidResponse(error.to_string()))
}

pub(crate) fn map_ureq_error(error: ureq::Error) -> TransportError {
    let message = error.to_string();
    if message.to_ascii_lowercase().contains("timed out")
        || message.to_ascii_lowercase().contains("timeout")
    {
        TransportError::Timeout(message)
    } else {
        TransportError::Network(message)
    }
}

/// HTTPS, or HTTP to this computer, with no user name, query or fragment.
/// Parsed by the same URI type that the HTTP client uses to connect.
fn validate_endpoint(endpoint: &str) -> Result<(), TransportError> {
    let uri: Uri = endpoint
        .parse()
        .map_err(|_| TransportError::InsecureEndpoint)?;
    let authority = uri.authority().ok_or(TransportError::InsecureEndpoint)?;
    if endpoint.contains(['?', '#']) || authority.as_str().contains('@') {
        return Err(TransportError::InsecureEndpoint);
    }
    let host = authority
        .host()
        .trim_start_matches('[')
        .trim_end_matches(']');
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    match uri.scheme_str() {
        Some("https") if !host.is_empty() => Ok(()),
        Some("http") if loopback => Ok(()),
        _ => Err(TransportError::InsecureEndpoint),
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_success_response, validate_endpoint, HOSTED_ENDPOINT};
    use crate::Receipt;

    #[test]
    fn only_https_or_this_computer_is_an_endpoint() {
        for good in [
            "https://example.test",
            "https://example.test/base",
            "http://localhost:8080",
            "http://127.0.0.1:8080",
            "http://[::1]:8080",
        ] {
            assert!(validate_endpoint(good).is_ok(), "{good}");
        }
        for bad in [
            "http://example.test",
            "http://localhost.example.test",
            "http://127.0.0.1@example.test",
            "https://user:secret@example.test",
            "https://example.test?query=1",
            "https://example.test/#fragment",
            "ftp://127.0.0.1",
            "example.test",
            "https://",
            "",
        ] {
            assert!(validate_endpoint(bad).is_err(), "{bad}");
        }
    }

    const LEGACY_RECEIPT: &[u8] = br#"{
        "schema_version":"1",
        "receipt_id":"2b0ee1c6-186b-41fc-82ef-b9ef3731f5e4",
        "submission_id":"123e4567-e89b-42d3-a456-426614174000",
        "received_at":"2026-09-22T22:06:25.014Z",
        "canonical_request_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "status":"duplicate"
    }"#;

    #[test]
    fn official_host_reconciles_legacy_v4_receipts_without_relaxing_contract() {
        assert!(Receipt::from_json(LEGACY_RECEIPT).is_err());
        assert!(parse_success_response(HOSTED_ENDPOINT, LEGACY_RECEIPT).is_ok());
        assert!(parse_success_response("http://127.0.0.1:8080", LEGACY_RECEIPT).is_err());
    }
}
