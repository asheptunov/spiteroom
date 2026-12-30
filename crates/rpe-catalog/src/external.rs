//! Noticing changes that another program made to an open catalog.
use crate::{Catalog, Result};
use std::path::{Path, PathBuf};

/// A number that changes whenever another connection saves to this catalog.
/// Changes made through `catalog` itself leave it as it was.
pub fn change_token(catalog: &Catalog) -> Result<i64> {
    Ok(catalog
        .conn
        .query_row("PRAGMA data_version", [], |r| r.get(0))?)
}

/// Where an agent keeps its records for a catalog. It exists only once an agent
/// has worked on that catalog.
pub fn agent_folder(catalog: &Path) -> PathBuf {
    let mut name = catalog.as_os_str().to_owned();
    name.push(".agent");
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_moves_only_for_changes_made_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photos.rpedb");
        let mine = Catalog::open(&path).unwrap();
        let theirs = crate::management::connect(&path).unwrap();
        let start = change_token(&mine).unwrap();
        crate::collections::create(&mine, "Mine", &[]).unwrap();
        assert_eq!(change_token(&mine).unwrap(), start);
        crate::collections::create(&theirs, "Theirs", &[]).unwrap();
        assert_ne!(change_token(&mine).unwrap(), start);
    }
}
