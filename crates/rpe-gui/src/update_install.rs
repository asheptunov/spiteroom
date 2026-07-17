//! Off-thread one-click update install (issue #183): downloads the platform
//! installer artifact for an update-available [`Release`], verifies it against
//! the release's `SHA256SUMS`, and reports the verified path back to the UI so
//! the app can hand off to the OS installer and exit.
//!
//! Same one-shot, thread + `mpsc` shape as [`crate::update_check::UpdateChecker`]:
//! at most one in-flight job, a worker that streams [`InstallProgress`] and
//! sends exactly one terminal [`InstallOutcome`], and a `poll` the frame loop
//! drains. No async runtime — the repo's universal background-work pattern.
//!
//! The download/verify and command-construction logic is headless
//! [`rpe_update`] domain code ([`fetch_sums`], [`download_verified`],
//! [`InstallCommand`]); this module is only the thread plumbing plus the small
//! amount of GUI state (progress text, the terminal outcome) the Updates tab
//! renders. The actual installer spawn + app exit is driven by the app
//! (`RpeApp::pump_update_install`) once the artifact is verified, so this
//! module never touches process lifetime itself.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;

use egui::Context;
use rpe_update::{
    download_verified, fetch_sums, select_asset, GitHubReleaseFeed, Platform, Progress, Release,
    ReleaseAsset,
};

/// Whether one-click install is implemented for the platform this build runs
/// on: Windows (#183) and macOS (#184). The Updates tab disables the "Install
/// update" button (with a reason) when this is `false`, leaving the
/// release-page link as the manual path.
pub fn install_supported() -> bool {
    // Reuse the crate's platform table rather than a fresh `cfg!` so this
    // tracks whatever the installer hand-off actually supports.
    matches!(
        Platform::current(),
        Some(Platform::WindowsX64 | Platform::MacOs)
    )
}

/// The terminal result of an install download+verify, surfaced once via
/// [`UpdateInstaller::poll`].
pub enum InstallOutcome {
    /// The artifact downloaded and verified; the app should hand off to the
    /// installer at this path and exit.
    Verified(PathBuf),
    /// The install couldn't be prepared (no matching asset, download,
    /// verification, or checksums failure). The current install is untouched.
    Failed(String),
}

/// Drives an in-flight background install-download off the UI thread.
#[derive(Default)]
pub struct UpdateInstaller {
    in_flight: Option<Receiver<InstallOutcome>>,
    /// Latest progress, shared with the worker. `Arc<Mutex<..>>` (not another
    /// channel) so the UI reads the *current* value each frame rather than
    /// draining a backlog of every chunk.
    progress: Arc<Mutex<Option<Progress>>>,
}

impl UpdateInstaller {
    /// Whether an install download is currently running.
    pub fn is_busy(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Spawns a worker that fetches `release`'s checksums, downloads the
    /// platform installer asset into `dest_dir`, and verifies it. A no-op if
    /// one is already running — the caller gates on [`is_busy`].
    ///
    /// [`is_busy`]: UpdateInstaller::is_busy
    pub fn start(
        &mut self,
        ctx: &Context,
        feed: GitHubReleaseFeed,
        release: Release,
        dest_dir: PathBuf,
    ) {
        if self.in_flight.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let progress = self.progress.clone();
        *progress.lock().unwrap() = None;
        thread::spawn(move || {
            let outcome = run_install(&feed, &release, &dest_dir, &progress, &ctx);
            let _ = tx.send(outcome);
            ctx.request_repaint();
        });
        self.in_flight = Some(rx);
    }

    /// Returns the outcome exactly once, the frame the download finishes;
    /// `None` while still running or when idle.
    pub fn poll(&mut self) -> Option<InstallOutcome> {
        let recv = self.in_flight.as_ref()?.try_recv();
        match recv {
            Ok(outcome) => {
                self.in_flight = None;
                Some(outcome)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.in_flight = None;
                Some(InstallOutcome::Failed(
                    "update install worker stopped".into(),
                ))
            }
        }
    }

    /// Renders a progress line while a download is in flight. No-op when idle;
    /// the terminal outcome is surfaced by the app via the status bar and a
    /// re-check, not here.
    pub fn render_status(&self, ui: &mut egui::Ui) {
        if !self.is_busy() {
            return;
        }
        ui.horizontal(|ui| {
            ui.spinner();
            let label = match *self.progress.lock().unwrap() {
                Some(Progress {
                    downloaded,
                    total: Some(total),
                }) if total > 0 => {
                    let pct = (downloaded as f64 / total as f64 * 100.0).round() as u64;
                    format!(
                        "Downloading update… {pct}% ({} / {} MB)",
                        downloaded / 1_000_000,
                        total / 1_000_000
                    )
                }
                Some(Progress { downloaded, .. }) => {
                    format!("Downloading update… ({} MB)", downloaded / 1_000_000)
                }
                None => "Preparing update…".to_string(),
            };
            ui.label(label);
        });
    }
}

/// The full download+verify pipeline run on the worker thread: fetch the
/// release's `SHA256SUMS`, pick this platform's installer asset, then
/// download+verify it. Any failure short-circuits to
/// [`InstallOutcome::Failed`] with the domain error's message — the current
/// install is never touched on a failure.
fn run_install(
    feed: &GitHubReleaseFeed,
    release: &Release,
    dest_dir: &std::path::Path,
    progress: &Arc<Mutex<Option<Progress>>>,
    ctx: &Context,
) -> InstallOutcome {
    let Some(platform) = Platform::current() else {
        return InstallOutcome::Failed("this platform has no installer to hand off to".to_string());
    };
    let Some(asset) = select_asset(&release.assets, platform).cloned() else {
        return InstallOutcome::Failed(format!(
            "release {} has no installer asset for this platform",
            release.tag_name
        ));
    };
    install_asset(feed, release, &asset, dest_dir, progress, ctx)
}

/// The network half of [`run_install`], split out so tests can drive it with a
/// hand-built feed/asset/dest. Fetches checksums, then downloads+verifies
/// `asset`, reporting progress through `progress` and requesting a repaint so
/// the UI advances the progress bar.
fn install_asset(
    feed: &GitHubReleaseFeed,
    release: &Release,
    asset: &ReleaseAsset,
    dest_dir: &std::path::Path,
    progress: &Arc<Mutex<Option<Progress>>>,
    ctx: &Context,
) -> InstallOutcome {
    let agent = feed.agent().clone();
    let sums = match fetch_sums(&agent, release) {
        Ok(sums) => sums,
        Err(e) => return InstallOutcome::Failed(e.to_string()),
    };
    let result = download_verified(&agent, asset, &sums, dest_dir, |p| {
        *progress.lock().unwrap() = Some(p);
        ctx.request_repaint();
    });
    match result {
        Ok(path) => InstallOutcome::Verified(path),
        Err(e) => InstallOutcome::Failed(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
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
}
