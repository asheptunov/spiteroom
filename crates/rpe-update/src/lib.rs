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
//! [`GitLabReleaseFeed`] (the default feed, #216) queries the public
//! `spiteroom-releases` GitLab mirror; [`GitHubReleaseFeed`] is kept for
//! tests and local dev override but is no longer wired to any live client
//! path, since the distribution repo is private and unauthenticated GitHub
//! API/asset requests against it 404.
//!
//! [`download_verified`] downloads a selected [`ReleaseAsset`] to a temp file
//! and verifies its SHA-256 digest against the release's `SHA256SUMS` asset
//! ([`fetch_sums`] fetches that file; [`Sums`] parses it) before making it
//! available at its final path — see `.github/workflows/release.yml`'s
//! `publish` job for how the checksums file is produced.
//!
//! [`install::InstallCommand`] is the last step of the one-click flow: once an
//! artifact is verified, it builds the platform installer invocation —
//! `msiexec` on Windows (#183), or a `/bin/sh` bundle-swap script on macOS
//! (#184, see [`macos_swap`]) — and hands it off, so the running app can exit
//! and let the installer replace it.

pub mod asset;
pub mod channel;
pub mod download;
pub mod error;
pub mod feed;
pub mod github;
pub mod gitlab;
pub mod install;
pub mod macos_swap;
pub mod outcome;
pub mod sums;
#[doc(hidden)]
pub mod test_support;
pub mod version;

pub use asset::{select_asset, Platform};
pub use channel::Channel;
pub use download::{download_verified, fetch_sums, Progress, SUMS_ASSET_NAME};
pub use error::{Result, UpdateError};
pub use feed::{Release, ReleaseAsset, ReleaseFeed};
pub use github::GitHubReleaseFeed;
pub use gitlab::GitLabReleaseFeed;
pub use install::InstallCommand;
pub use outcome::{check_for_update, UpdateOutcome};
pub use sums::Sums;
pub use version::Version;

/// Resolves a feed base URL from a previously-read environment value. Keeping
/// this pure lets tests cover the environment contract without mutating the
/// process environment, which is unsafe in a multithreaded process.
pub(crate) fn resolve_base_url(
    env_value: std::result::Result<String, std::env::VarError>,
    default: &str,
) -> String {
    env_value.unwrap_or_else(|_| default.to_string())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    #[test]
    fn resolve_base_url_uses_default_for_non_unicode_input() {
        assert_eq!(
            super::resolve_base_url(
                Err(std::env::VarError::NotUnicode(OsString::from("bad"))),
                "default"
            ),
            "default"
        );
    }
}
