//! Download-on-first-use for model weights, with pinned SHA-256 verification.
//!
//! Same behavioral contract as `rpe-update`'s `download_verified` (stream
//! through a hasher into a `.part` sibling, rename only after the digest
//! matches, delete the partial on any failure) but keyed by a [`ModelSpec`]'s
//! inline pinned digest instead of a release's `SHA256SUMS` asset — a model
//! URL is fixed at compile time, so the digest can be too.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::ModelSpec;

/// Per-user selection models shared by the app and its local agent.
pub fn selection_models_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join(env!("RPE_BRAND_APP_DIR")));
    #[cfg(target_os = "macos")]
    let dir = std::env::var_os("HOME").map(|base| {
        PathBuf::from(base)
            .join("Library/Application Support")
            .join(env!("RPE_BRAND_APP_DIR"))
    });
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let dir = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|base| PathBuf::from(base).join(".local/share")))
        .map(|base| base.join(env!("RPE_BRAND_UNIX_APP_DIR")));
    dir.unwrap_or_else(|| PathBuf::from(".")).join("models")
}

/// Download progress, reported after each chunk is written to disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub downloaded: u64,
    /// Expected total, from [`ModelSpec::bytes`].
    pub total: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("failed to download {name}: {message}")]
    Download { name: String, message: String },
    #[error("checksum mismatch for {name}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        name: String,
        expected: String,
        actual: String,
    },
}

/// The path `spec` occupies under `models_dir` once fetched.
pub fn model_path(spec: &ModelSpec, models_dir: &Path) -> PathBuf {
    models_dir.join(spec.name)
}

/// Whether `spec` is already fetched. Presence is enough: the file was
/// digest-verified before it was renamed to its final name, and a `.part`
/// never occupies that name.
pub fn is_fetched(spec: &ModelSpec, models_dir: &Path) -> bool {
    model_path(spec, models_dir).is_file()
}

/// Chunk size for streaming reads (matches `rpe-update`): frequent enough
/// for a progress bar, large enough to not dominate on syscalls.
const CHUNK_SIZE: usize = 64 * 1024;

/// Download `spec` into `models_dir`, verifying its pinned SHA-256 before the
/// file appears at its final path. `on_progress` fires after each chunk hits
/// disk. On any failure the partial file is removed and the destination is
/// untouched.
pub fn fetch_model(
    agent: &ureq::Agent,
    spec: &ModelSpec,
    models_dir: &Path,
    on_progress: impl FnMut(Progress),
) -> Result<PathBuf, FetchError> {
    fetch_model_cancellable(agent, spec, models_dir, on_progress, || false)
}

pub fn fetch_model_cancellable(
    agent: &ureq::Agent,
    spec: &ModelSpec,
    models_dir: &Path,
    mut on_progress: impl FnMut(Progress),
    mut cancelled: impl FnMut() -> bool,
) -> Result<PathBuf, FetchError> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let part_path = models_dir.join(format!("{}.{}.{nonce}.part", spec.name, std::process::id()));
    let final_path = model_path(spec, models_dir);

    let result = (|| -> Result<(), FetchError> {
        std::fs::create_dir_all(models_dir).map_err(|e| FetchError::Download {
            name: spec.name.to_string(),
            message: format!("failed to create models directory: {e}"),
        })?;
        let response = agent
            .get(spec.url)
            .header("User-Agent", env!("RPE_BRAND_AI_FETCH_USER_AGENT"))
            .call()
            .map_err(|e| FetchError::Download {
                name: spec.name.to_string(),
                message: e.to_string(),
            })?;

        let mut reader = response.into_body().into_reader();
        let mut file = File::create(&part_path).map_err(|e| FetchError::Download {
            name: spec.name.to_string(),
            message: format!("failed to create temp file: {e}"),
        })?;
        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;
        let mut buf = [0u8; CHUNK_SIZE];

        loop {
            if cancelled() {
                return Err(FetchError::Download {
                    name: spec.name.into(),
                    message: "download canceled".into(),
                });
            }
            let n = reader.read(&mut buf).map_err(|e| FetchError::Download {
                name: spec.name.to_string(),
                message: format!("connection interrupted: {e}"),
            })?;
            if n == 0 {
                break;
            }
            let chunk = &buf[..n];
            file.write_all(chunk).map_err(|e| FetchError::Download {
                name: spec.name.to_string(),
                message: format!("failed writing temp file: {e}"),
            })?;
            hasher.update(chunk);
            downloaded += n as u64;
            on_progress(Progress {
                downloaded,
                total: spec.bytes,
            });
        }
        drop(file);

        if cancelled() {
            return Err(FetchError::Download {
                name: spec.name.into(),
                message: "download canceled".into(),
            });
        }

        let actual: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if actual != spec.sha256 {
            return Err(FetchError::ChecksumMismatch {
                name: spec.name.to_string(),
                expected: spec.sha256.to_string(),
                actual,
            });
        }

        std::fs::rename(&part_path, &final_path).map_err(|e| FetchError::Download {
            name: spec.name.to_string(),
            message: format!("failed to finalize download: {e}"),
        })?;
        Ok(())
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&part_path);
    }
    result.map(|()| final_path)
}

/// Revalidate installed bytes before inference; file presence alone is not integrity.
pub fn verify_model(spec: &ModelSpec, dir: &Path) -> Result<PathBuf, FetchError> {
    let path = model_path(spec, dir);
    let mut file = File::open(&path).map_err(|e| FetchError::Download {
        name: spec.name.into(),
        message: e.to_string(),
    })?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; CHUNK_SIZE];
    loop {
        let n = file.read(&mut buffer).map_err(|e| FetchError::Download {
            name: spec.name.into(),
            message: e.to_string(),
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    let actual = format!("{:x}", hasher.finalize());
    if actual != spec.sha256 {
        return Err(FetchError::ChecksumMismatch {
            name: spec.name.into(),
            expected: spec.sha256.into(),
            actual,
        });
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    #[test]
    fn verifying_an_unavailable_subject_model_never_installs_or_replaces_it() {
        let dir = tempfile::tempdir().unwrap();
        let spec = crate::SUBJECT_MODEL;
        let file = model_path(&spec, dir.path());
        assert!(verify_model(&spec, dir.path()).is_err());
        assert!(!file.exists());
        std::fs::write(&file, b"incomplete").unwrap();
        assert!(matches!(
            verify_model(&spec, dir.path()),
            Err(FetchError::ChecksumMismatch { .. })
        ));
        assert_eq!(std::fs::read(file).unwrap(), b"incomplete");
    }

    /// Minimal single-request HTTP server (same pattern as rpe-update's
    /// download tests): discard the request, write a 200 + body, close.
    fn serve_body(body: &'static [u8]) -> String {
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
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(headers.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    fn spec_for(body: &[u8], url: &str, name: &'static str) -> ModelSpec {
        let digest: String = Sha256::digest(body)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        ModelSpec {
            name,
            url: Box::leak(format!("{url}/{name}").into_boxed_str()),
            sha256: Box::leak(digest.into_boxed_str()),
            bytes: body.len() as u64,
            side: 8,
            // Irrelevant to fetching; these tests never run inference.
            mean: [0.0; 3],
            std: [1.0; 3],
        }
    }

    #[test]
    fn fetches_and_verifies_model() {
        let body: &'static [u8] = b"onnx model bytes";
        let url = serve_body(body);
        let dir = tempfile::tempdir().unwrap();
        let spec = spec_for(body, &url, "model.onnx");

        assert!(!is_fetched(&spec, dir.path()));
        let mut calls = Vec::new();
        let path = fetch_model(&ureq::Agent::new_with_defaults(), &spec, dir.path(), |p| {
            calls.push(p)
        })
        .expect("fetch should succeed");

        assert_eq!(path, dir.path().join("model.onnx"));
        assert_eq!(std::fs::read(&path).unwrap(), body);
        assert!(is_fetched(&spec, dir.path()));
        assert_eq!(calls.last().unwrap().downloaded, body.len() as u64);
        assert!(!dir.path().join("model.onnx.part").exists());
    }

    #[test]
    fn checksum_mismatch_cleans_up_and_leaves_nothing() {
        let body: &'static [u8] = b"tampered model bytes";
        let url = serve_body(body);
        let dir = tempfile::tempdir().unwrap();
        let mut spec = spec_for(body, &url, "model.onnx");
        spec.sha256 = "0000000000000000000000000000000000000000000000000000000000000000";

        let err =
            fetch_model(&ureq::Agent::new_with_defaults(), &spec, dir.path(), |_| {}).unwrap_err();
        assert!(matches!(err, FetchError::ChecksumMismatch { .. }));
        assert!(!dir.path().join("model.onnx").exists());
        assert!(!dir.path().join("model.onnx.part").exists());
        assert!(!is_fetched(&spec, dir.path()));
    }

    #[test]
    fn transport_error_is_download_error() {
        let dir = tempfile::tempdir().unwrap();
        let spec = ModelSpec {
            name: "model.onnx",
            url: "http://127.0.0.1:1/model.onnx",
            sha256: "00",
            bytes: 10,
            side: 8,
            mean: [0.0; 3],
            std: [1.0; 3],
        };
        let err =
            fetch_model(&ureq::Agent::new_with_defaults(), &spec, dir.path(), |_| {}).unwrap_err();
        assert!(matches!(err, FetchError::Download { .. }));
    }
    #[test]
    fn cancellation_removes_partial_download_and_preserves_installed_model() {
        let body: &'static [u8] = b"replacement model";
        let url = serve_body(body);
        let dir = tempfile::tempdir().unwrap();
        let spec = spec_for(body, &url, "model.onnx");
        std::fs::write(dir.path().join(spec.name), b"previous").unwrap();
        let cancel = std::cell::Cell::new(false);
        assert!(fetch_model_cancellable(
            &ureq::Agent::new_with_defaults(),
            &spec,
            dir.path(),
            |_| cancel.set(true),
            || cancel.get()
        )
        .is_err());
        assert_eq!(
            std::fs::read(dir.path().join(spec.name)).unwrap(),
            b"previous"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    #[test]
    fn installed_model_is_rechecked_for_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let spec = spec_for(b"verified", "http://unused.invalid", "model.onnx");
        std::fs::write(dir.path().join(spec.name), b"verified").unwrap();
        assert!(verify_model(&spec, dir.path()).is_ok());
        std::fs::write(dir.path().join(spec.name), b"corrupt").unwrap();
        assert!(matches!(
            verify_model(&spec, dir.path()),
            Err(FetchError::ChecksumMismatch { .. })
        ));
    }
}
