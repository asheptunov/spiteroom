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
    create(db, base)
}
fn create(db: &Connection, base: String) -> Result<i64> {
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

/// All frames in a manually arranged block share the first source index.
/// Use the import ID to keep repeated card filenames independent.
#[derive(Clone)]
pub struct Manual {
    pub first: usize,
    /// Only an explicitly edited group gets a permanent boundary.
    pub cut: Option<i64>,
    pub existing: Option<String>,
    pub title: String,
}
impl Manual {
    pub(crate) fn assign(
        &self,
        db: &Connection,
        id: crate::AssetId,
        time: Option<&str>,
        run: Option<crate::ImportId>,
    ) -> Result<()> {
        use rusqlite::OptionalExtension;
        let invalid = || std::io::Error::other("Could not match the photo to its planned shoot.");
        let t = time.and_then(super::instant).ok_or_else(invalid)?;
        let token = format!("import:{}:{}", run.ok_or_else(invalid)?, self.first);
        let group = if let Some(expected) = &self.existing {
            // Joining an existing shoot never replaces its title or its membership.
            db.query_row(
                "SELECT id FROM collections JOIN shoot_ranges ON collection_id=id WHERE name=?",
                [expected],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .ok_or_else(invalid)?
        } else if let Some(group) = db
            .query_row(
                "SELECT collection_id FROM shoot_ranges WHERE boundary=?",
                [&token],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            group
        } else {
            let name = self.title.trim();
            if name.is_empty() {
                return Err(invalid().into());
            }
            let group = create(db, name.to_owned())?;
            db.execute(
                "UPDATE shoot_ranges SET boundary=? WHERE collection_id=?",
                params![token, group],
            )?;
            if let Some(t) = self.cut {
                db.execute("INSERT INTO fixed_shoot VALUES(?)", [group])?;
                db.execute(
                    "INSERT OR IGNORE INTO shoot_cuts VALUES(?,?)",
                    params![t, group],
                )?;
            }
            group
        };
        db.execute(
            "INSERT INTO collection_assets VALUES(?,?)",
            params![group, id],
        )?;
        db.execute(
            "INSERT INTO shoot_clock VALUES(?,?,?)",
            params![id, group, t],
        )?;
        Ok(())
    }
}
