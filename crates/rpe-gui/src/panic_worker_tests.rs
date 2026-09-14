//! Loopback integration coverage for panic recovery delivery.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use rpe_intake::{
    canonical_request_sha256, write_panic_capture, AppInfo, Architecture, Consent, PanicCapture,
    PanicRecoveryPolicy, PanicRecoveryStore, PanicReport, Payload, Platform, Submission,
    SubmissionId, UtcTimestamp,
};

use crate::panic_worker::{Command, Event, PanicWorker, WorkerConfig};

#[test]
fn reviewed_panic_reaches_loopback_and_is_acknowledged_after_receipt() {
    let temp = tempfile::tempdir().unwrap();
    let store = PanicRecoveryStore::new(temp.path(), PanicRecoveryPolicy::default());
    let capture = PanicCapture::new(
        Utc::now(),
        AppInfo {
            version: "0.2.0".into(),
            build_sha: "0123456789abcdef0123456789abcdef01234567".into(),
        },
        Platform::Windows,
        Architecture::X86_64,
        "controlled panic",
        "crates/rpe-gui/src/lib.rs:123",
        "local backtrace",
    );
    let source_path = write_panic_capture(store.logs_dir(), &capture).unwrap();
    let source_file = source_path
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let (endpoint, received) = receipt_server();
    let worker = PanicWorker::spawn(
        WorkerConfig {
            data_dir: temp.path().to_path_buf(),
            endpoint_override: Some(endpoint),
        },
        egui::Context::default(),
    );

    wait_for(
        &worker,
        |event| matches!(event, Event::Snapshot { pending, .. } if pending.len() == 1),
    );
    let now = Utc::now();
    let submission = Submission::new(
        SubmissionId::new(),
        UtcTimestamp::from_datetime(now),
        capture.app.clone(),
        capture.platform,
        capture.architecture,
        Consent {
            disclosure_version: "1".into(),
            actioned_at: UtcTimestamp::from_datetime(now),
            report_content: true,
            diagnostic_attachment: false,
        },
        Payload::PanicReport(PanicReport {
            summary: "RawPhotoEditor panic".into(),
            panic_message: "controlled panic".into(),
            backtrace_attached: false,
        }),
        Vec::new(),
    );
    worker
        .send(Command::Send {
            source_file: source_file.clone(),
            submission: Box::new(submission.clone()),
        })
        .unwrap();

    wait_for(&worker, |event| matches!(event, Event::Delivered));
    let body = received.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(
        Submission::from_json(&body, Utc::now()).unwrap(),
        submission
    );
    let recovered = store.recover(Utc::now()).unwrap();
    assert!(recovered.pending.is_empty());
    assert!(recovered.queued.is_empty());
    assert!(store
        .logs_dir()
        .join(source_file)
        .with_extension("sent")
        .exists());
}

fn wait_for(worker: &PanicWorker, accept: impl Fn(&Event) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(event) = worker.poll() {
            if accept(&event) {
                return;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("panic worker did not produce the expected event");
}

fn receipt_server() -> (String, std::sync::mpsc::Receiver<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let body = read_http_body(&mut stream);
        let submission: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let receipt = serde_json::json!({
            "schema_version": "1",
            "receipt_id": "018f1f6e-7b3c-7a10-8c2d-123456789abc",
            "submission_id": submission["submission_id"],
            "received_at": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "canonical_request_sha256": canonical_request_sha256(&body).unwrap(),
            "status": "accepted"
        });
        let encoded = serde_json::to_vec(&receipt).unwrap();
        write!(
            stream,
            "HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            encoded.len()
        )
        .unwrap();
        stream.write_all(&encoded).unwrap();
        tx.send(body).unwrap();
    });
    (format!("http://{address}"), rx)
}

fn read_http_body(stream: &mut std::net::TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        let read = stream.read(&mut buffer).unwrap();
        request.extend_from_slice(&buffer[..read]);
        let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let header_end = header_end + 4;
        let headers = String::from_utf8_lossy(&request[..header_end]);
        let length = headers
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length: ")
                    .map(str::to_owned)
            })
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap();
        if request.len() >= header_end + length {
            return request[header_end..header_end + length].to_vec();
        }
    }
}
