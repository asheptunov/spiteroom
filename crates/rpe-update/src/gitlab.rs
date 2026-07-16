//! GitLab Releases implementation of [`ReleaseFeed`].
//!
//! The distribution repo (`asheptunov/raw-photo-editor`) is private on
//! GitHub, and unauthenticated asset downloads/API calls against a private
//! repo 404 (#216). Releases are published instead to a public
//! releases-only mirror on GitLab
//! (<https://gitlab.com/asheptunov/spiteroom-releases>), which needs no
//! auth for either the releases API or asset downloads.
//!
//! Uses `GET /api/v4/projects/:id/releases`, requesting `released_at`
//! descending order explicitly and `per_page=1` so only the latest release is
//! ever transferred. There is a `/releases/permalink/latest` endpoint too,
//! but it 404s on a project with zero releases — the list endpoint returns
//! `200 []` instead, which is what lets this feed distinguish "mirror has no
//! releases yet" from a real transport/HTTP failure ([`UpdateError::NoRelease`],
//! not an error).

use serde::Deserialize;

use crate::channel::Channel;
use crate::error::{Result, UpdateError};
use crate::feed::{Release, ReleaseAsset, ReleaseFeed};

/// Default GitLab API base URL. Overridable via [`GitLabReleaseFeed::new`] or
/// the `RPE_UPDATE_FEED_BASE_URL` env var so tests and dry runs never hit
/// the live mirror.
pub const DEFAULT_BASE_URL: &str = "https://gitlab.com/api/v4";

/// Env var that overrides the feed base URL, checked by
/// [`GitLabReleaseFeed::from_env`]. Shared with [`crate::github`]'s same-named
/// constant — only one feed is ever wired up at a time, so one override knob
/// is enough.
pub const BASE_URL_ENV_VAR: &str = "RPE_UPDATE_FEED_BASE_URL";

/// The mirror's GitLab project ID (`asheptunov/spiteroom-releases`, public).
pub const DEFAULT_PROJECT_ID: u64 = 84483823;

/// Queries GitLab's REST Releases API for a project's latest release.
pub struct GitLabReleaseFeed {
    base_url: String,
    project_id: u64,
    agent: ureq::Agent,
}

impl GitLabReleaseFeed {
    /// Builds a feed for `project_id` against `base_url` (e.g.
    /// [`DEFAULT_BASE_URL`], or a test server's URL).
    pub fn new(base_url: impl Into<String>, project_id: u64) -> Self {
        Self {
            base_url: base_url.into(),
            project_id,
            agent: ureq::Agent::new_with_defaults(),
        }
    }

    /// Builds a feed for [`DEFAULT_PROJECT_ID`], taking the base URL from
    /// [`BASE_URL_ENV_VAR`] if set, otherwise [`DEFAULT_BASE_URL`].
    pub fn from_env() -> Self {
        let base_url =
            std::env::var(BASE_URL_ENV_VAR).unwrap_or_else(|_| DEFAULT_BASE_URL.to_string());
        Self::new(base_url, DEFAULT_PROJECT_ID)
    }

    /// Requests only the single most-recent release: explicit
    /// `order_by=released_at&sort=desc` rather than relying on the API's
    /// default order, and `per_page=1` so a project with a long release
    /// history doesn't transfer commit/author/assets/evidences metadata for
    /// every release just to read `releases[0]`.
    fn releases_url(&self) -> String {
        format!(
            "{}/projects/{}/releases?order_by=released_at&sort=desc&per_page=1",
            self.base_url, self.project_id
        )
    }
}

impl ReleaseFeed for GitLabReleaseFeed {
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

        let url = self.releases_url();
        let response = self
            .agent
            .get(&url)
            .header("User-Agent", "raw-photo-editor-update-check")
            .call()
            .map_err(map_transport_error)?;

        let body = response
            .into_body()
            .read_to_string()
            .map_err(|e| UpdateError::Malformed(format!("failed to read response body: {e}")))?;

        parse_latest_release(&body)
    }
}

/// Maps a `ureq` request failure to our typed taxonomy. GitLab's rate-limit
/// signal is also 403 (`RateLimit-Reset`/`RetryAfter` headers on top of a 403
/// body), so this mirrors [`crate::github`]'s mapping; every other transport
/// variant collapses to `Offline`, same rationale as there.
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

/// The subset of a GitLab release-list entry's JSON schema this crate needs.
/// Field names match the API's snake_case names verbatim; unrecognized
/// fields (author, commit, evidences, ...) are ignored by default.
#[derive(Debug, Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    upcoming_release: bool,
    #[serde(default)]
    assets: RawAssets,
    #[serde(rename = "_links", default)]
    links: RawReleaseLinks,
}

#[derive(Debug, Default, Deserialize)]
struct RawReleaseLinks {
    #[serde(default)]
    #[serde(rename = "self")]
    self_url: String,
}

#[derive(Debug, Default, Deserialize)]
struct RawAssets {
    #[serde(default)]
    links: Vec<RawLink>,
}

#[derive(Debug, Deserialize)]
struct RawLink {
    name: String,
    direct_asset_url: String,
}

/// Parses a GitLab `GET /releases` list-endpoint JSON body into our
/// [`Release`] model, taking the first (most recent) non-upcoming entry.
///
/// An empty array (or a list containing only `upcoming_release` entries — a
/// release whose `released_at` is still in the future) is a *distinct
/// outcome* from a parse or transport failure: the mirror is reachable and
/// answered correctly, it just doesn't have a real release yet. Returns
/// [`UpdateError::NoRelease`] for that case rather than
/// [`UpdateError::Malformed`], so callers (the GUI's update check) can treat
/// it the same as "up to date" instead of showing a spurious error.
fn parse_latest_release(body: &str) -> Result<Release> {
    let raw: Vec<RawRelease> = serde_json::from_str(body)
        .map_err(|e| UpdateError::Malformed(format!("invalid releases JSON: {e}")))?;

    let Some(latest) = raw.into_iter().find(|r| !r.upcoming_release) else {
        return Err(UpdateError::NoRelease);
    };

    if crate::version::Version::parse_tag(&latest.tag_name).is_none() {
        return Err(UpdateError::Malformed(format!(
            "release tag {:?} is not a valid vX.Y.Z version",
            latest.tag_name
        )));
    }

    Ok(Release {
        tag_name: latest.tag_name,
        // `_links.self` is the API's own canonical release-page URL —
        // authoritative and unaffected by the project ever moving, unlike a
        // hand-built string from `base_url` + tag.
        html_url: latest.links.self_url,
        body: latest.description,
        assets: latest
            .assets
            .links
            .into_iter()
            .map(|l| ReleaseAsset {
                name: l.name,
                browser_download_url: l.direct_asset_url,
                // GitLab's release-links API doesn't report asset byte size;
                // `0` is `download_verified`'s documented "size unknown"
                // sentinel, so progress reporting degrades to "bytes so far"
                // instead of "bytes of total" — no separate HEAD request
                // needed just to populate a progress bar.
                size: 0,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../tests/fixtures/gitlab_releases.json");

    #[test]
    fn parses_captured_fixture_shape() {
        let release = parse_latest_release(FIXTURE).expect("fixture should parse");
        assert_eq!(release.tag_name, "v0.1.0");
        assert_eq!(
            release.html_url,
            "https://gitlab.com/asheptunov/spiteroom-releases/-/releases/v0.1.0"
        );
        assert!(release.body.contains("RawPhotoEditor 0.1.0"));
        assert_eq!(release.assets.len(), 3);
        assert!(release.assets.iter().any(|a| a.name.ends_with(".msi")));
        assert!(release.assets.iter().any(|a| a.name.ends_with(".dmg")));
        assert!(release.assets.iter().any(|a| a.name == "SHA256SUMS"));
        for asset in &release.assets {
            assert!(
                asset
                    .browser_download_url
                    .starts_with("https://gitlab.com/asheptunov/spiteroom-releases/"),
                "expected a direct_asset_url, got {}",
                asset.browser_download_url
            );
        }
    }

    #[test]
    fn empty_list_is_no_release_not_an_error() {
        let err = parse_latest_release("[]").unwrap_err();
        assert!(matches!(err, UpdateError::NoRelease));
    }

    #[test]
    fn rejects_non_semver_tag() {
        let body = r#"[{"tag_name":"not-a-version","description":"","assets":{"links":[]}}]"#;
        let err = parse_latest_release(body).unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn rejects_invalid_json() {
        let err = parse_latest_release("not json").unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn rejects_json_missing_required_fields() {
        let err = parse_latest_release(r#"[{"description":"x"}]"#).unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn parses_minimal_valid_release_with_no_assets() {
        let body = r#"[{"tag_name":"v2.0.0","description":"","assets":{"links":[]}}]"#;
        let release = parse_latest_release(body).unwrap();
        assert_eq!(release.tag_name, "v2.0.0");
        assert!(release.assets.is_empty());
        // No `_links` field in this minimal body; missing rather than malformed.
        assert_eq!(release.html_url, "");
    }

    #[test]
    fn html_url_comes_from_links_self_not_a_hand_built_string() {
        let body = r#"[{"tag_name":"v2.0.0","description":"","assets":{"links":[]},"_links":{"self":"https://gitlab.example/proj/-/releases/v2.0.0"}}]"#;
        let release = parse_latest_release(body).unwrap();
        assert_eq!(
            release.html_url,
            "https://gitlab.example/proj/-/releases/v2.0.0"
        );
    }

    #[test]
    fn skips_upcoming_release_and_falls_back_to_next_or_no_release() {
        let body = r#"[{"tag_name":"v3.0.0","description":"","upcoming_release":true,"assets":{"links":[]}},{"tag_name":"v2.0.0","description":"","upcoming_release":false,"assets":{"links":[]}}]"#;
        let release = parse_latest_release(body).unwrap();
        assert_eq!(
            release.tag_name, "v2.0.0",
            "upcoming release must be skipped"
        );
    }

    #[test]
    fn only_upcoming_releases_is_no_release() {
        let body = r#"[{"tag_name":"v3.0.0","description":"","upcoming_release":true,"assets":{"links":[]}}]"#;
        let err = parse_latest_release(body).unwrap_err();
        assert!(matches!(err, UpdateError::NoRelease));
    }

    #[test]
    fn from_env_defaults_to_gitlab_when_unset() {
        // SAFETY: single-threaded test, no other test in this module reads/writes this var.
        unsafe { std::env::remove_var(BASE_URL_ENV_VAR) };
        let feed = GitLabReleaseFeed::from_env();
        assert_eq!(feed.base_url, DEFAULT_BASE_URL);
        assert_eq!(feed.project_id, DEFAULT_PROJECT_ID);
    }

    #[test]
    fn from_env_honors_override() {
        // SAFETY: single-threaded test; restores the var afterward.
        unsafe { std::env::set_var(BASE_URL_ENV_VAR, "http://127.0.0.1:9") };
        let feed = GitLabReleaseFeed::from_env();
        assert_eq!(feed.base_url, "http://127.0.0.1:9");
        unsafe { std::env::remove_var(BASE_URL_ENV_VAR) };
    }

    #[test]
    fn releases_url_is_well_formed() {
        let feed = GitLabReleaseFeed::new("https://gitlab.com/api/v4", 84483823);
        assert_eq!(
            feed.releases_url(),
            "https://gitlab.com/api/v4/projects/84483823/releases?order_by=released_at&sort=desc&per_page=1"
        );
    }

    #[test]
    fn nightly_channel_is_rejected_before_any_request() {
        // Base URL points nowhere reachable; if this made a real request it
        // would hang/fail with a transport error instead of Malformed.
        let feed = GitLabReleaseFeed::new("http://127.0.0.1:9", DEFAULT_PROJECT_ID);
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
