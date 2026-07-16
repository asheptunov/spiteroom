//! The [`ReleaseFeed`] trait: an abstract source of "what's the latest
//! release" that the GitLab implementation ([`crate::gitlab`], the default),
//! the GitHub implementation ([`crate::github`], kept for tests/dev override),
//! and test fakes all implement.

use crate::channel::Channel;
use crate::error::Result;

/// A single downloadable artifact attached to a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

/// A release as reported by a [`ReleaseFeed`]: enough to compare versions,
/// pick a platform asset, and let a caller point the user at the release
/// (page link + notes summary). Deliberately not either backend's full API
/// shape (author, timestamps, etc.) — this crate only needs what drives the
/// update-check decision and the GUI's notification (#180).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// The raw tag name, e.g. `"v1.2.3"`.
    pub tag_name: String,
    /// The release's page on the feed's host, e.g.
    /// `"https://gitlab.com/asheptunov/spiteroom-releases/-/releases/v1.2.3"`.
    pub html_url: String,
    /// The release notes body (Markdown), empty if the release has none.
    pub body: String,
    pub assets: Vec<ReleaseAsset>,
}

/// An abstract source of release information for a [`Channel`].
///
/// Exists so the GitLab- and GitHub-backed implementations and a test fake
/// share one interface: production code and future channels (nightly, #185)
/// depend on this trait, not on `GitLabReleaseFeed`/`GitHubReleaseFeed`
/// directly.
pub trait ReleaseFeed {
    /// Fetches the latest release for `channel`.
    ///
    /// Implementations should return
    /// [`crate::error::UpdateError::Offline`] for unreachable network,
    /// [`crate::error::UpdateError::RateLimited`] for a 403 rate-limit
    /// response, [`crate::error::UpdateError::Http`] for other non-2xx
    /// statuses, and [`crate::error::UpdateError::Malformed`] for a
    /// 2xx response that isn't a feed this crate understands.
    fn latest(&self, channel: Channel) -> Result<Release>;
}
