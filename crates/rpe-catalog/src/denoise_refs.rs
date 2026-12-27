//! Current versions, including hidden photos and inactive alternatives, own denoise results.
//! History and snapshots can regenerate theirs if restored.
use crate::Catalog;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};

impl Catalog {
    /// Cheap invalidation token for background readers of this connection's committed edits.
    pub fn change_count(&self) -> u64 {
        self.conn.total_changes()
    }
}

/// Use a separate read-only connection so a large catalog never stalls the UI.
pub fn enabled(path: &Path) -> crate::Result<Vec<(PathBuf, u32, bool)>> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    read(&conn)
}
fn read(conn: &Connection) -> crate::Result<Vec<(PathBuf, u32, bool)>> {
    let mut stmt=conn.prepare("SELECT DISTINCT a.path, a.frame_index,
        coalesce(json_extract(v.current_develop_json,'$.ai_denoise.recover_detail'),0) FROM develop_versions v
        JOIN assets a ON a.id=v.asset_id WHERE json_extract(v.current_develop_json,'$.ai_denoise.enabled')=1")?;
    let rows = stmt.query_map([], |r| {
        Ok((PathBuf::from(r.get::<_, String>(0)?), r.get(1)?, r.get(2)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[test]
fn denoise_protection_keeps_inactive_enabled_edits_until_the_last_one_is_disabled() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("catalog.db");
    let db = Connection::open(&path).unwrap();
    let cat = Catalog::open_in_memory().unwrap();
    let before = cat.change_count();
    cat.conn
        .execute_batch("CREATE TEMP TABLE marker(id);INSERT INTO marker VALUES(1)")
        .unwrap();
    assert!(cat.change_count() > before);
    db.execute_batch(r#"CREATE TABLE assets(id,path,frame_index); CREATE TABLE develop_versions(asset_id,current_develop_json);
        INSERT INTO assets VALUES(1,'a.raw',2),(2,'b.raw',0);
        INSERT INTO develop_versions VALUES(1,'{}'),(1,'{"ai_denoise":{"enabled":true,"amount":0}}'),(2,'{"ai_denoise":{"enabled":false}}');"#).unwrap();
    assert_eq!(
        enabled(&path).unwrap(),
        vec![(PathBuf::from("a.raw"), 2, false)]
    );
    db.execute("UPDATE develop_versions SET current_develop_json='{}'", [])
        .unwrap();
    assert!(enabled(&path).unwrap().is_empty());
}

#[test]
fn denoise_protection_distinguishes_two_reconstructions_of_one_frame() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        r#"CREATE TABLE assets(id,path,frame_index);
        CREATE TABLE develop_versions(asset_id,current_develop_json);
        INSERT INTO assets VALUES(1,'a.raw',3);
        INSERT INTO develop_versions VALUES
        (1,'{"ai_denoise":{"enabled":true}}'),
        (1,'{"ai_denoise":{"enabled":true,"recover_detail":true}}');"#,
    )
    .unwrap();
    let mut refs = read(&conn).unwrap();
    refs.sort();
    assert_eq!(
        refs,
        vec![
            (PathBuf::from("a.raw"), 3, false),
            (PathBuf::from("a.raw"), 3, true)
        ]
    );
}
