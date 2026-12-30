//! Membership follows asset identity through moves and relinking.
use crate::{AssetId, Catalog, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

pub(crate) fn install(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute_batch("
    CREATE TABLE IF NOT EXISTS collections(
        id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK(length(trim(name))>0));
    CREATE TABLE IF NOT EXISTS collection_assets(
        collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
        asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
        PRIMARY KEY(collection_id,asset_id)) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS collection_by_asset ON collection_assets(asset_id);
    CREATE TABLE IF NOT EXISTS collection_aliases(
        source TEXT PRIMARY KEY, name TEXT NOT NULL CHECK(length(trim(name))>0));
    CREATE TABLE IF NOT EXISTS collection_migration(version INTEGER PRIMARY KEY);")?;
    tx.commit()?;
    Ok(())
}
#[derive(Default, Debug, PartialEq)]
pub struct Collections {
    pub shoots: BTreeSet<i64>,
    pub groups: BTreeMap<i64, (String, BTreeSet<AssetId>)>,
    pub aliases: BTreeMap<String, String>,
}

pub fn list(catalog: &Catalog) -> Result<Collections> {
    let db = &catalog.conn;
    let mut out = Collections {
        shoots: if crate::organization::enabled(db)? {
            db.prepare("SELECT DISTINCT collection_id FROM shoot_ranges")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        } else {
            BTreeSet::new()
        },
        ..Default::default()
    };
    let mut stmt=db.prepare("SELECT c.id,c.name,m.asset_id FROM collections c LEFT JOIN collection_assets m ON c.id=m.collection_id")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        let group = match out.groups.entry(id) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert((row.get(1)?, BTreeSet::new()))
            }
        };
        if let Some(asset) = row.get::<_, Option<i64>>(2)? {
            group.1.insert(asset);
        }
    }
    out.aliases = db
        .prepare("SELECT source,name FROM collection_aliases")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(out)
}
fn insert(db: &Connection, name: &str) -> Result<i64> {
    db.execute("INSERT INTO collections(name) VALUES (?1)", [name.trim()])?;
    Ok(db.last_insert_rowid())
}
fn members(db: &Connection, group: i64, ids: &[AssetId]) -> Result<()> {
    let mut stmt =
        db.prepare("INSERT INTO collection_assets VALUES (?1,?2) ON CONFLICT DO NOTHING")?;
    for id in ids {
        stmt.execute(params![group, id])?;
    }
    Ok(())
}
pub fn create(catalog: &Catalog, name: &str, ids: &[AssetId]) -> Result<i64> {
    let tx = catalog.conn.unchecked_transaction()?;
    let id = insert(&tx, name)?;
    members(&tx, id, ids)?;
    tx.commit()?;
    Ok(id)
}
pub fn add(catalog: &Catalog, id: i64, ids: &[AssetId]) -> Result<()> {
    let tx = catalog.conn.unchecked_transaction()?;
    members(&tx, id, ids)?;
    tx.commit()?;
    Ok(())
}
/// Take photos out of a collection. The photos stay in the catalog.
pub fn remove(catalog: &Catalog, id: i64, ids: &[AssetId]) -> Result<()> {
    let tx = catalog.conn.unchecked_transaction()?;
    {
        let mut stmt =
            tx.prepare("DELETE FROM collection_assets WHERE collection_id=?1 AND asset_id=?2")?;
        for asset in ids {
            stmt.execute(params![id, asset])?;
        }
    }
    tx.commit()?;
    Ok(())
}
pub fn rename(catalog: &Catalog, id: i64, name: &str) -> Result<()> {
    if catalog.conn.execute(
        "UPDATE collections SET name=?1 WHERE id=?2",
        params![name.trim(), id],
    )? == 0
    {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    Ok(())
}
pub fn alias(catalog: &Catalog, key: &str, name: &str) -> Result<()> {
    catalog.conn.execute("INSERT INTO collection_aliases VALUES (?1,?2) ON CONFLICT(source) DO UPDATE SET name=excluded.name",params![key,name.trim()])?;
    Ok(())
}
/// Import only once and only into an empty collection store. A reused path
/// must never grant a new file membership just because SQLite reused an ID.
pub fn migrate(
    catalog: &Catalog,
    groups: &[(String, BTreeMap<i64, PathBuf>)],
    aliases: &BTreeMap<String, String>,
) -> Result<usize> {
    let tx = catalog.conn.unchecked_transaction()?;
    if tx.query_row("SELECT EXISTS(SELECT 1 FROM collection_migration UNION ALL SELECT 1 FROM collections UNION ALL SELECT 1 FROM collection_aliases)",[],|r|r.get::<_,bool>(0))? {return Ok(0)}
    let mut skipped = 0;
    for (name, items) in groups {
        let group = insert(&tx, name)?;
        let mut lookup = tx.prepare("SELECT path FROM assets WHERE id=?1")?;
        let mut ids = Vec::new();
        for (&id, path) in items {
            let current = lookup
                .query_row([id], |r| r.get::<_, String>(0))
                .optional()?;
            if current.map(PathBuf::from).as_ref() == Some(path) {
                ids.push(id)
            } else {
                skipped += 1;
            }
        }
        members(&tx, group, &ids)?;
    }
    for (key, name) in aliases {
        tx.execute(
            "INSERT INTO collection_aliases VALUES (?1,?2)",
            params![key, name],
        )?;
    }
    tx.execute("INSERT INTO collection_migration VALUES (1)", [])?;
    tx.commit()?;
    Ok(skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{restore_backup, BackupReason};

    #[test]
    fn migrate_relink_move_restore_and_remove() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("old.rpedb");
        let cat = Catalog::open(&path)?;
        cat.conn.execute_batch("DROP TABLE collection_assets; DROP TABLE collections; DROP TABLE collection_aliases; DROP TABLE collection_migration;PRAGMA user_version=7;
        INSERT INTO assets(id,path,filename,content_hash,file_size,imported_at,metadata_json)
        VALUES(1,'a.jpg','a.jpg','a',1,'now','{}'),(2,'b.jpg','b.jpg','b',1,'now','{}');")?;
        drop(cat);
        let (cat, report) = Catalog::open_with_report(&path)?;
        assert_eq!(report.migrated_from, Some(7));
        assert!(report.premigration_backup.unwrap().path.exists());
        let old = [(
            "Travel".into(),
            BTreeMap::from([(1, "a.jpg".into()), (2, "unrelated.jpg".into())]),
        )];
        let aliases = BTreeMap::from([("Untracked".into(), "Film".into())]);
        assert_eq!(migrate(&cat, &old, &aliases)?, 1);
        assert_eq!(list(&cat)?.groups[&1].1, BTreeSet::from([1]));
        assert_eq!(list(&cat)?.aliases, aliases);
        rename(&cat, 1, "Trip")?;
        assert!(rename(&cat, 54, "Unknown").is_err());
        alias(&cat, "Untracked", "Backlog")?;
        assert_eq!(migrate(&cat, &old, &aliases)?, 0);
        let group = create(&cat, "Empty", &[])?;
        assert!(create(&cat, "empty", &[]).is_err());
        assert!(create(&cat, "Invalid", &[98]).is_err());
        assert!(add(&cat, group, &[2, 98]).is_err());
        add(&cat, group, &[1, 2])?;
        remove(&cat, group, &[2, 98])?;
        assert_eq!(list(&cat)?.groups[&group].1, BTreeSet::from([1]));
        remove(&cat, group, &[1])?;
        add(&cat, 1, &[1, 2, 2])?;
        cat.relink_path(1, std::path::Path::new("new.jpg"))?;
        let saved = list(&cat)?;
        assert_eq!(saved.groups.len(), 2);
        assert_eq!(saved.groups[&1], ("Trip".into(), BTreeSet::from([1, 2])));
        assert!(saved.groups[&group].1.is_empty());
        assert_eq!(saved.aliases["Untracked"], "Backlog");
        let backup = cat.backup(BackupReason::Manual)?;
        drop(cat);
        let moved = dir.path().join("new.rpedb");
        std::fs::rename(path, &moved)?;
        let cat = Catalog::open(&moved)?;
        assert_eq!(list(&cat)?, saved);
        cat.conn.execute("DELETE FROM assets WHERE id=1", [])?;
        assert_eq!(list(&cat)?.groups[&1].1, BTreeSet::from([2]));
        drop(cat);
        restore_backup(&moved, &backup.path)?;
        assert_eq!(list(&Catalog::open(&moved)?)?, saved);
        Ok(())
    }
}
