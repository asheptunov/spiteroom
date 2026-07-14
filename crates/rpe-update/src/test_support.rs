//! Shared support for tests that exercise [`crate::ReleaseFeed`]/[`Release`]
//! consumers — **not part of the crate's public API** (`#[doc(hidden)]`).
//! Lives in the library (not a test module) so this crate's own tests and
//! downstream crates (e.g. `rpe-gui`'s manual-check UI tests, #180) share one
//! minimal local HTTP server and one canned [`Release`] builder instead of
//! each re-implementing them.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

use crate::feed::{Release, ReleaseAsset};

/// Starts a background thread that accepts exactly one connection, drains
/// the request, then writes `response` verbatim (a full HTTP/1.1 response
/// including status line and headers) before closing. Returns the base URL
/// (`http://127.0.0.1:PORT`) to point a [`crate::GitHubReleaseFeed`] — or
/// `RPE_UPDATE_FEED_BASE_URL` — at. `response` must outlive the spawned
/// thread; callers typically pass a `'static` literal or a leaked owned
/// string (see [`http_ok_json`]'s callers).
pub fn serve_once(response: &'static str) -> String {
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

/// Wraps `body` (a JSON string) in a minimal `200 OK` HTTP/1.1 response.
pub fn http_ok_json(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

/// A canned [`Release`] with `tag`, a matching GitHub release-page URL, fixed
/// notes, and one Windows `.msi` asset — enough for tests that classify or
/// display a release without caring about its exact contents.
pub fn sample_release(tag: &str) -> Release {
    Release {
        tag_name: tag.to_string(),
        html_url: format!("https://github.com/asheptunov/raw-photo-editor/releases/tag/{tag}"),
        body: "release notes".into(),
        assets: vec![ReleaseAsset {
            name: "RawPhotoEditor-x64.msi".into(),
            browser_download_url: "https://example.invalid/asset.msi".into(),
            size: 1,
        }],
    }
}
