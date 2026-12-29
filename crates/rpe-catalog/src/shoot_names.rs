//! Keep generated titles stable across days. The UI adds relative times.
use crate::Result;
use rusqlite::{params, Connection};
use std::collections::HashMap;

pub fn suggested(day: &str, start: &str, qualify: bool) -> String {
    let Ok(date) = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d") else {
        return day.to_owned();
    };
    let mut label = date.format("%b %-d, %Y").to_string();
    if qualify {
        if let Ok(time) = chrono::NaiveTime::parse_from_str(start, "%H:%M") {
            label.push_str(&time.format(" · %-I:%M %p").to_string());
        }
    }
    label
}
pub(super) fn new_range(db: &Connection, ts: &str) -> Result<i64> {
    let base = suggested(&ts[..10], &ts[11..16], true);
    let mut name = base.clone();
    let mut n = 1;
    while db.execute(
        "INSERT INTO collections(name) VALUES(?) ON CONFLICT(name) DO NOTHING",
        [&name],
    )? == 0
    {
        n += 1;
        name = format!("{base} ({n})");
    }
    let id = db.last_insert_rowid();
    db.execute(
        "INSERT INTO shoot_ranges VALUES(lower(hex(randomblob(16))),?)",
        [id],
    )?;
    Ok(id)
}

// Read one indexed first capture per shoot. Manual names and ranges from
// previous catalog versions are protected by fixed_shoot.
pub(super) fn refresh(db: &Connection) -> Result<()> {
    let mut q = db.prepare(
        "SELECT c.id,c.name,a.captured_at,f.id IS NOT NULL
 FROM collections c JOIN assets a ON a.id=(
 SELECT asset_id FROM shoot_clock WHERE collection_id=c.id ORDER BY t LIMIT 1)
 LEFT JOIN fixed_shoot f ON f.id=c.id
 WHERE c.id IN (SELECT collection_id FROM shoot_ranges)",
    )?;
    let rows = q
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, bool>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut days = HashMap::new();
    for (_, _, time, _) in &rows {
        *days.entry(&time[..10]).or_insert(0) += 1;
    }
    for (id, old, time, fixed) in &rows {
        if *fixed {
            continue;
        }
        let label = suggested(&time[..10], &time[11..16], days[&time[..10]] > 1);
        if label != *old
            && db.execute(
                "UPDATE OR IGNORE collections SET name=? WHERE id=?",
                params![label, id],
            )? == 1
        {
            // The rename trigger treats edits as manual. Only undo that protection
            // for this generated write, within the same transaction.
            db.execute("DELETE FROM fixed_shoot WHERE id=?", [id])?;
        }
    }
    Ok(())
}
