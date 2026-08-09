use std::time::Duration;

use thiserror::Error;
use url::{Host, Url};

use crate::contract::{ApiError, Receipt, RouteClass};

pub const DEFAULT_ENDPOINT: &str = match option_env!("RPE_INTAKE_ENDPOINT") {
    Some(value) => value,
    None => "https://intake.spiteroom.app",
};

pub fn resolve_endpoint(test_override: Option<&str>) -> String {
    test_override
        .unwrap_or(DEFAULT_ENDPOINT)
        .trim_end_matches('/')
        .to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TransportError {
    #[error("network request failed: {0}")]
    Network(String),
    #[error("request timed out: {0}")]
    Timeout(String),
    #[error("server returned HTTP {status}")]
    Http {
        status: u16,
        error: Option<ApiError>,
    },
    #[error("server response was invalid: {0}")]
    InvalidResponse(String),
    #[error("endpoint must use HTTPS (HTTP is allowed only for a loopback test server)")]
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
    endpoint: String,
    agent: ureq::Agent,
}

impl UreqTransport {
    pub fn production() -> Result<Self, TransportError> {
        Self::new(resolve_endpoint(None), Duration::from_secs(30))
    }

    pub fn new(endpoint: impl Into<String>, timeout: Duration) -> Result<Self, TransportError> {
        let endpoint = endpoint.into().trim_end_matches('/').to_string();
        let parsed = Url::parse(&endpoint).map_err(|_| TransportError::InsecureEndpoint)?;
        validate_endpoint(&parsed)?;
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
                concat!("raw-photo-editor-intake/", env!("CARGO_PKG_VERSION")),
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
            return Receipt::from_json(&body)
                .map_err(|error| TransportError::InvalidResponse(error.to_string()));
        }
        let error = ApiError::from_json(&body).ok();
        Err(TransportError::Http { status, error })
    }
}

fn map_ureq_error(error: ureq::Error) -> TransportError {
    let message = error.to_string();
    if message.to_ascii_lowercase().contains("timed out")
        || message.to_ascii_lowercase().contains("timeout")
    {
        TransportError::Timeout(message)
    } else {
        TransportError::Network(message)
    }
}

fn validate_endpoint(endpoint: &Url) -> Result<(), TransportError> {
    if !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err(TransportError::InsecureEndpoint);
    }

    let host = endpoint.host().ok_or(TransportError::InsecureEndpoint)?;
    let allowed = match endpoint.scheme() {
        "https" => true,
        "http" => match host {
            Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
            Host::Ipv4(address) => address.is_loopback(),
            Host::Ipv6(address) => address.is_loopback(),
        },
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(TransportError::InsecureEndpoint)
    }
}
