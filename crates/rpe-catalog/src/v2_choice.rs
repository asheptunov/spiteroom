//! Whether a catalog uses V2 image processing for photos without edits.
//!
//! The app asks once per catalog. After a yes, new photos and photos without
//! edits use V2. An edited photo keeps its look until someone switches it, and
//! then the edited version stays beside a new one called "V2".

use crate::compatibility::{attach, needs_process_upgrade, require_process, require_process_with};
use crate::store::{add_version, utc_timestamp};
use crate::{AssetId, Catalog, DevelopHistoryEntry, DevelopVersion, DevelopVersionId, Result};
use rpe_core::{DevelopSettings, ProcessVersion, V2Minor};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::collections::HashMap;
use std::path::Path;

/// What switching one photo did.
#[derive(Debug, Clone)]
pub enum Switched {
    /// It had no edits, so its version now uses V2.
    InPlace(DevelopHistoryEntry),
    /// It had edits. They stay as they are beside this new, selected version.
    NewVersion(DevelopVersion),
    /// Its selected version uses V2 already.
    Already,
}

/// How far an upgrade is. Each step has its own amount done and total.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// Copying the catalog, before anything changes.
    Backup(usize, usize),
    /// Finding the photos without edits. The total isn't known yet.
    Reading,
    Photos(usize, usize),
    /// Saving the change.
    Finishing,
}

/// A second connection to a catalog that is open already, for a background
/// thread. It skips the checks that opening made.
pub fn connect(path: &Path) -> Result<Catalog> {
    crate::compatibility::refuse_newer(path)?;
    let conn = Connection::open(path)?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    let format = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    attach(&conn, format)?;
    let path = Some(path.to_path_buf());
    Ok(Catalog {
        conn,
        path,
        resolver: None,
    })
}

/// The answer for this catalog, or `None` if nobody has given one.
pub fn read(catalog: &Catalog) -> Result<Option<bool>> {
    let conn = &catalog.conn;
    let asked: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='catalog_v2_choice')",
        [],
        |r| r.get(0),
    )?;
    if !asked {
        return Ok(None);
    }
    Ok(conn
        .query_row("SELECT use_v2 FROM catalog_v2_choice", [], |r| r.get(0))
        .optional()?)
}

/// An extra table that older versions ignore, so it needs no new format.
fn save(tx: &Transaction, use_v2: bool) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS catalog_v2_choice(
            id INTEGER PRIMARY KEY CHECK(id=1), use_v2 INTEGER NOT NULL)",
    )?;
    tx.execute(
        "INSERT INTO catalog_v2_choice VALUES(1,?1)
         ON CONFLICT(id) DO UPDATE SET use_v2=excluded.use_v2",
        [use_v2],
    )?;
    Ok(())
}

/// A transaction that hasn't locked the catalog for writing. SQLite can't back
/// up a catalog that this connection is writing to, and the backup would wait
/// forever.
fn before_backup(catalog: &Catalog) -> Result<Transaction<'_>> {
    Ok(catalog.conn.unchecked_transaction()?)
}

/// Choose a process that fits the current catalog without raising its format.
pub(crate) fn ready_for_import(catalog: &Catalog) -> Result<Option<V2Minor>> {
    if read(catalog)? != Some(true) {
        return Ok(None);
    }
    crate::compatibility::stored_v2_minor(catalog)
}

/// Start new photos in V1. Photos that use V2 already keep it.
pub fn turn_off(catalog: &Catalog) -> Result<()> {
    let tx = Transaction::new_unchecked(&catalog.conn, TransactionBehavior::Immediate)?;
    save(&tx, false)?;
    Ok(tx.commit()?)
}

/// Use V2 for new photos and every photo without edits. Returns how many
/// photos switched. The first time, this backs up the catalog and raises its
/// format, so ask the user before calling it.
pub fn turn_on(catalog: &Catalog) -> Result<usize> {
    turn_on_with(catalog, &mut |_| {})
}

/// [`turn_on`] for a background thread. A large catalog takes seconds.
pub fn turn_on_with(catalog: &Catalog, report: &mut dyn FnMut(Progress)) -> Result<usize> {
    turn_on_version_with(
        catalog,
        crate::compatibility::upgrade_minor(catalog)?,
        report,
    )
}

/// Opt into V2 using an explicitly selected minor version.
pub fn turn_on_with_version(catalog: &Catalog, minor: V2Minor) -> Result<usize> {
    turn_on_version_with(catalog, minor, &mut |_| {})
}

fn turn_on_version_with(
    catalog: &Catalog,
    minor: V2Minor,
    report: &mut dyn FnMut(Progress),
) -> Result<usize> {
    let mut v2 = DevelopSettings::default();
    v2.upgrade_process();
    v2.v2_minor = minor;
    let json = v2.to_json()?;
    let tx = before_backup(catalog)?;
    let mut copied = |done, total| report(Progress::Backup(done, total));
    require_process_with(&tx, catalog.path(), &v2, Some(&mut copied))?;
    report(Progress::Reading);
    let photos = without_edits(&tx)?;
    {
        let created_at = utc_timestamp();
        let label = format!("Rendering process changed to {:?}", v2.process_version);
        let mut history = tx.prepare(
            "INSERT INTO develop_history (version_id, created_at, action_key, label, develop_json)
             VALUES (?1, ?2, 'process_version', ?3, ?4)",
        )?;
        let mut version =
            tx.prepare("UPDATE develop_versions SET current_develop_json = ?2 WHERE id = ?1")?;
        for (n, versions) in photos.iter().enumerate() {
            if n % 100 == 0 {
                report(Progress::Photos(n, photos.len()));
            }
            for id in versions {
                history.execute(params![id, created_at, label, json])?;
                version.execute(params![id, json])?;
            }
        }
        report(Progress::Photos(photos.len(), photos.len()));
    }
    report(Progress::Finishing);
    save(&tx, true)?;
    tx.commit()?;
    Ok(photos.len())
}

/// The V1 versions of each photo that has no edits in any version.
fn without_edits(tx: &Transaction) -> Result<Vec<Vec<DevelopVersionId>>> {
    // Most photos without edits share the same few settings.
    let mut known: HashMap<String, Option<ProcessVersion>> = HashMap::new();
    let mut photos: HashMap<AssetId, Option<Vec<DevelopVersionId>>> = HashMap::new();
    let mut query =
        tx.prepare("SELECT id, asset_id, current_develop_json FROM develop_versions")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let json: String = row.get(2)?;
        let unedited = match known.get(&json) {
            Some(process) => *process,
            None => {
                // Settings that can't be read are left alone, like an edit.
                let process = DevelopSettings::from_json(&json)
                    .ok()
                    .filter(DevelopSettings::is_identity)
                    .map(|edit| edit.process_version);
                if process.is_some() {
                    known.insert(json, process);
                }
                process
            }
        };
        let photo = photos
            .entry(row.get(1)?)
            .or_insert_with(|| Some(Vec::new()));
        match (unedited, photo.as_mut()) {
            (Some(ProcessVersion::V1), Some(versions)) => versions.push(row.get(0)?),
            (None, _) => *photo = None,
            _ => {}
        }
    }
    Ok(photos
        .into_values()
        .flatten()
        .filter(|versions| !versions.is_empty())
        .collect())
}

/// Switch the selected version of one photo to V2.
pub fn switch(catalog: &Catalog, asset: AssetId) -> Result<Switched> {
    switch_with(catalog, asset, &mut |_| {})
}

/// [`switch`] for a background thread. The first V2 photo backs up the catalog.
pub fn switch_with(
    catalog: &Catalog,
    asset: AssetId,
    report: &mut dyn FnMut(Progress),
) -> Result<Switched> {
    let mut copied = |done, total| report(Progress::Backup(done, total));
    if needs_process_upgrade(catalog)? {
        let mut v2 = DevelopSettings::default();
        v2.upgrade_process();
        v2.v2_minor = crate::compatibility::upgrade_minor(catalog)?;
        let tx = before_backup(catalog)?;
        require_process_with(&tx, catalog.path(), &v2, Some(&mut copied))?;
        tx.commit()?;
    }
    let current = catalog.active_develop_version(asset)?;
    if current.develop.is_identity() {
        let entry = catalog.upgrade_process(current.id)?;
        return Ok(entry.map_or(Switched::Already, Switched::InPlace));
    }
    let mut edit = current.develop;
    if !edit.upgrade_process() {
        return Ok(Switched::Already);
    }
    edit.v2_minor = crate::compatibility::upgrade_minor(catalog)?;
    let tx = before_backup(catalog)?;
    require_process(&tx, catalog.path(), &edit)?;
    let version = add_version(&tx, asset, Some("V2"), &current.name, &edit.to_json()?)?;
    tx.commit()?;
    Ok(Switched::NewVersion(version))
}

#[cfg(test)]
#[path = "v2_choice_tests.rs"]
mod tests;
