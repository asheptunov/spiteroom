//! Candidate identity and deterministic path matching.

use std::path::{Path, PathBuf};

use crate::file_ops::FileIdentity;

#[derive(Clone)]
pub(super) struct Candidate {
    pub(super) path: PathBuf,
    pub(super) identity: FileIdentity,
}

impl Candidate {
    pub(super) fn hash(&self) -> Option<&str> {
        self.identity.sha256()
    }

    /// Re-read the candidate so a worker applies only the current bytes.
    pub(super) fn matches_hash(&self, expected: &str) -> bool {
        FileIdentity::read_with_hash(&self.path)
            .ok()
            .is_some_and(|current| current.sha256() == Some(expected))
    }
}

/// The match whose name, then folder, then parent folder and so on agree with
/// `old` for longest. `None` if no name matches or the best is a tie.
pub(super) fn closest<'a>(old: &Path, matches: &'a [Candidate]) -> Option<&'a Candidate> {
    let shared = |path: &Path| {
        let ends = old.components().rev().zip(path.components().rev());
        ends.take_while(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
            .count()
    };
    let best = matches.iter().map(|m| shared(&m.path)).max()?;
    let mut top = matches.iter().filter(|m| shared(&m.path) == best);
    let only = top.next()?;
    (best > 0 && top.next().is_none()).then_some(only)
}
