//! Parsing and comparing release tags.
//!
//! Release tags are strictly `vX.Y.Z` — enforced at tag-push time by
//! `.github/workflows/release.yml`, which rejects any other tag shape before
//! it ever reaches this crate. Prerelease/nightly-style versions (e.g.
//! `v1.2.3-beta.1`) are out of scope here; that's #185 (nightly channel).

use std::fmt;

/// A parsed `X.Y.Z` version, as found in a `vX.Y.Z` release tag or in
/// `CARGO_PKG_VERSION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// Parses a strict `vX.Y.Z` tag (leading `v` required, exactly three
    /// numeric components, no prerelease/build suffix).
    ///
    /// Returns `None` rather than an error type of its own: callers treat an
    /// unparseable tag as "not a version we understand" and fold it into
    /// [`crate::error::UpdateError::Malformed`] with the original string for
    /// context, rather than this module owning feed-shaped error semantics.
    pub fn parse_tag(tag: &str) -> Option<Version> {
        let rest = tag.strip_prefix('v')?;
        Self::parse_plain(rest)
    }

    /// Parses a plain `X.Y.Z` string (no `v` prefix), as used by
    /// `CARGO_PKG_VERSION` and the workflow's manual-dispatch input.
    pub fn parse_plain(s: &str) -> Option<Version> {
        let mut parts = s.split('.');
        let major = parts.next()?;
        let minor = parts.next()?;
        let patch = parts.next()?;
        if parts.next().is_some() {
            return None; // extra components, e.g. a prerelease suffix
        }
        Some(Version {
            major: parse_component(major)?,
            minor: parse_component(minor)?,
            patch: parse_component(patch)?,
        })
    }

    /// The version of the running build, from `CARGO_PKG_VERSION`.
    pub fn current() -> Version {
        Self::parse_plain(env!("CARGO_PKG_VERSION"))
            .expect("CARGO_PKG_VERSION must be a plain X.Y.Z version")
    }

    /// Whether `self` is a newer release than `other`.
    pub fn is_newer_than(self, other: Version) -> bool {
        self > other
    }
}

/// Rejects leading `+`/`-` and internal whitespace that `u64::from_str` would
/// otherwise silently accept (e.g. `" 1"`, `"+1"`), and rejects empty
/// components (`"1..2"`) that `str::parse` would reject anyway but we want a
/// single obvious place for the rule.
fn parse_component(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use super::*;

    #[test]
    fn parses_valid_tag() {
        assert_eq!(
            Version::parse_tag("v1.2.3"),
            Some(Version {
                major: 1,
                minor: 2,
                patch: 3
            })
        );
    }

    #[test]
    fn parses_plain_version() {
        assert_eq!(
            Version::parse_plain("0.1.0"),
            Some(Version {
                major: 0,
                minor: 1,
                patch: 0
            })
        );
    }

    #[test]
    fn current_matches_cargo_pkg_version() {
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn display_round_trips_plain_form() {
        let v = Version::parse_tag("v10.20.30").unwrap();
        assert_eq!(v.to_string(), "10.20.30");
    }

    // Table-driven: (input, expected) for rejected tag shapes.
    #[test]
    fn rejects_malformed_tags() {
        let cases: &[&str] = &[
            "1.2.3",       // missing leading v
            "v1.2",        // too few components
            "v1.2.3.4",    // too many components
            "v1.2.3-beta", // prerelease suffix — #185's problem
            "v1.2.x",      // non-numeric component
            "V1.2.3",      // wrong case prefix
            "v1.2.-3",     // negative-looking component
            "v.1.2.3",     // empty first component
            "v1..3",       // empty middle component
            "",
            "v",
        ];
        for tag in cases {
            assert!(
                Version::parse_tag(tag).is_none(),
                "expected {tag:?} to be rejected"
            );
        }
    }

    // Table-driven version-compare cases: (a, b, expected Ordering of a.cmp(b)).
    #[test]
    fn compares_versions_table() {
        let cases: &[(&str, &str, Ordering)] = &[
            ("v1.0.0", "v1.0.0", Ordering::Equal),
            ("v1.0.1", "v1.0.0", Ordering::Greater),
            ("v1.1.0", "v1.0.9", Ordering::Greater),
            ("v2.0.0", "v1.9.9", Ordering::Greater),
            ("v1.0.0", "v1.0.1", Ordering::Less),
            ("v0.1.0", "v0.2.0", Ordering::Less),
            ("v1.2.3", "v1.2.30", Ordering::Less), // numeric, not lexicographic
            ("v1.10.0", "v1.9.0", Ordering::Greater),
        ];
        for (a, b, expected) in cases {
            let va = Version::parse_tag(a).unwrap();
            let vb = Version::parse_tag(b).unwrap();
            assert_eq!(va.cmp(&vb), *expected, "{a} vs {b}");
        }
    }

    #[test]
    fn is_newer_than_matches_ordering() {
        let newer = Version::parse_tag("v1.2.0").unwrap();
        let older = Version::parse_tag("v1.1.0").unwrap();
        assert!(newer.is_newer_than(older));
        assert!(!older.is_newer_than(newer));
        assert!(!newer.is_newer_than(newer));
    }
}
