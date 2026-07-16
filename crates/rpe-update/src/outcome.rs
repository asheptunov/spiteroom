//! Classifying a fetched [`Release`] against the running build's [`Version`]
//! — the decision an update check exists to make. Headless so it's testable
//! here and reusable by any consumer (the GUI's manual check in #180, a
//! future auto-check in #181, or a CLI), rather than living in the GUI layer.

use crate::feed::Release;
use crate::version::Version;

/// The result of checking a [`Release`] against the running build's
/// [`Version`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// The running build is on the latest release.
    UpToDate,
    /// A newer release exists.
    Available {
        version: Version,
        /// The release's page on the feed's host.
        html_url: String,
        /// Release notes body (Markdown), possibly empty.
        notes: String,
    },
    /// The release couldn't be classified: its tag isn't a valid `vX.Y.Z`
    /// version this crate understands.
    Malformed(String),
}

/// Classifies `release` against `current`: [`UpdateOutcome::Available`] if
/// its tag parses to a newer [`Version`], [`UpdateOutcome::UpToDate`]
/// otherwise, or [`UpdateOutcome::Malformed`] if the tag doesn't parse (a
/// [`crate::feed::ReleaseFeed`] impl should already reject this before
/// returning, but a caller-supplied fake could still produce one).
pub fn check_for_update(current: Version, release: Release) -> UpdateOutcome {
    let Some(latest) = Version::parse_tag(&release.tag_name) else {
        return UpdateOutcome::Malformed(format!(
            "release tag {:?} is not a valid version",
            release.tag_name
        ));
    };
    if latest.is_newer_than(current) {
        UpdateOutcome::Available {
            version: latest,
            html_url: release.html_url,
            notes: release.body,
        }
    } else {
        UpdateOutcome::UpToDate
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::sample_release as release;

    #[test]
    fn reports_up_to_date_when_not_newer() {
        let current = Version::parse_tag("v1.0.0").unwrap();
        let outcome = check_for_update(current, release("v1.0.0"));
        assert_eq!(outcome, UpdateOutcome::UpToDate);
    }

    #[test]
    fn reports_up_to_date_when_current_is_newer() {
        let current = Version::parse_tag("v2.0.0").unwrap();
        let outcome = check_for_update(current, release("v1.0.0"));
        assert_eq!(outcome, UpdateOutcome::UpToDate);
    }

    #[test]
    fn reports_available_when_newer() {
        let current = Version::parse_tag("v1.0.0").unwrap();
        let outcome = check_for_update(current, release("v1.2.0"));
        match outcome {
            UpdateOutcome::Available {
                version,
                html_url,
                notes,
            } => {
                assert_eq!(version.to_string(), "1.2.0");
                assert!(html_url.contains("v1.2.0"));
                assert_eq!(notes, "release notes");
            }
            other => panic!("expected Available, got {other:?}"),
        }
    }

    #[test]
    fn reports_malformed_on_unparseable_tag() {
        let current = Version::parse_tag("v1.0.0").unwrap();
        let outcome = check_for_update(current, release("not-a-version"));
        assert!(matches!(outcome, UpdateOutcome::Malformed(_)));
    }
}
