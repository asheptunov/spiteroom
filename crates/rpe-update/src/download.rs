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
        .header("User-Agent", env!("RPE_BRAND_UPDATE_USER_AGENT"))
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
            .header("User-Agent", env!("RPE_BRAND_UPDATE_USER_AGENT"))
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
#[path = "download_tests.rs"]
mod tests;
