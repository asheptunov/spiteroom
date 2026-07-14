//! Update channels.

/// Which release stream to check for updates.
///
/// `Nightly` is a real variant so downstream code (settings persistence in
/// #179, the check UI in #180/#181) can model the choice today, but there is
/// no nightly feed yet (#185) — see [`Channel::is_implemented`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Channel {
    /// Tagged `vX.Y.Z` GitHub Releases, excluding prereleases/drafts.
    #[default]
    Stable,
    /// Not implemented yet (#185): no nightly feed exists.
    Nightly,
}

impl Channel {
    /// Whether this channel has a working feed today. `Nightly` is a known,
    /// named placeholder rather than functional — callers should reject or
    /// disable it in UI until #185 lands.
    pub fn is_implemented(self) -> bool {
        matches!(self, Channel::Stable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_is_implemented() {
        assert!(Channel::Stable.is_implemented());
    }

    #[test]
    fn nightly_is_not_implemented() {
        assert!(!Channel::Nightly.is_implemented());
    }

    #[test]
    fn default_is_stable() {
        assert_eq!(Channel::default(), Channel::Stable);
    }
}
