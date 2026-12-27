//! A stand-in intake server on 127.0.0.1 that follows the v1 and v2 protocol,
//! including what it accepts as an image.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rpe_intake::canonical_request_sha256;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const TOKEN: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
pub const RECEIPT_ID: &str = "01890f4c-7c00-7000-8000-000000000001";

#[derive(Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

/// What to do instead of the normal answer, for the next matching request.
pub enum Fault {
    /// Answer as usual, so that a later fault hits a later request.
    Pass,
    Answer(u16, &'static str, Option<u64>),
    /// Do the work, then hang up without answering.
    LoseResponse,
}

#[derive(Default)]
pub struct State {
    pub images_off: bool,
    pub capabilities: Option<(u16, String)>,
    pub faults: VecDeque<(&'static str, Fault)>,
    pub log: Vec<Request>,
    /// Submission ID to the digest it was accepted with.
    pub reports: HashMap<String, String>,
    pub declared: HashMap<String, Vec<Value>>,
    pub stored: HashMap<String, Vec<u8>>,
}

pub struct Server {
    pub endpoint: String,
    pub state: Arc<Mutex<State>>,
}

impl Server {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                serve(stream.unwrap(), &shared);
            }
        });
        Self { endpoint, state }
    }

    pub fn fault(&self, route: &'static str, fault: Fault) {
        self.state.lock().unwrap().faults.push_back((route, fault));
    }

    /// "METHOD path" of every request so far.
    pub fn calls(&self) -> Vec<String> {
        let state = self.state.lock().unwrap();
        state
            .log
            .iter()
            .map(|r| {
                let path = match r.path.split_once("/attachments/") {
                    Some(_) => "attachment",
                    None => r.path.as_str(),
                };
                format!("{} {path}", r.method)
            })
            .collect()
    }

    pub fn request(&self, index: usize) -> Request {
        self.state.lock().unwrap().log[index].clone()
    }
}

fn serve(mut stream: TcpStream, state: &Mutex<State>) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let Some(request) = read_request(&mut stream) else {
        return;
    };
    let mut state = state.lock().unwrap();
    state.log.push(request.clone());
    let route = format!("{} {}", request.method, request.path);
    let fault = match state.faults.front() {
        Some((prefix, _)) if route.starts_with(prefix) => state.faults.pop_front(),
        _ => None,
    };
    let (status, body, retry_after) = match fault {
        Some((_, Fault::Answer(status, code, retry_after))) => {
            let version = if request.path.starts_with("/v2/") {
                "2"
            } else {
                "1"
            };
            (status, error(version, code, status), retry_after)
        }
        Some((_, Fault::LoseResponse)) => {
            handle(&request, &mut state);
            return;
        }
        Some((_, Fault::Pass)) | None => {
            let (status, body) = handle(&request, &mut state);
            (status, body, None)
        }
    };
    let retry = retry_after.map_or(String::new(), |s| format!("Retry-After: {s}\r\n"));
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{retry}\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
}

fn error(version: &str, code: &str, status: u16) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "schema_version": version,
        "error_id": "01890f4c-7c00-7000-8000-000000000002",
        "submission_id": null,
        "code": code,
        "message": "Synthetic.",
        "retryable": status == 429 || status >= 500,
    }))
    .unwrap()
}

fn handle(request: &Request, state: &mut State) -> (u16, Vec<u8>) {
    let off = state.images_off;
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/v2/capabilities") => match &state.capabilities {
            Some((status, body)) => (*status, body.clone().into_bytes()),
            None if off => (400, error("2", "validation_failed", 400)),
            None => (200, capabilities().to_string().into_bytes()),
        },
        ("POST", "/v1/submissions/general") => accept(request, "1", state),
        ("POST", "/v2/submissions/general") if !off => accept(request, "2", state),
        ("PUT", path) if !off => upload(request, path, state),
        _ => (400, error("2", "validation_failed", 400)),
    }
}

pub fn capabilities() -> Value {
    json!({"schema_version": "2", "images": {
        "media_types": ["image/jpeg", "image/png"], "max_count": 4,
        "max_bytes": 358_400, "max_edge_pixels": 4096, "max_pixels": 10_000_000
    }})
}

fn accept(request: &Request, version: &str, state: &mut State) -> (u16, Vec<u8>) {
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["schema_version"], version);
    let id = body["submission_id"].as_str().unwrap().to_string();
    let digest = canonical_request_sha256(&request.body).unwrap();
    let status = match state.reports.get(&id) {
        Some(existing) if *existing != digest => {
            return (409, error(version, "idempotency_conflict", 409))
        }
        Some(_) => "duplicate",
        None => "accepted",
    };
    state.reports.insert(id.clone(), digest.clone());
    let mut receipt = json!({
        "schema_version": version,
        "receipt_id": RECEIPT_ID,
        "submission_id": id,
        "received_at": "2026-01-02T03:04:06Z",
        "canonical_request_sha256": digest,
        "status": status,
    });
    if version == "2" {
        check_envelope(&body);
        state
            .declared
            .insert(id, body["attachments"].as_array().unwrap().clone());
        receipt["upload"] = json!({"token": TOKEN, "expires_at": "2026-01-02T04:04:06Z"});
    }
    (202, serde_json::to_vec(&receipt).unwrap())
}

/// The v2 submission schema: exact fields, patterns and bounds.
pub fn check_envelope(body: &Value) {
    let keys = |value: &Value| {
        let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys.join(" ")
    };
    assert_eq!(
        keys(body),
        "app architecture attachments consent kind payload platform route_class \
         schema_version submission_id submitted_at"
    );
    assert_eq!(body["schema_version"], "2");
    assert_eq!(body["route_class"], "general");
    let kind = body["kind"].as_str().unwrap();
    assert!(["bug_report", "feature_request", "support_request"].contains(&kind));
    assert_eq!(
        keys(&body["consent"]),
        "actioned_at disclosure_version image_attachments report_content"
    );
    assert_eq!(body["consent"]["report_content"], true);
    assert_eq!(body["consent"]["image_attachments"], true);
    let images = body["attachments"].as_array().unwrap();
    assert!((1..=4).contains(&images.len()));
    let mut ids = std::collections::HashSet::new();
    for image in images {
        assert_eq!(
            keys(image),
            "attachment_id byte_length media_type role sha256"
        );
        let id = image["attachment_id"].as_str().unwrap();
        let rest = id.strip_prefix("att_").unwrap();
        assert!((16..=64).contains(&rest.len()) && ids.insert(id));
        assert!(rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'));
        assert!(["image/jpeg", "image/png"].contains(&image["media_type"].as_str().unwrap()));
        assert!(["screenshot", "supporting_image"].contains(&image["role"].as_str().unwrap()));
        assert!((1..=358_400).contains(&image["byte_length"].as_u64().unwrap()));
        let sha = image["sha256"].as_str().unwrap();
        assert!(sha.len() == 64 && sha.bytes().all(|b| b"0123456789abcdef".contains(&b)));
    }
    assert!(serde_json::to_vec(body).unwrap().len() <= 262_144);
}

fn upload(request: &Request, path: &str, state: &mut State) -> (u16, Vec<u8>) {
    let rest = path.strip_prefix("/v2/submissions/general/").unwrap();
    let (id, attachment) = rest.split_once("/attachments/").unwrap();
    let declared = state.declared.get(id).and_then(|list| {
        list.iter()
            .find(|item| item["attachment_id"] == attachment)
            .cloned()
    });
    let token = request.headers.get("x-spiteroom-upload-token");
    let (Some(declared), Some(TOKEN)) = (declared, token.map(String::as_str)) else {
        return (404, error("2", "attachment_unavailable", 404));
    };
    let sha = format!("{:x}", Sha256::digest(&request.body));
    let media = request.headers["content-type"].as_str();
    assert_eq!(
        request.headers["content-length"],
        request.body.len().to_string()
    );
    assert!(!request.headers.contains_key("transfer-encoding"));
    if declared["sha256"] != sha.as_str() || declared["media_type"] != media {
        return (400, error("2", "attachment_mismatch", 400));
    }
    if plain_image(&request.body).map(|facts| facts.0) != Some(media) {
        return (400, error("2", "image_rejected", 400));
    }
    let again = state
        .stored
        .insert(attachment.to_string(), request.body.clone())
        .is_some();
    let answer = json!({
        "schema_version": "2", "submission_id": id, "attachment_id": attachment,
        "sha256": sha, "status": if again { "duplicate" } else { "stored" },
    });
    (200, serde_json::to_vec(&answer).unwrap())
}

/// Media type, width and height of a plain baseline JPEG or 8-bit PNG with no
/// metadata and nothing after its end.
pub fn plain_image(bytes: &[u8]) -> Option<(&'static str, u32, u32)> {
    let be32 = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let be16 = |at: usize| Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut at = 8;
        let mut size = None;
        loop {
            let length = be32(at)? as usize;
            let kind = bytes.get(at + 4..at + 8)?;
            let end = at + 12 + length;
            match kind {
                b"IHDR" => {
                    let data = bytes.get(at + 8..at + 8 + 13)?;
                    (data[8] == 8 && data[12] == 0).then_some(())?;
                    size = Some((be32(at + 8)?, be32(at + 12)?));
                }
                b"IDAT" | b"PLTE" | b"tRNS" | b"cHRM" | b"gAMA" | b"pHYs" | b"sRGB" => {}
                b"IEND" => {
                    let (w, h) = size?;
                    return (end == bytes.len()).then_some(("image/png", w, h));
                }
                _ => return None,
            }
            at = end;
        }
    }
    (be16(0)? == 0xffd8).then_some(())?;
    let mut at = 2;
    let mut size = None;
    loop {
        let marker = be16(at)?;
        if marker == 0xffd9 {
            let (w, h) = size?;
            return (at + 2 == bytes.len()).then_some(("image/jpeg", w, h));
        }
        let length = be16(at + 2)? as usize;
        match marker {
            0xffe0 => {
                (at == 2 && length == 16 && bytes.get(at + 4..at + 9)? == b"JFIF\0").then_some(())?
            }
            0xffc0 => size = Some((u32::from(be16(at + 7)?), u32::from(be16(at + 5)?))),
            0xffdb | 0xffc4 | 0xffdd | 0xffee | 0xffda => {}
            _ => return None,
        }
        at += 2 + length;
        if marker == 0xffda {
            // Skip the coded data: stuffed zeros and restarts belong to it.
            while bytes.get(at)? != &0xff || matches!(bytes.get(at + 1)?, 0x00 | 0xd0..=0xd7) {
                at += 1;
            }
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut data = Vec::new();
    let mut buffer = [0; 16 * 1024];
    let head_end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        let count = stream.read(&mut buffer).ok()?;
        if count == 0 {
            return None;
        }
        data.extend_from_slice(&buffer[..count]);
    };
    let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let path = first.next()?.to_string();
    let headers: HashMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = data.split_off(head_end);
    while body.len() < length {
        let count = stream.read(&mut buffer).ok()?;
        if count == 0 {
            return None;
        }
        body.extend_from_slice(&buffer[..count]);
    }
    Some(Request {
        method,
        path,
        headers,
        body,
    })
}
