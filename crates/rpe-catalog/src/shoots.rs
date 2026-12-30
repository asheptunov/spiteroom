//! Cluster consecutive captures on one of two timelines. Never guess a zone.
use crate::{AssetId, Catalog, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeMap;
pub const DEFAULT_GAP_MINUTES: u16 = 120;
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

    instant(ts)?;
    Some(ts)
}
// Keep floating camera times separate from absolute instants even at the limits
// of the EXIF year field. UTC differences handle overnight travel and DST.
pub fn instant(ts: &str) -> Option<i64> {
    day(ts)?;
    if ts.len() == 19 {
        Some(
            chrono::NaiveDateTime::parse_from_str(ts, "%Y-%m-%dT%H:%M:%S")
                .ok()?
                .and_utc()
                .timestamp(),
        )
    } else {
        Some(chrono::DateTime::parse_from_rfc3339(ts).ok()?.timestamp() + 1_000_000_000_000)
    }
}
pub fn separated(a: i64, b: i64, minutes: u16) -> bool {
    a.abs_diff(b) > u64::from(minutes) * 60
}

// The first 0.7 prototype only stored day ranges. Preserve its assignments
// and custom names, and index the actual member times once on first write.
pub(crate) fn install(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS shoot_cuts(t INTEGER PRIMARY KEY, collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE)")?;
    if db.table_exists(None, "shoot_clock")? {
        return Ok(());
    }
    db.execute_batch("
 CREATE TABLE shoot_clock(asset_id INTEGER PRIMARY KEY, collection_id INTEGER NOT NULL, t INTEGER NOT NULL,
 FOREIGN KEY(collection_id,asset_id) REFERENCES collection_assets(collection_id,asset_id) ON UPDATE CASCADE ON DELETE CASCADE);
 CREATE INDEX clock_order ON shoot_clock(t);
 CREATE INDEX clock_group ON shoot_clock(collection_id,t);
 CREATE TABLE fixed_shoot(id INTEGER PRIMARY KEY REFERENCES collections(id) ON DELETE CASCADE);
 INSERT OR IGNORE INTO fixed_shoot SELECT collection_id FROM shoot_ranges;
 CREATE TRIGGER protect_named AFTER UPDATE OF name ON collections WHEN EXISTS(SELECT 1 FROM shoot_ranges WHERE collection_id=NEW.id)
 BEGIN INSERT OR IGNORE INTO fixed_shoot VALUES(NEW.id); END;")?;
    let mut q=db.prepare("SELECT asset_id,collection_id,captured_at FROM collection_assets JOIN assets ON id=asset_id WHERE collection_id IN (SELECT collection_id FROM shoot_ranges)")?;
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        if let Some(t) = row
            .get::<_, Option<String>>(2)?
            .as_deref()
            .and_then(instant)
        {
            db.execute(
                "INSERT OR IGNORE INTO shoot_clock VALUES(?,?,?)",
                params![row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, t],
            )?;
        }
    }
    Ok(())
}

#[derive(Default)]
pub struct Preview(BTreeMap<i64, String>, std::collections::BTreeSet<i64>);
impl Preview {
    pub fn load(c: &Catalog) -> Result<Self> {
        if !crate::organization::enabled(&c.conn)? {
            return Ok(Self::default());
        }
        let mut q=c.conn.prepare("SELECT captured_at,name FROM collection_assets JOIN assets a ON a.id=asset_id JOIN collections c ON collection_id=c.id WHERE collection_id IN (SELECT collection_id FROM shoot_ranges)")?;
        let mut rows = q.query([])?;
        let mut result = Self::default();
        while let Some(r) = rows.next()? {
            if let Some(t) = r.get::<_, Option<String>>(0)?.as_deref().and_then(instant) {
                result.0.insert(t, r.get(1)?);
            }
        }
        if c.conn.table_exists(None, "shoot_cuts")? {
            result.1 = c
                .conn
                .prepare("SELECT t FROM shoot_cuts")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok(result)
    }
    pub fn existing(&self, ts: &str) -> Option<&str> {
        self.nearest(ts, DEFAULT_GAP_MINUTES)
    }
    pub fn nearest(&self, ts: &str, minutes: u16) -> Option<&str> {
        self.at(instant(ts)?, minutes)
    }
    pub fn at(&self, t: i64, minutes: u16) -> Option<&str> {
        let left = self.0.range(..=t).next_back();
        let right = self.0.range(t..).next();
        if let (Some((l, name)), Some((r, _))) = (left, right) {
            if !separated(*l, t, minutes)
                && self.1.range(t + 1..).next().is_some_and(|cut| cut <= r)
            {
                return Some(name);
            }
        }
        [left, right]
            .into_iter()
            .flatten()
            .filter(|(k, _)| !separated(**k, t, minutes))
            .min_by_key(|(k, _)| k.abs_diff(t))
            .map(|(_, v)| v.as_str())
    }
}
#[path = "shoot_names.rs"]
mod names;
use names::new_range;
pub use names::{suggested, Manual};

fn neighbor(db: &Connection, t: i64, left: bool, minutes: u16) -> Result<Option<(i64, i64)>> {
    let sql = if left {
        "SELECT t,collection_id FROM shoot_clock WHERE t<=? ORDER BY t DESC LIMIT 1"
    } else {
        "SELECT t,collection_id FROM shoot_clock WHERE t>=? ORDER BY t LIMIT 1"
    };
    Ok(db
        .query_row(sql, [t], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?
        .filter(|(k, _)| !separated(*k, t, minutes)))
}
pub(crate) fn assign(
    db: &Connection,
    id: AssetId,
    time: Option<&str>,
    minutes: u16,
) -> Result<bool> {
    let Some(ts) = time.and_then(stamp) else {
        return Ok(false);
    };
    let t = instant(ts).unwrap();
    let left = neighbor(db, t, true, minutes)?;
    let right = neighbor(db, t, false, minutes)?;
    let group = match (left, right) {
        (None, None) => new_range(db, ts)?,
        (Some((_, a)), None) | (None, Some((_, a))) => a,
        (Some((l, a)), Some((r, b))) => {
            if a == b {
                a
            } else {
                let fixed = |id: i64| {
                    db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM fixed_shoot WHERE id=?)",
                        [id],
                        |r| r.get::<_, bool>(0),
                    )
                };
                match (fixed(a)?, fixed(b)?) {
                    (true, true) => {
                        // A manual split starts at the chosen frame. A later
                        // card just before the cut belongs on its left.
                        if t - l <= r - t || db.query_row("SELECT EXISTS(SELECT 1 FROM shoot_cuts WHERE t>? AND t<=? AND collection_id=?)",params![t,r,b],|r|r.get::<_,bool>(0))? {
                            a
                        } else {
                            b
                        }
                    }
                    (false, true) => {
                        combine(db, a, b)?;
                        b
                    }
                    _ => {
                        combine(db, b, a)?;
                        a
                    }
                }
            }
        }
    };
    db.execute(
        "INSERT OR IGNORE INTO collection_assets VALUES(?,?)",
        params![group, id],
    )?;
    db.execute(
        "INSERT INTO shoot_clock VALUES(?,?,?)",
        params![id, group, t],
    )?;
    // Only a new range, an earlier first frame, or a bridge can change
    // the date or disambiguation of an automatic title.
    if left.is_none() || matches!((left,right),(Some((_,a)),Some((_,b))) if a!=b) {
        names::refresh(db)?;
    }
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
        added += usize::from(assign(&tx, *id, ts.as_deref(), DEFAULT_GAP_MINUTES)?);
    }
    if added > 0 {
        tx.commit()?;
    }
    Ok(added)
}

pub fn split(c: &Catalog, source: i64, first: AssetId) -> Result<i64> {
    let tx = c.conn.unchecked_transaction()?;
    install(&tx)?;
    let (t,time):(i64,String)=tx.query_row("SELECT t,captured_at FROM shoot_clock JOIN assets ON id=asset_id WHERE collection_id=? AND asset_id=?",params![source,first],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM shoot_clock WHERE collection_id=? AND t<?)",
        params![source, t],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(
            std::io::Error::other("Choose a later capture time to split this shoot.").into(),
        );
    }
    let dest = new_range(&tx, &time)?;
    tx.execute(
        "INSERT OR REPLACE INTO shoot_cuts VALUES(?,?)",
        params![t, dest],
    )?;
    tx.execute("UPDATE collection_assets SET collection_id=?1 WHERE collection_id=?2 AND asset_id IN (SELECT asset_id FROM shoot_clock WHERE collection_id=?2 AND t>=?3)",params![dest,source,t])?;
    names::refresh(&tx)?;
    tx.execute(
        "INSERT OR IGNORE INTO fixed_shoot VALUES(?),(?)",
        params![source, dest],
    )?;
    tx.commit()?;
    Ok(dest)
}
fn combine(db: &Connection, source: i64, target: i64) -> Result<()> {
    crate::portable::redirect(db, source, target)?;
    db.execute(
        "UPDATE OR IGNORE collection_assets SET collection_id=? WHERE collection_id=?",
        params![target, source],
    )?;
    db.execute("DELETE FROM collections WHERE id=?", [source])?;
    Ok(())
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

    install(&tx)?;
    combine(&tx, source, target)?;
    names::refresh(&tx)?;
    tx.execute("INSERT OR IGNORE INTO fixed_shoot VALUES(?)", [target])?;
    tx.commit()?;
    Ok(())
}

/// Apply preview names after the final bridge between neighboring shoots has
/// been resolved. A collapsed or split proposal must never name another shoot.
pub fn name_imported(
    c: &Catalog,
    requests: &[(String, Option<String>, Vec<AssetId>)],
) -> Result<()> {
    if requests.is_empty() {
        return Ok(());
    }
    let tx = c.conn.unchecked_transaction()?;
    let mut used = std::collections::HashSet::new();
    let ambiguous =
        || std::io::Error::other("Shoot membership changed. Review names in Collections.");
    for (name, existing, ids) in requests {
        let mut groups = std::collections::HashSet::new();
        for asset in ids {
            if let Some(id) = tx
                .query_row(
                    "SELECT collection_id FROM shoot_clock WHERE asset_id=?",
                    [asset],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
            {
                groups.insert(id);
            }
        }
        let Some(&id) = groups.iter().next() else {
            return Err(ambiguous().into());
        };
        if groups.len() != 1 || !used.insert(id) {
            return Err(ambiguous().into());
        }
        let (old,count):(String,i64)=tx.query_row("SELECT name,(SELECT count(*) FROM collection_assets WHERE collection_id=?1) FROM collections WHERE id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?)))?;
        if existing
            .as_ref()
            .map_or(count != ids.len() as i64, |n| *n != old)
        {
            return Err(ambiguous().into());
        }
        if tx.execute(
            "UPDATE OR IGNORE collections SET name=? WHERE id=?",
            params![name.trim(), id],
        )? != 1
        {
            return Err(std::io::Error::other("Choose a unique shoot name in Collections.").into());
        }
    }
    tx.commit()?;
    Ok(())
}
