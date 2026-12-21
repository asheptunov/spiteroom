//! Rename a source and every catalog frame backed by that file.
use crate::Catalog;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn photo(catalog: &Catalog, path: &Path, stem: &str) -> Result<PathBuf, String> {
    let name = stem.trim();
    if name.is_empty()
        || name.ends_with('.')
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
    {
        return Err("Enter a valid filename without the extension.".into());
    }
    let mut file = std::ffi::OsString::from(name);
    if let Some(ext) = path.extension() {
        file.push(".");
        file.push(ext);
    }
    let dest = path.with_file_name(&file);
    if dest == path {
        return Ok(dest);
    }
    if !fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .is_file()
    {
        return Err("Choose a regular photo file.".into());
    }
    let tx = catalog
        .conn
        .unchecked_transaction()
        .map_err(|e| e.to_string())?;
    let changed=tx.execute("UPDATE assets SET path=?1, filename=?2 WHERE path=?3 AND NOT EXISTS (SELECT 1 FROM assets WHERE path=?1)",rusqlite::params![dest.to_string_lossy(),file.to_string_lossy(),path.to_string_lossy()]).map_err(|e|e.to_string())?;
    if changed == 0 {
        return Err("Check the catalog path or choose another name.".into());
    }
    // Creating a second directory entry fails atomically if another file
    // already occupies the name. Keep the original until the DB commits.
    fs::hard_link(path, &dest).map_err(|e| format!("Could not create the new filename. {e}"))?;
    if let Err(e) = tx.commit() {
        let _ = fs::remove_file(&dest);
        return Err(e.to_string());
    }
    if let Err(e) = fs::remove_file(path) {
        return Err(format!(
            "The catalog now uses the new name. The original link could not be removed. {e}"
        ));
    }
    Ok(dest)
}

#[test]
fn rename_preserves_frames_extension_and_refuses_collisions() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("photo.CR3");
    let taken = dir.path().join("taken.CR3");
    fs::write(&src, b"photo").unwrap();
    fs::write(&taken, b"other").unwrap();
    let db = Catalog::open_in_memory().unwrap();
    db.conn
        .execute_batch("CREATE TEMP TABLE assets (path TEXT, filename TEXT)")
        .unwrap();
    for _ in 0..2 {
        db.conn
            .execute(
                "INSERT INTO assets VALUES (?1,'photo.CR3')",
                [src.to_string_lossy()],
            )
            .unwrap();
    }
    for bad in ["", "..", "../outside", "bad:name", "taken"] {
        assert!(photo(&db, &src, bad).is_err());
    }
    assert_eq!(fs::read(taken).unwrap(), b"other");
    let result = photo(&db, &src, "My photo").unwrap();
    assert_eq!(result, dir.path().join("My photo.CR3"));
    assert!(!src.exists());
    assert_eq!(fs::read(result).unwrap(), b"photo");
    assert_eq!(
        db.conn
            .query_row(
                "SELECT count(*) FROM assets WHERE filename='My photo.CR3'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
}
