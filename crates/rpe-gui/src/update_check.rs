//! Off-thread manual update check (issue #180): queries a [`ReleaseFeed`] on a
//! worker thread and reports one of three outcomes back to the UI.
//!
//! Same one-shot shape as [`crate::export::Exporter`]: [`UpdateChecker`] holds
//! at most one in-flight job, `start` spawns a worker that sends exactly one
//! message, and `poll` surfaces it once. No async runtime — `std::thread` +
//! `mpsc`, the repo's universal background-work pattern.
//!
//! The version-compare classification itself (newer/same/malformed) lives in
//! [`rpe_update::check_for_update`] — headless domain logic, not GUI-specific
//! — this module only adds the thread plumbing and folds a fetch error or a
//! malformed release into one GUI-facing [`UpdateCheckOutcome::Failed`].

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use egui::Context;
use rpe_update::{
    check_for_update, Channel, Release, ReleaseFeed, UpdateError, UpdateOutcome, Version,
};

/// The result of a finished check, surfaced once via [`UpdateChecker::poll`].
pub enum UpdateCheckOutcome {
    /// The running build is on the latest release for the channel.
    UpToDate,
    /// A newer release exists.
    Available {
        version: Version,
        /// The full release, kept so the "Install update" flow (#183) can
        /// select the platform asset and its `SHA256SUMS` from the same
        /// classified release, without a second feed fetch. The release's
        /// page (for the "view release page" button, #216) and notes for
        /// display are read off this.
        release: Release,
    },
    /// The check couldn't complete; manual checks show the error explicitly.
    Failed(String),
}

impl UpdateCheckOutcome {
    /// Classifies `release` against the running build, folding a malformed
    /// release into a [`UpdateCheckOutcome::Failed`]. On [`UpdateOutcome::Available`]
    /// the full `release` is retained (the classifier only returns its
    /// version/url/notes), so the install flow can reach its assets.
    fn classify(current: Version, release: Release) -> Self {
        match check_for_update(current, release.clone()) {
            UpdateOutcome::UpToDate => UpdateCheckOutcome::UpToDate,
            UpdateOutcome::Available { version, .. } => {
                UpdateCheckOutcome::Available { version, release }
            }
            UpdateOutcome::Malformed(e) => {
                UpdateCheckOutcome::Failed(format!("update feed response was malformed: {e}"))
            }
        }
    }
}

impl From<UpdateError> for UpdateCheckOutcome {
    fn from(err: UpdateError) -> Self {
        match err {
            // The mirror answered successfully but has no release yet — not
            // an error, and (by construction) never newer than whatever the
            // running build is, so this is the same outcome as "up to date".
            UpdateError::NoRelease => UpdateCheckOutcome::UpToDate,
            other => UpdateCheckOutcome::Failed(other.to_string()),
        }
    }
}

/// Drives an in-flight background update check off the UI thread.
#[derive(Default)]
pub struct UpdateChecker {
    in_flight: Option<Receiver<UpdateCheckOutcome>>,
}

impl UpdateChecker {
    /// Whether a check is currently running.
    pub fn is_busy(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Spawn a worker that checks `feed` for `channel`'s latest release. A
    /// no-op if one is already running — the caller gates on [`is_busy`].
    ///
    /// [`is_busy`]: UpdateChecker::is_busy
    pub fn start(
        &mut self,
        ctx: &Context,
        feed: impl ReleaseFeed + Send + 'static,
        channel: Channel,
    ) {
        if self.in_flight.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let current = Version::current();
            let outcome = match feed.latest(channel) {
                Ok(release) => UpdateCheckOutcome::classify(current, release),
                Err(e) => e.into(),
            };
            let _ = tx.send(outcome);
            ctx.request_repaint();
        });
        self.in_flight = Some(rx);
    }

    /// Returns the outcome exactly once, the frame the check finishes; `None`
    /// while still running or when idle.
    pub fn poll(&mut self) -> Option<UpdateCheckOutcome> {
        let recv = self.in_flight.as_ref()?.try_recv();
        match recv {
            Ok(outcome) => {
                self.in_flight = None;
                Some(outcome)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.in_flight = None;
                Some(UpdateCheckOutcome::Failed(
                    "update check worker stopped".into(),
                ))
            }
        }
    }
}

/// The update-check/install cluster lifted out of `RpeApp` (#389): the two
/// background workers, the local on-disk state they persist, the last
/// outcome the UI renders, and the feed endpoint they query.
///
/// Owning the endpoint here is what removed the crate's only two
/// `cfg(not(test))` forks: the shipped binary and the test binary now run the
/// same [`Self::feed`] code path, differing only in the value of
/// `feed_base_url`.
pub struct UpdateFlow {
    /// Background manual update check (File > Check for Updates, or the
    /// Updates settings tab's "Check now" button).
    pub checker: UpdateChecker,
    /// Background one-click update install (Updates tab's "Install update"
    /// button): downloads + verifies the platform installer, then the app
    /// hands off to it and exits (#183).
    pub installer: crate::update_install::UpdateInstaller,
    /// Local update-check state (last check time, dismissed version),
    /// persisted to `update_state.json`.
    pub state: crate::settings::UpdateState,
    /// Outcome of the last finished update check, shown in the Updates tab
    /// and (for `Available`) as a toast-style notice near the top bar.
    pub last_check: Option<UpdateCheckOutcome>,
    /// `last_check`'s release notes, parsed once in `pump_update_check` rather
    /// than every frame. `None` when the release has nothing to show.
    pub last_notes: Option<std::sync::Arc<rpe_update::Notes>>,
    /// Whether the in-flight (or last-finished) check was the silent,
    /// throttled startup auto-check (#181) rather than a manual one — gates
    /// whether `pump_update_check` surfaces a `Failed` outcome to the status
    /// bar/Updates tab (auto-check failures must stay silent) and whether the
    /// top-bar toast should show at all (a manual check's result belongs in
    /// the Updates tab and status bar, not a toast).
    pub check_silent: bool,
    /// Set once the startup auto-check has been attempted, so it never fires
    /// more than once per launch regardless of how many frames render before
    /// a catalog reload or other early-frame work finishes.
    pub auto_check_started: bool,
    /// Release-feed endpoint override. `None` — the production default —
    /// resolves the endpoint the way [`rpe_update::GitHubReleaseFeed::from_env`]
    /// does; tests set it to a local stub server so no test mutates process
    /// env (see `AGENTS.md`, "Test isolation").
    pub feed_base_url: Option<String>,
}

impl Default for UpdateFlow {
    fn default() -> Self {
        Self {
            checker: UpdateChecker::default(),
            installer: crate::update_install::UpdateInstaller::default(),
            state: crate::settings::UpdateState::load(),
            last_check: None,
            last_notes: None,
            check_silent: false,
            auto_check_started: false,
            // Nothing listens on this port, so a test that forgets its stub
            // server cannot reach the network.
            feed_base_url: cfg!(test).then(|| "http://127.0.0.1:9".into()),
        }
    }
}

impl UpdateFlow {
    /// The release feed to query, built from [`Self::feed_base_url`]. One code
    /// path for both the shipped binary and the tests.
    pub fn feed(&self) -> rpe_update::GitHubReleaseFeed {
        self.feed_base_url.as_deref().map_or_else(
            || {
                rpe_update::GitHubReleaseFeed::from_env(
                    rpe_core::brand::GITHUB_OWNER,
                    rpe_core::brand::GITHUB_REPO,
                )
            },
            |base_url| {
                rpe_update::GitHubReleaseFeed::new(
                    base_url,
                    rpe_core::brand::GITHUB_OWNER,
                    rpe_core::brand::GITHUB_REPO,
                )
            },
        )
    }
}

/// An [`UpdateChecker`] with a hand-driven worker end, so tests control
/// exactly when the outcome arrives without spawning a thread or making a
/// network call.
#[cfg(test)]
pub(crate) fn hand_driven() -> (UpdateChecker, mpsc::Sender<UpdateCheckOutcome>) {
    let (tx, rx) = mpsc::channel();
    let checker = UpdateChecker {
        in_flight: Some(rx),
    };
    (checker, tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpe_update::test_support::sample_release as release;
    use rpe_update::Release;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// A [`ReleaseFeed`] test double returning a fixed result and counting
    /// calls, so tests can assert exactly one request went out.
    enum FakeResult {
        Ok(Release),
        Err(&'static str),
        NoRelease,
    }

    struct FakeFeed {
        result: FakeResult,
        calls: Arc<AtomicUsize>,
    }

    impl ReleaseFeed for FakeFeed {
        fn latest(&self, _channel: Channel) -> rpe_update::Result<Release> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match &self.result {
                FakeResult::Ok(release) => Ok(release.clone()),
                FakeResult::Err(msg) => Err(UpdateError::Offline(msg.to_string())),
                FakeResult::NoRelease => Err(UpdateError::NoRelease),
            }
        }
    }

    #[test]
    fn poll_is_none_when_idle() {
        let mut checker = UpdateChecker::default();
        assert!(!checker.is_busy());
        assert!(checker.poll().is_none());
    }

    #[test]
    fn a_dropped_worker_surfaces_as_a_failure() {
        let (mut checker, tx) = hand_driven();
        drop(tx);
        match checker.poll() {
            Some(UpdateCheckOutcome::Failed(_)) => {}
            _ => panic!("a disconnected worker should surface a Failed outcome"),
        }
        assert!(!checker.is_busy());
    }

    /// End-to-end through `start`/`poll` with a real background thread and the
    /// [`ReleaseFeed`] mock — proves the worker plumbing (channel, thread,
    /// repaint) works. Classification itself (newer/same/malformed) is
    /// covered headlessly by `rpe_update::outcome`'s own tests.
    #[test]
    fn start_and_poll_drive_a_real_worker_to_up_to_date() {
        let feed = FakeFeed {
            result: FakeResult::Ok(release(&format!("v{}", env!("CARGO_PKG_VERSION")))),
            calls: Arc::new(AtomicUsize::new(0)),
        };
        let calls = feed.calls.clone();
        let ctx = Context::default();
        let mut checker = UpdateChecker::default();
        checker.start(&ctx, feed, Channel::Stable);
        assert!(checker.is_busy());

        let outcome = loop {
            if let Some(outcome) = checker.poll() {
                break outcome;
            }
            thread::yield_now();
        };
        assert!(matches!(outcome, UpdateCheckOutcome::UpToDate));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn start_and_poll_drive_a_real_worker_to_available() {
        let feed = FakeFeed {
            result: FakeResult::Ok(release("v999.0.0")),
            calls: Arc::new(AtomicUsize::new(0)),
        };
        let ctx = Context::default();
        let mut checker = UpdateChecker::default();
        checker.start(&ctx, feed, Channel::Stable);

        let outcome = loop {
            if let Some(outcome) = checker.poll() {
                break outcome;
            }
            thread::yield_now();
        };
        match outcome {
            UpdateCheckOutcome::Available { version, .. } => {
                assert_eq!(version.to_string(), "999.0.0")
            }
            _ => panic!("expected Available"),
        }
    }

    #[test]
    fn start_and_poll_drive_a_real_worker_to_failed() {
        let feed = FakeFeed {
            result: FakeResult::Err("no network"),
            calls: Arc::new(AtomicUsize::new(0)),
        };
        let ctx = Context::default();
        let mut checker = UpdateChecker::default();
        checker.start(&ctx, feed, Channel::Stable);

        let outcome = loop {
            if let Some(outcome) = checker.poll() {
                break outcome;
            }
            thread::yield_now();
        };
        assert!(matches!(outcome, UpdateCheckOutcome::Failed(_)));
    }

    #[test]
    fn no_release_from_the_feed_surfaces_as_up_to_date() {
        let feed = FakeFeed {
            result: FakeResult::NoRelease,
            calls: Arc::new(AtomicUsize::new(0)),
        };
        let ctx = Context::default();
        let mut checker = UpdateChecker::default();
        checker.start(&ctx, feed, Channel::Stable);

        let outcome = loop {
            if let Some(outcome) = checker.poll() {
                break outcome;
            }
            thread::yield_now();
        };
        assert!(matches!(outcome, UpdateCheckOutcome::UpToDate));
    }

    #[test]
    fn malformed_release_from_the_feed_surfaces_as_failed() {
        let feed = FakeFeed {
            result: FakeResult::Ok(release("not-a-version")),
            calls: Arc::new(AtomicUsize::new(0)),
        };
        let ctx = Context::default();
        let mut checker = UpdateChecker::default();
        checker.start(&ctx, feed, Channel::Stable);

        let outcome = loop {
            if let Some(outcome) = checker.poll() {
                break outcome;
            }
            thread::yield_now();
        };
        assert!(matches!(outcome, UpdateCheckOutcome::Failed(_)));
    }

    #[test]
    fn start_is_a_no_op_while_busy() {
        let (mut checker, _tx) = hand_driven();
        let feed = FakeFeed {
            result: FakeResult::Ok(release("v1.0.0")),
            calls: Arc::new(AtomicUsize::new(0)),
        };
        let calls = feed.calls.clone();
        let ctx = Context::default();
        checker.start(&ctx, feed, Channel::Stable);
        // Give a real spawned worker a chance to run if `start` wrongly spawned one.
        thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "busy checker ignores start"
        );
    }
}
