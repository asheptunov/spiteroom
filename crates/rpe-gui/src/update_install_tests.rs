use super::*;
use rpe_update::SUMS_ASSET_NAME;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

/// A tiny two-file HTTP server (the MSI and its SHA256SUMS) that answers
/// any number of requests by exact `/name` path. Enough to drive
/// `install_asset` end-to-end without GitHub. Returns the base URL.
fn serve_files(files: Vec<(String, Vec<u8>)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                continue;
            }
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let name = request_line
                .split_whitespace()
                .nth(1)
                .unwrap_or("/")
                .trim_start_matches('/')
                .to_string();
            match files.iter().find(|(n, _)| *n == name) {
                Some((_, body)) => {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(body);
                }
                None => {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n"
                    );
                }
            }
            let _ = stream.flush();
        }
    });
    format!("http://127.0.0.1:{port}")
}

fn hex(digest: impl AsRef<[u8]>) -> String {
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn release(base_url: &str, msi_name: &str, msi_size: u64) -> Release {
    Release {
        tag_name: "v9.9.9".into(),
        html_url: "https://example.invalid/tag/v9.9.9".into(),
        body: String::new(),
        assets: vec![
            ReleaseAsset {
                name: msi_name.into(),
                browser_download_url: format!("{base_url}/{msi_name}"),
                size: msi_size,
            },
            ReleaseAsset {
                name: SUMS_ASSET_NAME.into(),
                browser_download_url: format!("{base_url}/{SUMS_ASSET_NAME}"),
                size: 0,
            },
        ],
    }
}

#[test]
fn install_supported_matches_current_platform() {
    assert_eq!(
        install_supported(),
        cfg!(windows) || cfg!(target_os = "macos")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn install_is_supported_on_macos() {
    // #184 turns the one-click install button on for macOS (DMG bundle
    // swap). Lock that: on this host the Updates tab must offer it, not
    // fall back to the disabled release-page-only path.
    assert!(install_supported());
}

#[test]
fn install_asset_downloads_and_verifies() {
    let msi_bytes = b"pretend this is an MSI".to_vec();
    let msi_name = "RawPhotoEditor-9.9.9-x64.msi";
    let digest = hex(Sha256::digest(&msi_bytes));
    let sums_body = format!("{digest}  {msi_name}\n").into_bytes();
    let base = serve_files(vec![
        (msi_name.to_string(), msi_bytes.clone()),
        (SUMS_ASSET_NAME.to_string(), sums_body),
    ]);
    let rel = release(&base, msi_name, msi_bytes.len() as u64);
    let asset = rel.assets[0].clone();
    let dest = tempfile::tempdir().unwrap();
    let feed = GitHubReleaseFeed::new(base, "asheptunov", "raw-photo-editor");
    let progress = Arc::new(Mutex::new(None));

    let outcome = install_asset(
        &feed,
        &rel,
        &asset,
        dest.path(),
        &progress,
        &Context::default(),
    );
    match outcome {
        InstallOutcome::Verified(path) => {
            assert_eq!(std::fs::read(&path).unwrap(), msi_bytes);
            assert!(progress.lock().unwrap().is_some());
        }
        InstallOutcome::Failed(e) => panic!("expected Verified, got Failed: {e}"),
    }
}

#[test]
fn install_asset_fails_on_checksum_mismatch() {
    let msi_bytes = b"the real bytes".to_vec();
    let msi_name = "RawPhotoEditor-9.9.9-x64.msi";
    let wrong_digest = "0".repeat(64);
    let sums_body = format!("{wrong_digest}  {msi_name}\n").into_bytes();
    let base = serve_files(vec![
        (msi_name.to_string(), msi_bytes.clone()),
        (SUMS_ASSET_NAME.to_string(), sums_body),
    ]);
    let rel = release(&base, msi_name, msi_bytes.len() as u64);
    let asset = rel.assets[0].clone();
    let dest = tempfile::tempdir().unwrap();
    let feed = GitHubReleaseFeed::new(base, "asheptunov", "raw-photo-editor");

    let outcome = install_asset(
        &feed,
        &rel,
        &asset,
        dest.path(),
        &Arc::new(Mutex::new(None)),
        &Context::default(),
    );
    assert!(matches!(outcome, InstallOutcome::Failed(_)));
    // A failed verify must leave nothing behind at the destination.
    assert!(!dest.path().join(msi_name).exists());
}

#[test]
fn install_asset_fails_when_release_has_no_sums() {
    let base = serve_files(vec![]);
    let mut rel = release(&base, "x.msi", 1);
    rel.assets.retain(|a| a.name != SUMS_ASSET_NAME);
    let asset = rel.assets[0].clone();
    let dest = tempfile::tempdir().unwrap();
    let feed = GitHubReleaseFeed::new(base, "asheptunov", "raw-photo-editor");

    let outcome = install_asset(
        &feed,
        &rel,
        &asset,
        dest.path(),
        &Arc::new(Mutex::new(None)),
        &Context::default(),
    );
    assert!(matches!(outcome, InstallOutcome::Failed(_)));
}

#[test]
fn run_install_fails_when_no_platform_asset() {
    // A release with only a non-matching asset (and no SHA256SUMS) can't
    // pick an installer for the current platform.
    let rel = Release {
        tag_name: "v9.9.9".into(),
        html_url: "https://example.invalid".into(),
        body: String::new(),
        assets: vec![ReleaseAsset {
            name: "notes.txt".into(),
            browser_download_url: "https://example.invalid/notes.txt".into(),
            size: 1,
        }],
    };
    let dest = tempfile::tempdir().unwrap();
    let feed = GitHubReleaseFeed::new("http://127.0.0.1:9", "asheptunov", "raw-photo-editor");
    let outcome = run_install(
        &feed,
        &rel,
        dest.path(),
        &Arc::new(Mutex::new(None)),
        &Context::default(),
    );
    // Off a platform we ship an asset for, `Platform::current()` may be
    // None; either way this can't produce a Verified outcome.
    assert!(matches!(outcome, InstallOutcome::Failed(_)));
}

#[test]
fn poll_is_none_when_idle() {
    let mut installer = UpdateInstaller::default();
    assert!(!installer.is_busy());
    assert!(installer.poll().is_none());
}

#[test]
fn a_dropped_worker_surfaces_as_a_failure() {
    let (tx, rx) = mpsc::channel();
    let mut installer = UpdateInstaller {
        in_flight: Some(rx),
        progress: Arc::new(Mutex::new(None)),
    };
    drop(tx);
    assert!(matches!(installer.poll(), Some(InstallOutcome::Failed(_))));
    assert!(!installer.is_busy());
}
