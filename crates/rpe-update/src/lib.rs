//! # rpe-update
//!
//! Update-check domain logic for RawPhotoEditor: given a [`Channel`], fetch
//! the latest release from a [`ReleaseFeed`], compare its [`Version`] against
//! the running build (`CARGO_PKG_VERSION`), and pick the right platform
//! [`asset::Platform`] artifact. Headlessly testable, no GUI dependency — the
//! GUI settings surface (#179) and check UI (#180/#181) build on top of this.
//!
//! Only the `Stable` channel has a working feed today; `Nightly` is a named
//! placeholder (see [`Channel::is_implemented`]) until #185.

pub mod asset;
pub mod channel;
pub mod error;
pub mod feed;
pub mod github;
pub mod version;

pub use asset::{select_asset, Platform};
pub use channel::Channel;
pub use error::{Result, UpdateError};
pub use feed::{Release, ReleaseAsset, ReleaseFeed};
pub use github::GitHubReleaseFeed;
pub use version::Version;
