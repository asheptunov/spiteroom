//! End-to-end tests of [`rpe_update::GitHubReleaseFeed`] against a minimal
//! local HTTP server — never live network. The server is a raw
//! `std::net::TcpListener` loop (no extra HTTP-server dependency): it reads
//! one request, writes a fixed response, and closes. That's enough to drive
//! `ureq`'s client through each error path this crate maps.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

use rpe_update::{Channel, GitHubReleaseFeed, ReleaseFeed, UpdateError};

/// Starts a background thread that accepts exactly one connection, drains
/// the request, then writes `response` verbatim (a full HTTP/1.1 response
/// including status line and headers) before closing. Returns the base URL
/// (`http://127.0.0.1:PORT`) to point a `GitHubReleaseFeed` at.
fn serve_once(response: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            handle_one(stream, response);
        }
    });
    format!("http://{addr}")
}

fn handle_one(mut stream: TcpStream, response: &str) {
    // Drain the request so the client isn't left waiting on a half-closed
    // write; we don't need to parse it since each test only ever binds one
    // canned response to one request.
    let mut buf = [0u8; 4096];
    let _ = stream.read(&mut buf);
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn http_ok_json(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

const RELEASE_BODY: &str = r#"{"tag_name":"v3.1.4","draft":false,"prerelease":false,"assets":[{"name":"RawPhotoEditor-3.1.4-x64.msi","browser_download_url":"https://example.invalid/a.msi","size":123},{"name":"RawPhotoEditor-3.1.4.dmg","browser_download_url":"https://example.invalid/a.dmg","size":456}]}"#;

#[test]
fn fetches_and_parses_a_real_response_over_http() {
    let body = http_ok_json(RELEASE_BODY);
    let base_url = serve_once(Box::leak(body.into_boxed_str()));
    let feed = GitHubReleaseFeed::new(base_url, "asheptunov", "raw-photo-editor");

    let release = feed
        .latest(Channel::Stable)
        .expect("should parse a valid release");
    assert_eq!(release.tag_name, "v3.1.4");
    assert_eq!(release.assets.len(), 2);
}

#[test]
fn maps_403_response_to_rate_limited() {
    let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let base_url = serve_once(response);
    let feed = GitHubReleaseFeed::new(base_url, "asheptunov", "raw-photo-editor");

    let err = feed.latest(Channel::Stable).unwrap_err();
    assert!(matches!(err, UpdateError::RateLimited), "got {err:?}");
}

#[test]
fn maps_500_response_to_http_error() {
    let response =
        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let base_url = serve_once(response);
    let feed = GitHubReleaseFeed::new(base_url, "asheptunov", "raw-photo-editor");

    let err = feed.latest(Channel::Stable).unwrap_err();
    match err {
        UpdateError::Http { status, .. } => assert_eq!(status, 500),
        other => panic!("expected Http status error, got {other:?}"),
    }
}

#[test]
fn maps_malformed_body_to_malformed_error() {
    let body = http_ok_json("{ this is not valid json");
    let base_url = serve_once(Box::leak(body.into_boxed_str()));
    let feed = GitHubReleaseFeed::new(base_url, "asheptunov", "raw-photo-editor");

    let err = feed.latest(Channel::Stable).unwrap_err();
    assert!(matches!(err, UpdateError::Malformed(_)), "got {err:?}");
}

#[test]
fn unreachable_server_maps_to_offline() {
    // Port 0 is never a valid connect target; ureq should fail at the
    // transport layer before any HTTP status line exists.
    let feed = GitHubReleaseFeed::new("http://127.0.0.1:0", "asheptunov", "raw-photo-editor");

    let err = feed.latest(Channel::Stable).unwrap_err();
    assert!(matches!(err, UpdateError::Offline(_)), "got {err:?}");
}

#[test]
fn nightly_channel_is_rejected_without_a_network_call() {
    // No server started at all: if this reached the network it would hang
    // or error differently than Malformed.
    let feed = GitHubReleaseFeed::new("http://127.0.0.1:0", "asheptunov", "raw-photo-editor");

    let err = feed.latest(Channel::Nightly).unwrap_err();
    assert!(matches!(err, UpdateError::Malformed(_)), "got {err:?}");
}
