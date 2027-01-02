//! File-family planning for hosts that own a private original directory.
use super::{sidecar::Folders, Problem};
use std::path::{Path, PathBuf};

/// Keep the original extension and apply the same cross-platform name rules as
/// desktop rename. Returns a single filename.
pub fn filename(path: &Path, stem: &str) -> Result<String, Problem> {
    let request = super::Request::with_stem(path, stem)?;
    if crate::file_ops::is_partial_name(std::ffi::OsStr::new(&request.name)) {
        return Err(Problem::InvalidName);
    }
    Ok(request.name)
}

/// Plan a rename of one RAW and its conventional XMP sidecars. This is only
/// suitable for a private directory that contains precisely this file family.
/// The host is responsible for verification, exclusive publication and replay.
pub fn family(path: &Path, stem: &str) -> Result<Vec<(PathBuf, PathBuf)>, Problem> {
    let directory = path.parent().ok_or(Problem::InvalidName)?;
    let old = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(Problem::InvalidName)?;
    let new = filename(path, stem)?;
    let mut files = vec![(path.to_owned(), directory.join(&new))];
    for (from, to) in Folders::default()
        .sidecars(directory, old)
        .renamed(old, &new)?
    {
        files.push((directory.join(from), directory.join(to)));
    }
    Ok(files)
}

/// Verify that a referenced-container relink can update every frame atomically.
/// The host authorizes both paths and verifies the destination file's content.
fn validate(catalog: &crate::Catalog, hash: &str, old: &Path, new: &Path) -> Result<bool, Problem> {
    let new_path = new.to_str().ok_or(Problem::InvalidName)?;
    let old_path = old.to_str().ok_or(Problem::InvalidName)?;
    let db = &catalog.conn;
    let remaining: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM assets WHERE path=? AND content_hash=?)",
        rusqlite::params![old_path, hash],
        |row| row.get(0),
    )?;
    if !remaining || old == new {
        return Ok(false);
    }
    let conflict: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM assets WHERE path=?)",
        [new_path],
        |row| row.get(0),
    )?;
    if conflict {
        return Err(Problem::CatalogConflict(super::problem::name(new)));
    }
    if db.table_exists(None, "managed_files")? {
        let managed: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM managed_files JOIN assets ON assets.id=asset_id WHERE path=? AND content_hash=?)",
            rusqlite::params![old_path, hash], |row| row.get(0),
        )?;
        if managed {
            return Err(Problem::Failed(
                "This original belongs to another library.".into(),
            ));
        }
    }
    Ok(true)
}

pub fn check_relink(
    catalog: &crate::Catalog,
    hash: &str,
    old: &Path,
    new: &Path,
) -> Result<(), Problem> {
    validate(catalog, hash, old, new).map(|_| ())
}

/// Relink every frame of the same referenced container in one transaction.
/// Other catalog locations of identical files are retained. Replaying an
/// already committed rename is a no-op.
pub fn relink_container(
    catalog: &crate::Catalog,
    hash: &str,
    old: &Path,
    new: &Path,
) -> Result<(), Problem> {
    let identity = crate::file_ops::FileIdentity::read_with_hash(new)
        .map_err(|error| Problem::Failed(error.to_string()))?;
    if identity.sha256() != Some(hash) {
        return Err(Problem::ChangedSinceImport(super::problem::name(new)));
    }
    let tx = super::settle::lock(catalog)?;
    if !validate(catalog, hash, old, new)? {
        return Ok(());
    }
    tx.execute(
        "UPDATE assets SET path=?, filename=?, missing=0 WHERE path=? AND content_hash=?",
        rusqlite::params![
            new.to_string_lossy(),
            super::problem::name(new),
            old.to_string_lossy(),
            hash
        ],
    )?;
    tx.commit()?;
    Ok(())
}

/// Stored paths of all catalogued frames with this content identity, including
/// hidden frames. Callers can recognize their own private bindings by suffix.
pub fn paths_for_hash(catalog: &crate::Catalog, hash: &str) -> Result<Vec<PathBuf>, Problem> {
    let mut query = catalog
        .conn
        .prepare("SELECT DISTINCT path FROM assets WHERE content_hash=?")?;
    let paths = query
        .query_map([hash], |row| row.get::<_, String>(0).map(PathBuf::from))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(paths)
}
