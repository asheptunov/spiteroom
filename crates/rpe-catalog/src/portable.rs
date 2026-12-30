//! Opaque identities for organized libraries. Rowids, filesystem paths and
//! file hashes all serve other purposes and can change or be shared.
use crate::{Catalog, Result};
use rusqlite::{params, Connection, OptionalExtension};

pub(crate) fn install(db: &Connection) -> Result<()> {
    // A trial catalog could have reached format 10 without any V2 edit.
    let used_v2 = if db.table_exists(None, "import_defaults")? {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM develop_versions WHERE json_extract(current_develop_json,'$.process_version')='v2')
             OR EXISTS(SELECT 1 FROM develop_history WHERE json_extract(develop_json,'$.process_version')='v2')
             OR EXISTS(SELECT 1 FROM develop_snapshots WHERE json_extract(develop_json,'$.process_version')='v2')",
            [], |r| r.get::<_,bool>(0))?
    } else {
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))? >= 9
    };
    db.execute_batch("CREATE TABLE library_identity(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1), uid TEXT NOT NULL, used_v2 INTEGER NOT NULL)")?;
    db.execute(
        "INSERT INTO library_identity VALUES(1,lower(hex(randomblob(16))),?)",
        [used_v2],
    )?;
    // Install these in the same transaction as the initial backfill. Triggers
    // cover every insert path (including copies) without changing local joins.
    for table in ["assets", "develop_versions", "collections"] {
        db.execute_batch(&format!(
            "
            CREATE TABLE {table}_identity(
                id INTEGER PRIMARY KEY REFERENCES {table}(id) ON DELETE CASCADE,
                uid TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))));
            INSERT INTO {table}_identity(id) SELECT id FROM {table};
            CREATE TRIGGER identify_{table} AFTER INSERT ON {table}
                BEGIN INSERT INTO {table}_identity(id) VALUES(NEW.id); END;"
        ))?;
    }
    db.execute_batch("CREATE TABLE shoot_redirects(
        source TEXT PRIMARY KEY, target INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE);
        CREATE INDEX redirects_by_target ON shoot_redirects(target);")?;
    Ok(())
}

/// Flatten chains on merge so a delayed reference still selects the survivor,
/// even after SQLite has reused a deleted collection's local rowid.
pub(crate) fn redirect(db: &Connection, source: i64, target: i64) -> Result<()> {
    db.execute(
        "UPDATE shoot_redirects SET target=?2 WHERE target=?1",
        params![source, target],
    )?;
    db.execute(
        "INSERT INTO shoot_redirects SELECT uid,?2 FROM collections_identity WHERE id=?1",
        params![source, target],
    )?;
    Ok(())
}

#[derive(Clone, Copy, Debug)]
pub enum Entity {
    Library,
    Photo(crate::AssetId),
    Version(i64),
    Collection(i64),
}

/// A lookup never opts an existing catalog into the new format.
pub fn identity(c: &Catalog, entity: Entity) -> Result<Option<String>> {
    if !crate::organization::enabled(&c.conn)? {
        return Ok(None);
    }
    let (sql, id) = match entity {
        Entity::Library => ("SELECT uid FROM library_identity WHERE singleton=?", 1),
        Entity::Photo(id) => ("SELECT uid FROM assets_identity WHERE id=?", id),
        Entity::Version(id) => ("SELECT uid FROM develop_versions_identity WHERE id=?", id),
        Entity::Collection(id) => ("SELECT uid FROM collections_identity WHERE id=?", id),
    };
    Ok(c.conn.query_row(sql, [id], |r| r.get(0)).optional()?)
}

pub fn collection(c: &Catalog, uid: &str) -> Result<Option<i64>> {
    if !crate::organization::enabled(&c.conn)? {
        return Ok(None);
    }
    Ok(c.conn
        .query_row(
            "SELECT id FROM collections_identity WHERE uid=?1
        UNION ALL SELECT target FROM shoot_redirects WHERE source=?1",
            [uid],
            |r| r.get(0),
        )
        .optional()?)
}
