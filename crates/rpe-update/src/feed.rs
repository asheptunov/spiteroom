//! The [`ReleaseFeed`] trait: an abstract source of "what's the latest
//! release" that the GitHub implementation ([`crate::github`]) and tests
//! (fakes) both implement.

use crate::channel::Channel;
use crate::error::Result;

/// A single downloadable artifact attached to a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

/// A release as reported by a [`ReleaseFeed`]: just enough to compare
/// versions and pick a platform asset. Deliberately not the full GitHub API
/// shape (release notes body, author, etc.) — this crate only needs what
/// drives the update-check decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// The raw tag name, e.g. `"v1.2.3"`.
    pub tag_name: String,
    pub assets: Vec<ReleaseAsset>,
}

/// An abstract source of release information for a [`Channel`].
///
/// Exists so the GitHub-backed implementation and a test fake share one
/// interface: production code and future channels (nightly, #185) depend on
/// this trait, not on `GitHubReleaseFeed` directly.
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
