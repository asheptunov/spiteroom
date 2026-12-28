//! A shoot is a collection with a persistent set of local capture-time ranges.
//! Ranges terminate at midnight or at the next explicit split, whichever comes first.
use crate::{AssetId, Catalog, Result};
use rusqlite::{params, Connection, OptionalExtension};

pub fn day(ts: &str) -> Option<&str> {
    let date = ts.get(..10)?;
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    (date.as_bytes().iter().enumerate().all(|(i, b)| {
        if i == 4 || i == 7 {
            *b == b'-'
        } else {
            b.is_ascii_digit()
        }
    }))
    .then_some(date)
}
pub fn stamp(ts: &str) -> Option<&str> {
    let s = ts.get(..19)?;
    day(s)?;
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok()?;
    Some(s)
}
/// Snapshot existing ranges for preview. Loaded once when Import opens.
#[derive(Default)]
pub struct Preview(std::collections::BTreeMap<String, String>);
impl Preview {
    pub fn load(c: &Catalog) -> Result<Self> {
        if !crate::organization::enabled(&c.conn)? {
            return Ok(Self::default());
        }
        let mut stmt = c.conn.prepare(
            "SELECT boundary,name FROM shoot_ranges JOIN collections ON id=collection_id",
        )?;
        let ranges = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self(ranges))
    }
    /// The same local day and inclusive boundary rule as assignment.
    pub fn existing(&self, ts: &str) -> Option<&str> {
        let date = ts.get(..10)?;
        self.0
            .range::<str, _>((
                std::ops::Bound::Included(date),
                std::ops::Bound::Included(ts),
            ))
            .next_back()
            .map(|(_, name)| name.as_str())
    }
}
fn new_range(db: &Connection, start: &str, label: &str) -> Result<i64> {
    let mut name = format!("Shoot · {label}");
    let mut n = 1;
    while db.execute(
        "INSERT INTO collections(name) VALUES(?) ON CONFLICT(name) DO NOTHING",
        [&name],
    )? == 0
    {
        n += 1;
        name = format!("Shoot · {label} ({n})");
    }
    let id = db.last_insert_rowid();
    db.execute("INSERT INTO shoot_ranges VALUES(?1,?2)", params![start, id])?;
    Ok(id)
}
pub(crate) fn assign(db: &Connection, id: AssetId, time: Option<&str>) -> Result<bool> {
    let Some(ts) = time.and_then(stamp) else {
        return Ok(false);
    };
    let date = &ts[..10];
    let found=db.query_row("SELECT collection_id FROM shoot_ranges WHERE boundary>=?1 AND boundary<=?2 ORDER BY boundary DESC LIMIT 1",[date,ts],|r|r.get(0)).optional()?;
    let group = match found {
        Some(i) => i,
        None => new_range(db, &format!("{date}T00:00:00"), date)?,
    };
    db.execute(
        "INSERT OR IGNORE INTO collection_assets VALUES(?1,?2)",
        params![group, id],
    )?;
    Ok(true)
}
/// Explicitly organize an existing selection. Never reassign a manual decision.
pub fn group(c: &Catalog, ids: &[AssetId]) -> Result<usize> {
    let tx = c.conn.unchecked_transaction()?;
    crate::organization::install(&tx, c.path())?;
    let mut added = 0;
    for id in ids {
        let ts:Option<String>=tx.query_row("SELECT captured_at FROM assets WHERE id=?1 AND NOT EXISTS(
            SELECT 1 FROM collection_assets JOIN shoot_ranges USING(collection_id) WHERE asset_id=?1)",[id],|r|r.get(0)).optional()?.flatten();
        added += usize::from(assign(&tx, *id, ts.as_deref())?);
    }
    if added > 0 {
        tx.commit()?;
    }
    Ok(added)
}
pub fn split(c: &Catalog, source: i64, first: AssetId) -> Result<i64> {
    let tx = c.conn.unchecked_transaction()?;
    let time:String=tx.query_row("SELECT captured_at FROM assets JOIN collection_assets ON id=asset_id WHERE collection_id=?1 AND id=?2",params![source,first],|r|r.get(0))?;
    let ts =
        stamp(&time).ok_or_else(|| std::io::Error::other("Choose a photo with a capture time."))?;
    let start:String=tx.query_row("SELECT boundary FROM shoot_ranges WHERE boundary<=?1 AND boundary>=?2 AND collection_id=?3 ORDER BY boundary DESC LIMIT 1",params![ts,&ts[..10],source],|r|r.get(0))?;
    let end: Option<String> = tx.query_row(
        "SELECT min(boundary) FROM shoot_ranges WHERE boundary>?1",
        [&start],
        |r| r.get(0),
    )?;
    let before:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM assets JOIN collection_assets ON id=asset_id WHERE collection_id=?1 AND captured_at>=?2 AND captured_at<?3)",params![source,start,ts],|r|r.get(0))?;
    if !before {
        return Err(
            std::io::Error::other("Choose a later capture time to split this shoot.").into(),
        );
    }
    let dest = new_range(&tx, ts, &ts[..16].replace('T', " "))?;
    tx.execute("UPDATE collection_assets SET collection_id=?1 WHERE collection_id=?2 AND asset_id IN
        (SELECT id FROM assets WHERE captured_at>=?3 AND (?4 IS NULL OR captured_at<?4) AND substr(captured_at,1,10)=?5)",params![dest,source,ts,end,&ts[..10]])?;
    tx.commit()?;
    Ok(dest)
}
pub fn merge(c: &Catalog, source: i64, target: i64) -> Result<()> {
    let tx = c.conn.unchecked_transaction()?;
    let count: i64 = tx.query_row(
        "SELECT count(DISTINCT collection_id) FROM shoot_ranges WHERE collection_id IN (?1,?2)",
        params![source, target],
        |r| r.get(0),
    )?;
    if count != 2 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    tx.execute("INSERT OR IGNORE INTO collection_assets SELECT ?1,asset_id FROM collection_assets WHERE collection_id=?2",params![target,source])?;
    tx.execute(
        "UPDATE shoot_ranges SET collection_id=?1 WHERE collection_id=?2",
        params![target, source],
    )?;
    // Coalesce neighboring ranges. Otherwise splitting again at the old
    // boundary fails, or a new split ends at an invisible boundary.
    tx.execute(
        "DELETE FROM shoot_ranges WHERE boundary IN (
           SELECT boundary FROM (
             SELECT boundary, collection_id,
                    lag(collection_id) OVER (
                        PARTITION BY substr(boundary,1,10) ORDER BY boundary
                    ) AS previous
             FROM shoot_ranges
           ) WHERE collection_id=?1 AND previous=?1
         )",
        [target],
    )?;
    tx.execute("DELETE FROM collections WHERE id=?", [source])?;
    tx.commit()?;
    Ok(())
}
