//! GitHub Releases implementation of [`ReleaseFeed`].
//!
//! Stable uses `GET /repos/{owner}/{repo}/releases/latest`, which the GitHub
//! API already restricts to the latest *non-prerelease, non-draft* release —
//! so the repo's `test-fixtures` release (tagged `test-fixtures`, marked
//! prerelease) never shows up here, without this crate having to filter it
//! out itself.

use serde::Deserialize;

use crate::channel::Channel;
use crate::error::{Result, UpdateError};
use crate::feed::{Release, ReleaseAsset, ReleaseFeed};

/// Default GitHub API base URL. Overridable via [`GitHubReleaseFeed::new`] or
/// the `RPE_UPDATE_FEED_BASE_URL` env var so tests and dry runs never hit
/// live GitHub.
pub const DEFAULT_BASE_URL: &str = "https://api.github.com";

/// Env var that overrides the feed base URL, checked by
/// [`GitHubReleaseFeed::from_env`].
pub const BASE_URL_ENV_VAR: &str = "RPE_UPDATE_FEED_BASE_URL";

/// Queries GitHub's REST Releases API for a repository's latest release.
pub struct GitHubReleaseFeed {
    base_url: String,
    owner: String,
    repo: String,
    agent: ureq::Agent,
}

impl GitHubReleaseFeed {
    /// Builds a feed for `owner/repo` against `base_url` (e.g.
    /// [`DEFAULT_BASE_URL`], or a test server's URL).
    pub fn new(
        base_url: impl Into<String>,
        owner: impl Into<String>,
        repo: impl Into<String>,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            owner: owner.into(),
            repo: repo.into(),
            agent: ureq::Agent::new_with_defaults(),
        }
    }

    /// Builds a feed for `owner/repo`, taking the base URL from
    /// [`BASE_URL_ENV_VAR`] if set, otherwise [`DEFAULT_BASE_URL`].
    pub fn from_env(owner: impl Into<String>, repo: impl Into<String>) -> Self {
        let base_url =
            std::env::var(BASE_URL_ENV_VAR).unwrap_or_else(|_| DEFAULT_BASE_URL.to_string());
        Self::new(base_url, owner, repo)
    }

    /// The shared HTTP agent this feed queries with, so a caller that already
    /// holds the feed (the GUI's install flow, #183) can reuse its connection
    /// pool for the follow-up asset/`SHA256SUMS` downloads instead of spinning
    /// up a second agent.
    pub fn agent(&self) -> &ureq::Agent {
        &self.agent
    }

    fn latest_release_url(&self) -> String {
        format!(
            "{}/repos/{}/{}/releases/latest",
            self.base_url, self.owner, self.repo
        )
    }
}

impl ReleaseFeed for GitHubReleaseFeed {
    fn latest(&self, channel: Channel) -> Result<Release> {
        // Only Stable has a working feed today; Nightly is a named
        // placeholder (#185). Callers are expected to check
        // `Channel::is_implemented` themselves, but guard here too so a
        // caller that doesn't returns a clear error instead of silently
        // querying the stable feed under the nightly channel's name.
        if !channel.is_implemented() {
            return Err(UpdateError::Malformed(format!(
                "{channel:?} channel has no feed implementation yet"
            )));
        }

        let url = self.latest_release_url();
        let response = self
            .agent
            .get(&url)
            // GitHub's REST API requires a User-Agent on every request.
            .header("User-Agent", "raw-photo-editor-update-check")
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(map_transport_error)?;

        let body = response
            .into_body()
            .read_to_string()
            .map_err(|e| UpdateError::Malformed(format!("failed to read response body: {e}")))?;

        parse_release(&body)
    }
}

/// Maps a `ureq` request failure to our typed taxonomy. Status-code errors
/// (`ureq`'s default behavior turns 4xx/5xx into `Err`) split into
/// `RateLimited` (403) vs. generic `Http`; every other variant — DNS,
/// connection, TLS, timeout, protocol — collapses to `Offline`, since from
/// the caller's perspective all of those mean "couldn't reach the feed" and
/// none carry information worth a separate branch here.
fn map_transport_error(err: ureq::Error) -> UpdateError {
    match err {
        ureq::Error::StatusCode(403) => UpdateError::RateLimited,
        ureq::Error::StatusCode(status) => UpdateError::Http {
            status,
            message: err.to_string(),
        },
        other => UpdateError::Offline(other.to_string()),
    }
}

/// The subset of GitHub's release JSON schema this crate needs. Field names
/// match the API's snake_case names verbatim, so no `#[serde(rename)]` is
/// needed; unrecognized fields (author, timestamps, ...) are ignored by
/// default rather than rejected.
#[derive(Debug, Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<RawAsset>,
}

#[derive(Debug, Deserialize)]
struct RawAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Parses a GitHub release JSON body into our [`Release`] model.
///
/// `/releases/latest` already excludes drafts/prereleases server-side, but
/// this still checks `draft`/`prerelease` defensively: a test server or a
/// future feed base URL could point at a differently-filtered endpoint, and
/// silently accepting a draft would be a worse failure mode than an explicit
/// [`UpdateError::Malformed`].
fn parse_release(body: &str) -> Result<Release> {
    let raw: RawRelease = serde_json::from_str(body)
        .map_err(|e| UpdateError::Malformed(format!("invalid release JSON: {e}")))?;

    if raw.draft {
        return Err(UpdateError::Malformed(format!(
            "release {} is a draft; expected a published release",
            raw.tag_name
        )));
    }
    if raw.prerelease {
        return Err(UpdateError::Malformed(format!(
            "release {} is a prerelease; expected a stable release",
            raw.tag_name
        )));
    }
    if crate::version::Version::parse_tag(&raw.tag_name).is_none() {
        return Err(UpdateError::Malformed(format!(
            "release tag {:?} is not a valid vX.Y.Z version",
            raw.tag_name
        )));
    }

    Ok(Release {
        tag_name: raw.tag_name,
        html_url: raw.html_url,
        body: raw.body,
        assets: raw
            .assets
            .into_iter()
            .map(|a| ReleaseAsset {
                name: a.name,
                browser_download_url: a.browser_download_url,
                size: a.size,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../tests/fixtures/release_latest.json");

    #[test]
    fn parses_captured_fixture_shape() {
        let release = parse_release(FIXTURE).expect("fixture should parse");
        assert_eq!(release.tag_name, "v0.2.0");
        assert_eq!(
            release.html_url,
            "https://github.com/asheptunov/raw-photo-editor/releases/tag/v0.2.0"
        );
        assert!(release.body.contains("Example release notes"));
        assert_eq!(release.assets.len(), 2);
        assert!(release.assets.iter().any(|a| a.name.ends_with(".msi")));
        assert!(release.assets.iter().any(|a| a.name.ends_with(".dmg")));
    }

    #[test]
    fn rejects_draft_release() {
        let body = r#"{"tag_name":"v1.0.0","draft":true,"prerelease":false,"assets":[]}"#;
        let err = parse_release(body).unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn rejects_prerelease() {
        let body = r#"{"tag_name":"v1.0.0","draft":false,"prerelease":true,"assets":[]}"#;
        let err = parse_release(body).unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn rejects_non_semver_tag() {
        let body = r#"{"tag_name":"test-fixtures","draft":false,"prerelease":true,"assets":[]}"#;
        let err = parse_release(body).unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn rejects_invalid_json() {
        let err = parse_release("not json").unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn rejects_json_missing_required_fields() {
        let err = parse_release(r#"{"draft":false}"#).unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn parses_minimal_valid_release_with_no_assets() {
        let body = r#"{"tag_name":"v2.0.0","draft":false,"prerelease":false,"assets":[]}"#;
        let release = parse_release(body).unwrap();
        assert_eq!(release.tag_name, "v2.0.0");
        assert!(release.assets.is_empty());
    }

    #[test]
    fn from_env_defaults_to_github_when_unset() {
        // SAFETY: single-threaded test, no other test in this module reads/writes this var.
        unsafe { std::env::remove_var(BASE_URL_ENV_VAR) };
        let feed = GitHubReleaseFeed::from_env("asheptunov", "raw-photo-editor");
        assert_eq!(feed.base_url, DEFAULT_BASE_URL);
    }

    #[test]
    fn from_env_honors_override() {
        // SAFETY: single-threaded test; restores the var afterward.
        unsafe { std::env::set_var(BASE_URL_ENV_VAR, "http://127.0.0.1:9") };
        let feed = GitHubReleaseFeed::from_env("asheptunov", "raw-photo-editor");
        assert_eq!(feed.base_url, "http://127.0.0.1:9");
        unsafe { std::env::remove_var(BASE_URL_ENV_VAR) };
    }

    #[test]
    fn latest_release_url_is_well_formed() {
        let feed =
            GitHubReleaseFeed::new("https://api.github.com", "asheptunov", "raw-photo-editor");
        assert_eq!(
            feed.latest_release_url(),
            "https://api.github.com/repos/asheptunov/raw-photo-editor/releases/latest"
        );
    }

    #[test]
    fn nightly_channel_is_rejected_before_any_request() {
        // Base URL points nowhere reachable; if this made a real request it
        // would hang/fail with a transport error instead of Malformed.
        let feed = GitHubReleaseFeed::new("http://127.0.0.1:9", "asheptunov", "raw-photo-editor");
        let err = feed.latest(Channel::Nightly).unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn maps_403_status_to_rate_limited() {
        let err = map_transport_error(ureq::Error::StatusCode(403));
        assert!(matches!(err, UpdateError::RateLimited));
    }

    #[test]
    fn maps_other_status_to_http_error() {
        let err = map_transport_error(ureq::Error::StatusCode(500));
        assert!(matches!(err, UpdateError::Http { status: 500, .. }));
    }

    #[test]
    fn maps_host_not_found_to_offline() {
        let err = map_transport_error(ureq::Error::HostNotFound);
        assert!(matches!(err, UpdateError::Offline(_)));
    }

    #[test]
    fn maps_connection_failed_to_offline() {
        let err = map_transport_error(ureq::Error::ConnectionFailed);
        assert!(matches!(err, UpdateError::Offline(_)));
    }
}
