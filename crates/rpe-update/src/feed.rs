//! Release discovery shared by GitHub and test feeds.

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
    /// `"https://github.com/asheptunov/spiteroom/releases/tag/v1.2.3"`.
    pub html_url: String,
    /// The release notes body (Markdown), empty if the release has none.
    pub body: String,
    pub assets: Vec<ReleaseAsset>,
}

/// An abstract source of release information for a [`Channel`].
///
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
