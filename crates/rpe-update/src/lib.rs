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
//!
//! [`download_verified`] downloads a selected [`ReleaseAsset`] to a temp file
//! and verifies its SHA-256 digest against the release's `SHA256SUMS` asset
//! (parsed by [`Sums`]) before making it available at its final path — see
//! `.github/workflows/release.yml`'s `publish` job for how that file is
//! produced.

pub mod asset;
pub mod channel;
pub mod download;
pub mod error;
pub mod feed;
pub mod github;
pub mod outcome;
pub mod sums;
#[doc(hidden)]
pub mod test_support;
pub mod version;

pub use asset::{select_asset, Platform};
pub use channel::Channel;
pub use download::{download_verified, Progress};
pub use error::{Result, UpdateError};
pub use feed::{Release, ReleaseAsset, ReleaseFeed};
pub use github::GitHubReleaseFeed;
pub use outcome::{check_for_update, UpdateOutcome};
pub use sums::Sums;
pub use version::Version;
