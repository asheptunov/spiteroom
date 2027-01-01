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

    /// Renders download progress while an install is in flight. No-op when
    /// idle; the terminal outcome is surfaced by the app via the status bar
    /// and a re-check, not here.
    pub fn render_status(&self, ui: &mut egui::Ui) {
        if !self.is_busy() {
            return;
        }
        let gallery = crate::v2::enabled(ui.ctx());
        ui.add_space(8.0);
        match *self.progress.lock().unwrap() {
            Some(Progress {
                downloaded,
                total: Some(total),
            }) if total > 0 && downloaded >= total => {
                crate::tasks::pending(ui, "Verifying update…");
            }
            Some(Progress {
                downloaded,
                total: Some(total),
            }) if total > 0 => {
                let frac = (downloaded as f32 / total as f32).clamp(0.0, 1.0);
                let pct = (frac * 100.0).round() as u64;
                let done_mb = downloaded as f64 / 1_000_000.0;
                let total_mb = total as f64 / 1_000_000.0;
                ui.horizontal(|ui| {
                    ui.label("Downloading update…");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        crate::v2::note(ui, format!("{done_mb:.1} / {total_mb:.1} MB · {pct}%"));
                    });
                });
                ui.add_space(4.0);
                let mut bar =
                    egui::ProgressBar::new(frac).desired_height(if gallery { 5.0 } else { 6.0 });
                if gallery {
                    bar = bar.fill(crate::update_notice::accent(ui.visuals()));
                }
                ui.add(bar);
            }
            Some(Progress { downloaded, .. }) => {
                let done_mb = downloaded as f64 / 1_000_000.0;
                crate::tasks::pending(ui, format!("Downloading update… ({done_mb:.1} MB)"));
            }
            None => crate::tasks::pending(ui, "Preparing update…"),
        }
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

/// An [`UpdateInstaller`] that reports busy, with a hand-driven worker end —
/// so tests can render the in-flight UI without a thread or a network call.
/// Mirrors [`update_check::hand_driven`].
///
/// [`update_check::hand_driven`]: crate::update_check::hand_driven
#[cfg(test)]
pub(crate) fn hand_driven() -> (UpdateInstaller, std::sync::mpsc::Sender<InstallOutcome>) {
    hand_driven_with_progress(None)
}

#[cfg(test)]
pub(crate) fn hand_driven_with_progress(
    progress: Option<Progress>,
) -> (UpdateInstaller, std::sync::mpsc::Sender<InstallOutcome>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let installer = UpdateInstaller {
        in_flight: Some(rx),
        progress: Arc::new(Mutex::new(progress)),
    };
    (installer, tx)
}

#[cfg(test)]
#[path = "update_install_tests.rs"]
mod tests;

#[test]
fn update_progress_distinguishes_download_measurement_and_verification() {
    use egui_kittest::{kittest::Queryable, Harness};

    let (_worker, receiver) = mpsc::channel();
    let installer = UpdateInstaller {
        in_flight: Some(receiver),
        ..Default::default()
    };
    let progress = installer.progress.clone();
    let mut h = Harness::new_ui_state(|ui, installer| installer.render_status(ui), installer);
    h.get_by_label("Preparing update…");

    for (downloaded, total, label) in [
        (2_000_000, None, "Downloading update… (2.0 MB)"),
        (2_000_000, Some(4_000_000), "2.0 / 4.0 MB · 50%"),
        (4_000_000, Some(4_000_000), "Verifying update…"),
    ] {
        *progress.lock().unwrap() = Some(Progress { downloaded, total });
        h.step();
        h.get_by_label(label);
    }
}
