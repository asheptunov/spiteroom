//! Download-to-temp-file with SHA-256 verification against a release's
//! `SHA256SUMS` asset.
//!
//! Streams the response body straight through a [`sha2::Sha256`] hasher into
//! a `.part` sibling of the final destination, reporting [`Progress`] as
//! bytes arrive. Only renamed into place once the digest matches; any
//! failure (transport error, interrupted body, or digest mismatch) deletes
//! the partial file before returning, so callers never observe a corrupt or
//! unverified file at the destination path.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::{Result, UpdateError};
use crate::feed::{Release, ReleaseAsset};
use crate::sums::Sums;

/// The name of the checksums asset every release publishes (see
/// `.github/workflows/release.yml`'s `publish` job). [`fetch_sums`] looks the
/// release's asset list up by this exact name.
pub const SUMS_ASSET_NAME: &str = "SHA256SUMS";

/// Fetches and parses a release's `SHA256SUMS` asset, the digest table
/// [`download_verified`] checks a downloaded artifact against.
///
/// The checksums file is small (a couple of lines), so unlike
/// [`download_verified`] it's read fully into memory rather than streamed,
/// and it isn't itself checksum-verified — it *is* the source of truth for
/// verification, and a corrupted one fails loudly at [`Sums::parse`].
///
/// Returns [`UpdateError::Malformed`] if the release has no `SHA256SUMS`
/// asset or the fetched body doesn't parse, and [`UpdateError::DownloadFailed`]
/// for a transport failure.
pub fn fetch_sums(agent: &ureq::Agent, release: &Release) -> Result<Sums> {
    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name == SUMS_ASSET_NAME)
        .ok_or_else(|| {
            UpdateError::Malformed(format!(
                "release {} has no {SUMS_ASSET_NAME} asset to verify downloads against",
                release.tag_name
            ))
        })?;

    let body = agent
        .get(&sums_asset.browser_download_url)
        .header("User-Agent", "raw-photo-editor-update-check")
        .call()
        .map_err(|e| UpdateError::DownloadFailed {
            name: SUMS_ASSET_NAME.to_string(),
            message: e.to_string(),
        })?
        .into_body()
        .read_to_string()
        .map_err(|e| UpdateError::DownloadFailed {
            name: SUMS_ASSET_NAME.to_string(),
            message: format!("failed to read checksums body: {e}"),
        })?;

    Sums::parse(&body)
}

/// Download progress, reported after each chunk is written to disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Bytes written to the temp file so far.
    pub downloaded: u64,
    /// Total expected size, if known (from [`ReleaseAsset::size`]; `0` in a
    /// feed response means "unknown" and is reported as `None` here rather
    /// than a size callers would render as "0 of 0 bytes").
    pub total: Option<u64>,
}

/// Chunk size for streaming reads. Small enough to report progress
/// frequently for a GUI progress bar, large enough to not dominate download
/// time with syscall overhead.
const CHUNK_SIZE: usize = 64 * 1024;

/// Downloads `asset` from `agent`, verifying its SHA-256 digest against
/// `sums` before returning.
///
/// The file is written to `dest_dir/<asset.name>.part` and renamed to
/// `dest_dir/<asset.name>` only after verification succeeds. `on_progress` is
/// invoked after every chunk is written to the temp file (not after every
/// network read), so its cadence tracks disk writes rather than TCP packet
/// boundaries.
///
/// Returns [`UpdateError::Malformed`] if `sums` has no entry for
/// `asset.name`, [`UpdateError::ChecksumMismatch`] if the downloaded bytes
/// don't match the expected digest, or [`UpdateError::DownloadFailed`] for a
/// transport or local I/O failure. In every failure case the partial/mismatched
/// file is deleted before the error is returned.
pub fn download_verified(
    agent: &ureq::Agent,
    asset: &ReleaseAsset,
    sums: &Sums,
    dest_dir: &Path,
    mut on_progress: impl FnMut(Progress),
) -> Result<PathBuf> {
    // Look up the expected digest before touching the network: no point
    // downloading a file we can't verify.
    let expected = sums.expected_digest(&asset.name)?.to_string();

    let part_path = dest_dir.join(format!("{}.part", asset.name));
    let final_path = dest_dir.join(&asset.name);

    let result = (|| -> Result<()> {
        let response = agent
            .get(&asset.browser_download_url)
            .header("User-Agent", "raw-photo-editor-update-check")
            .call()
            .map_err(|e| UpdateError::DownloadFailed {
                name: asset.name.clone(),
                message: e.to_string(),
            })?;

        let total = match asset.size {
            0 => None,
            size => Some(size),
        };

        let mut reader = response.into_body().into_reader();
        let mut file = File::create(&part_path).map_err(|e| UpdateError::DownloadFailed {
            name: asset.name.clone(),
            message: format!("failed to create temp file: {e}"),
        })?;
        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;
        let mut buf = [0u8; CHUNK_SIZE];

        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| UpdateError::DownloadFailed {
                    name: asset.name.clone(),
                    message: format!("connection interrupted: {e}"),
                })?;
            if n == 0 {
                break;
            }
            let chunk = &buf[..n];
            file.write_all(chunk)
                .map_err(|e| UpdateError::DownloadFailed {
                    name: asset.name.clone(),
                    message: format!("failed writing temp file: {e}"),
                })?;
            hasher.update(chunk);
            downloaded += n as u64;
            if let Some(total) = total {
                if downloaded > total {
                    return Err(UpdateError::DownloadFailed {
                        name: asset.name.clone(),
                        message: format!(
                            "response body exceeded the {total}-byte size advertised by the release feed"
                        ),
                    });
                }
            }
            on_progress(Progress { downloaded, total });
        }
        drop(file);

        let actual = hex_digest(hasher.finalize());
        if actual != expected {
            return Err(UpdateError::ChecksumMismatch {
                name: asset.name.clone(),
                expected,
                actual,
            });
        }

        std::fs::rename(&part_path, &final_path).map_err(|e| UpdateError::DownloadFailed {
            name: asset.name.clone(),
            message: format!("failed to finalize download: {e}"),
        })?;

        Ok(())
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&part_path);
    }

    result.map(|()| final_path)
}

fn hex_digest(digest: impl AsRef<[u8]>) -> String {
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    fn asset(name: &str, url: String, size: u64) -> ReleaseAsset {
        ReleaseAsset {
            name: name.to_string(),
            browser_download_url: url,
            size,
        }
    }

    fn release_with_assets(assets: Vec<ReleaseAsset>) -> Release {
        Release {
            tag_name: "v1.2.3".to_string(),
            html_url: "https://example.invalid/releases/tag/v1.2.3".to_string(),
            body: String::new(),
            assets,
        }
    }

    /// A minimal single-request HTTP/1.1 server: reads and discards the
    /// request line/headers, then writes `status_and_headers` followed by
    /// `body` verbatim. Returns the bound `http://127.0.0.1:<port>` base
    /// URL. See [`serve_body`] for the common 200 + Content-Length case.
    fn serve_raw(status_and_headers: &'static str, body: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                {
                    let mut reader = BufReader::new(&stream);
                    let mut line = String::new();
                    loop {
                        line.clear();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        if line == "\r\n" || line == "\n" {
                            break;
                        }
                    }
                }
                use std::io::Write as _;
                let _ = stream.write_all(status_and_headers.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    fn serve_body(body: &'static [u8]) -> String {
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        // Leak so the 'static lifetime required by the thread closure holds;
        // fine in tests, freed at process exit.
        let headers: &'static str = Box::leak(headers.into_boxed_str());
        serve_raw(headers, body)
    }

    #[test]
    fn downloads_and_verifies_matching_asset() {
        let body: &'static [u8] = b"hello world release bytes";
        let expected = hex_digest(Sha256::digest(body));
        let url = serve_body(body);
        let dest = tempfile::tempdir().unwrap();
        let sums = Sums::parse(&format!("{expected}  release.bin")).unwrap();
        let a = asset(
            "release.bin",
            format!("{url}/release.bin"),
            body.len() as u64,
        );

        let mut progress_calls = Vec::new();
        let path = download_verified(
            &ureq::Agent::new_with_defaults(),
            &a,
            &sums,
            dest.path(),
            |p| {
                progress_calls.push(p);
            },
        )
        .expect("download should succeed");

        assert_eq!(path, dest.path().join("release.bin"));
        assert_eq!(std::fs::read(&path).unwrap(), body);
        assert!(!progress_calls.is_empty());
        assert_eq!(progress_calls.last().unwrap().downloaded, body.len() as u64);
        assert_eq!(
            progress_calls.last().unwrap().total,
            Some(body.len() as u64)
        );
        // temp file must not remain alongside the final file
        assert!(!dest.path().join("release.bin.part").exists());
    }

    #[test]
    fn hash_mismatch_deletes_download_and_errors() {
        let body: &'static [u8] = b"actual bytes on the wire";
        let wrong_digest = "0".repeat(64);
        let url = serve_body(body);
        let dest = tempfile::tempdir().unwrap();
        let sums = Sums::parse(&format!("{wrong_digest}  release.bin")).unwrap();
        let a = asset(
            "release.bin",
            format!("{url}/release.bin"),
            body.len() as u64,
        );

        let err = download_verified(
            &ureq::Agent::new_with_defaults(),
            &a,
            &sums,
            dest.path(),
            |_| {},
        )
        .unwrap_err();

        assert!(matches!(err, UpdateError::ChecksumMismatch { .. }));
        assert!(!dest.path().join("release.bin").exists());
        assert!(!dest.path().join("release.bin.part").exists());
    }

    #[test]
    fn missing_sums_entry_errors_before_network_write() {
        let dest = tempfile::tempdir().unwrap();
        let sums = Sums::parse("").unwrap();
        let a = asset(
            "release.bin",
            "http://127.0.0.1:1/release.bin".to_string(),
            10,
        );

        let err = download_verified(
            &ureq::Agent::new_with_defaults(),
            &a,
            &sums,
            dest.path(),
            |_| {},
        )
        .unwrap_err();

        assert!(matches!(err, UpdateError::Malformed(_)));
        assert!(!dest.path().join("release.bin.part").exists());
    }

    #[test]
    fn malformed_sums_file_fails_to_parse() {
        let err = Sums::parse("not-a-valid-sums-line").unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn interrupted_body_shorter_than_content_length_errors_and_cleans_up() {
        // Advertise more bytes than we actually send, then close the
        // connection: ureq should surface this as a read error since the
        // body is truncated relative to Content-Length.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                {
                    let mut reader = BufReader::new(&stream);
                    let mut line = String::new();
                    loop {
                        line.clear();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        if line == "\r\n" || line == "\n" {
                            break;
                        }
                    }
                }
                use std::io::Write as _;
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n",
                );
                let _ = stream.write_all(b"only a few bytes");
                let _ = stream.flush();
                drop(stream);
            }
        });
        let url = format!("http://127.0.0.1:{port}");
        let dest = tempfile::tempdir().unwrap();
        let sums = Sums::parse(&format!("{}  release.bin", "a".repeat(64))).unwrap();
        let a = asset("release.bin", format!("{url}/release.bin"), 1000);

        let err = download_verified(
            &ureq::Agent::new_with_defaults(),
            &a,
            &sums,
            dest.path(),
            |_| {},
        )
        .unwrap_err();

        assert!(matches!(err, UpdateError::DownloadFailed { .. }));
        assert!(!dest.path().join("release.bin").exists());
        assert!(!dest.path().join("release.bin.part").exists());
    }

    #[test]
    fn body_exceeding_advertised_size_errors_and_cleans_up() {
        let body: &'static [u8] = b"this response is way bigger than advertised";
        let url = serve_body(body);
        let dest = tempfile::tempdir().unwrap();
        let sums = Sums::parse(&format!("{}  release.bin", "a".repeat(64))).unwrap();
        // Advertise a size far smaller than the actual body.
        let a = asset("release.bin", format!("{url}/release.bin"), 4);

        let err = download_verified(
            &ureq::Agent::new_with_defaults(),
            &a,
            &sums,
            dest.path(),
            |_| {},
        )
        .unwrap_err();

        assert!(matches!(err, UpdateError::DownloadFailed { .. }));
        assert!(!dest.path().join("release.bin").exists());
        assert!(!dest.path().join("release.bin.part").exists());
    }

    #[test]
    fn zero_size_asset_reports_no_total() {
        let body: &'static [u8] = b"x";
        let expected = hex_digest(Sha256::digest(body));
        let url = serve_body(body);
        let dest = tempfile::tempdir().unwrap();
        let sums = Sums::parse(&format!("{expected}  release.bin")).unwrap();
        let a = asset("release.bin", format!("{url}/release.bin"), 0);

        let mut progress_calls = Vec::new();
        download_verified(
            &ureq::Agent::new_with_defaults(),
            &a,
            &sums,
            dest.path(),
            |p| {
                progress_calls.push(p);
            },
        )
        .unwrap();

        assert!(progress_calls.iter().all(|p| p.total.is_none()));
    }

    #[test]
    fn transport_error_is_download_failed() {
        let dest = tempfile::tempdir().unwrap();
        let sums = Sums::parse(&format!("{}  release.bin", "a".repeat(64))).unwrap();
        // Port 1 should refuse immediately on any platform running the tests.
        let a = asset(
            "release.bin",
            "http://127.0.0.1:1/release.bin".to_string(),
            10,
        );

        let err = download_verified(
            &ureq::Agent::new_with_defaults(),
            &a,
            &sums,
            dest.path(),
            |_| {},
        )
        .unwrap_err();

        assert!(matches!(err, UpdateError::DownloadFailed { .. }));
    }

    #[test]
    fn fetch_sums_downloads_and_parses_checksums() {
        let body: &'static [u8] =
            b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  RawPhotoEditor-1.2.3-x64.msi\n";
        let url = serve_body(body);
        let release = release_with_assets(vec![
            asset(
                "RawPhotoEditor-1.2.3-x64.msi",
                "https://example.invalid/msi".into(),
                10,
            ),
            asset(
                SUMS_ASSET_NAME,
                format!("{url}/{SUMS_ASSET_NAME}"),
                body.len() as u64,
            ),
        ]);

        let sums = fetch_sums(&ureq::Agent::new_with_defaults(), &release).unwrap();
        assert_eq!(
            sums.expected_digest("RawPhotoEditor-1.2.3-x64.msi")
                .unwrap(),
            "a".repeat(64)
        );
    }

    #[test]
    fn fetch_sums_errors_when_release_has_no_sums_asset() {
        let release = release_with_assets(vec![asset(
            "RawPhotoEditor-1.2.3-x64.msi",
            "https://example.invalid/msi".into(),
            10,
        )]);
        let err = fetch_sums(&ureq::Agent::new_with_defaults(), &release).unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn fetch_sums_errors_on_malformed_body() {
        let body: &'static [u8] = b"this is not a checksums file";
        let url = serve_body(body);
        let release = release_with_assets(vec![asset(
            SUMS_ASSET_NAME,
            format!("{url}/{SUMS_ASSET_NAME}"),
            body.len() as u64,
        )]);
        let err = fetch_sums(&ureq::Agent::new_with_defaults(), &release).unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn fetch_sums_maps_transport_error_to_download_failed() {
        let release = release_with_assets(vec![asset(
            SUMS_ASSET_NAME,
            "http://127.0.0.1:1/SHA256SUMS".into(),
            10,
        )]);
        let err = fetch_sums(&ureq::Agent::new_with_defaults(), &release).unwrap_err();
        assert!(matches!(err, UpdateError::DownloadFailed { .. }));
    }
}
