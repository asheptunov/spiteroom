use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rpe_intake::{
    canonical_request_sha256, ReceiptStatus, RetryClass, RetryClassifier, RouteClass, Submission,
    SubmissionTransport, TransportError, UreqTransport, DEFAULT_ENDPOINT,
};
use serde_json::json;

fn now() -> DateTime<Utc> {
    "2026-01-02T03:04:05Z".parse().unwrap()
}

fn request() -> Vec<u8> {
    let fixture = fs::read(format!(
        "{}/contract/fixtures/v1/valid/v1-feature_request-minimal-valid.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    Submission::from_json(&fixture, now())
        .unwrap()
        .to_json_bytes(now())
        .unwrap()
}

fn receipt(body: &[u8], status: &str) -> Vec<u8> {
    let submission = Submission::from_json(body, now()).unwrap();
    serde_json::to_vec(&json!({
        "schema_version": "1",
        "receipt_id": "01890f4c-7c00-7000-8000-000000000001",
        "submission_id": submission.submission_id.to_string(),
        "received_at": "2026-01-02T03:04:06Z",
        "canonical_request_sha256": canonical_request_sha256(body).unwrap(),
        "status": status
    }))
    .unwrap()
}

fn api_error(body: &[u8], code: &str, retryable: bool) -> Vec<u8> {
    let submission = Submission::from_json(body, now()).unwrap();
    serde_json::to_vec(&json!({
        "schema_version": "1",
        "error_id": "01890f4c-7c00-7000-8000-000000000002",
        "submission_id": submission.submission_id.to_string(),
        "code": code,
        "message": "Synthetic safe error.",
        "retryable": retryable
    }))
    .unwrap()
}

struct MockServer {
    endpoint: String,
    request: Arc<Mutex<Vec<u8>>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(status: u16, response_body: Vec<u8>, delay: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let request = Arc::new(Mutex::new(Vec::new()));
        let captured = request.clone();
        let thread = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let bytes = read_request(&mut stream);
            *captured.lock().unwrap() = bytes;
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            let reason = match status {
                200 => "OK",
                400 => "Bad Request",
                429 => "Too Many Requests",
                _ => "Internal Server Error",
            };
            let headers = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response_body.len()
            );
            let _ = stream.write_all(headers.as_bytes());
            let _ = stream.write_all(&response_body);
        });
        Self {
            endpoint,
            request,
            thread: Some(thread),
        }
    }

    fn finish(mut self) -> Vec<u8> {
        self.thread.take().unwrap().join().unwrap();
        self.request.lock().unwrap().clone()
    }
}

fn read_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        let read = stream.read(&mut buffer).unwrap_or(0);
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..read]);
        if let Some(header_end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            let header_end = header_end + 4;
            let headers = String::from_utf8_lossy(&bytes[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|value| value.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            if bytes.len() >= header_end + content_length {
                break;
            }
        }
    }
    bytes
}

#[test]
fn mock_success_posts_exact_body_to_general_route() {
    let body = request();
    let server = MockServer::start(200, receipt(&body, "accepted"), Duration::ZERO);
    let transport = UreqTransport::new(&server.endpoint, Duration::from_secs(2)).unwrap();
    let result = transport.submit(RouteClass::General, &body).unwrap();
    assert_eq!(result.status, ReceiptStatus::Accepted);
    let captured = server.finish();
    let header_end = captured
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap()
        + 4;
    assert!(String::from_utf8_lossy(&captured[..header_end])
        .starts_with("POST /v1/submissions/general HTTP/1.1"));
    assert_eq!(&captured[header_end..], body);
}

#[test]
fn duplicate_receipt_is_a_successful_delivery_boundary() {
    let body = request();
    let server = MockServer::start(200, receipt(&body, "duplicate"), Duration::ZERO);
    let transport = UreqTransport::new(&server.endpoint, Duration::from_secs(2)).unwrap();
    let result = transport.submit(RouteClass::General, &body).unwrap();
    assert_eq!(result.status, ReceiptStatus::Duplicate);
    server.finish();
}

#[test]
fn timeout_is_retryable() {
    let body = request();
    let server = MockServer::start(200, receipt(&body, "accepted"), Duration::from_millis(150));
    let transport = UreqTransport::new(&server.endpoint, Duration::from_millis(30)).unwrap();
    let error = transport.submit(RouteClass::General, &body).unwrap_err();
    assert!(matches!(
        error,
        TransportError::Timeout(_) | TransportError::Network(_)
    ));
    assert_eq!(RetryClassifier.classify(&error), RetryClass::Retryable);
    // Not `finish`: on a busy computer the client can give up before it
    // connects, and then the server waits for a connection forever.
    drop(server);
}

#[test]
fn four_hundred_contract_error_is_permanent() {
    let body = request();
    let server = MockServer::start(
        400,
        api_error(&body, "validation_failed", false),
        Duration::ZERO,
    );
    let transport = UreqTransport::new(&server.endpoint, Duration::from_secs(2)).unwrap();
    let error = transport.submit(RouteClass::General, &body).unwrap_err();
    assert!(matches!(
        error,
        TransportError::Http {
            status: 400,
            error: Some(_)
        }
    ));
    assert_eq!(RetryClassifier.classify(&error), RetryClass::Permanent);
    server.finish();
}

#[test]
fn rate_limit_and_server_failures_are_retryable_even_without_json() {
    for status in [429, 500, 503] {
        let body = request();
        let server = MockServer::start(status, Vec::new(), Duration::ZERO);
        let transport = UreqTransport::new(&server.endpoint, Duration::from_secs(2)).unwrap();
        let error = transport.submit(RouteClass::General, &body).unwrap_err();
        assert_eq!(RetryClassifier.classify(&error), RetryClass::Retryable);
        server.finish();
    }
}

#[test]
fn endpoint_validation_parses_authority_and_scheme_structurally() {
    for rejected in [
        "http://example.com",
        "http://localhost:80@evil.example",
        "http://evil@localhost:80",
        "http://localhost.evil:80",
        "http://127.0.0.1.example:80",
        "ftp://localhost:21",
        "https://",
        "https://example.com?route=evil",
        "https://example.com#fragment",
    ] {
        assert!(
            matches!(
                UreqTransport::new(rejected, Duration::from_secs(1)),
                Err(TransportError::InsecureEndpoint)
            ),
            "expected endpoint to be rejected: {rejected}"
        );
    }

    for accepted in [
        "http://127.0.0.1:8080",
        "http://127.255.255.254:8080",
        "http://[::1]:8080",
        "http://LOCALHOST:8080/",
        "https://spiteroom-intake.shepta.dev",
    ] {
        assert!(
            UreqTransport::new(accepted, Duration::from_secs(1)).is_ok(),
            "expected endpoint to be accepted: {accepted}"
        );
    }
}

#[test]
fn production_default_is_the_hosted_intake_endpoint() {
    assert_eq!(DEFAULT_ENDPOINT, env!("RPE_BRAND_INTAKE_ENDPOINT"));
    assert!(UreqTransport::production().is_ok());
}

#[test]
fn diagnostics_media_type_serializes_and_deserializes_from_brand() {
    let media = rpe_intake::MediaType::SpiteRoomDiagnosticsZip;
    let expected = env!("RPE_BRAND_INTAKE_DIAGNOSTICS_MEDIA_TYPE");
    assert_eq!(media.as_str(), expected);
    let encoded = serde_json::to_string(&media).unwrap();
    assert_eq!(encoded, format!("{expected:?}"));
    let decoded: rpe_intake::MediaType = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, media);
}
