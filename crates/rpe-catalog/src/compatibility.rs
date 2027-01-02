//! Optional cross-version hints. SQLite user_version remains authoritative.
//! Set the minimum to the first shipping X.Y.Z during release preparation.
//! Keep it unchanged across maintenance releases of the same schema.
use crate::{backup, BackupReason, CatalogError, Result, MAX_READABLE_SCHEMA, SCHEMA_VERSION};
use rpe_core::{DevelopSettings, ProcessVersion, V2Minor};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::path::Path;
pub const KIND: &str = env!("RPE_BUILD_KIND");
pub const COMMIT: &str = env!("RPE_GIT_SHA");
const VERSION: &str = env!("CARGO_PKG_VERSION");
// None means the schema has no public reader yet. During the first
// release bump replace None with Some("X.Y.Z") using that exact tag version.
const BASELINE: Baseline = (8, Some("0.6.0"));
/// For V2.0 and V2.1 edits, which every reader of format 9 can load.
const V2_BASELINE: Baseline = (9, Some("0.6.0"));
/// For V2.2 edits.
const V2_2_BASELINE: Baseline = (10, None);
pub(crate) const ORGANIZED: Baseline = (11, None);
type Baseline = (i32, Option<&'static str>);
const _: () = assert!(
    BASELINE.0 == SCHEMA_VERSION && ORGANIZED.0 == MAX_READABLE_SCHEMA,
    "Declare a reader baseline for the new catalog format"
);
const _: () = assert!(
    option_env!("RPE_OFFICIAL_TAG").is_none()
        || (BASELINE.1.is_some()
            && V2_BASELINE.1.is_some()
            && (SHARED_WRITE_SCHEMA < V2_2_BASELINE.0 || V2_2_BASELINE.1.is_some())
            && (SHARED_WRITE_SCHEMA < ORGANIZED.0 || ORGANIZED.1.is_some())),
    "Specify the first public reader version in compatibility.rs before shipping"
);

#[derive(Debug, Clone, PartialEq)]
pub struct Requirement {
    pub schema: i32,
    pub minimum: Option<String>,
    pub writer: Option<String>,
    pub kind: Option<String>,
    pub commit: Option<String>,
}
/// A connection for looking at a catalog that may be from a newer build. A
/// write-ahead log left behind holds changes only its writer should apply, and
/// closing a writable connection would apply them, so then this only reads.
/// Without one, a writable connection removes the empty log it creates.
pub(crate) fn inspect(path: &Path) -> rusqlite::Result<Connection> {
    let mut log = path.as_os_str().to_owned();
    log.push("-wal");
    let logged = std::fs::metadata(log).is_ok_and(|m| m.len() > 0);
    let flags = if logged {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    Connection::open_with_flags(path, flags)
}

/// Refuses a newer format while every file is still as its writer left it.
pub(crate) fn refuse_newer(path: &Path) -> Result<()> {
    let version: i32 = inspect(path)?.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > MAX_READABLE_SCHEMA {
        return Err(CatalogError::SchemaTooNew(version, MAX_READABLE_SCHEMA));
    }
    Ok(())
}

/// An old reader need not understand any of the photo tables. Bound and
/// validate the optional metadata independently from the SQLite version.
pub fn newer(path: &Path) -> Option<Requirement> {
    let db = inspect(path).ok()?;
    let schema: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0)).ok()?;
    if schema <= MAX_READABLE_SCHEMA {
        return None;
    }
    let mut info = Requirement {
        schema,
        minimum: None,
        writer: None,
        kind: None,
        commit: None,
    };
    let _=db.query_row("SELECT minimum_version,writer_version,writer_kind,writer_commit FROM catalog_compatibility WHERE id=1 AND format=1 AND schema_version=?1",[schema],|r|{
        let text=|index:usize|r.get::<_,String>(index).ok().filter(|s|s.len()<=64);
        let version=|index|text(index).filter(|s|valid_version(s));
        info.minimum=version(0);
        info.writer=version(1);
        info.kind=text(2).filter(|s|matches!(s.as_str(),"development"|"official"));
        info.commit=text(3).filter(|s|s.len()>=7 && s.bytes().all(|b|b.is_ascii_hexdigit()));
        Ok(())
    });
    Some(info)
}
fn valid_version(s: &str) -> bool {
    s.split('.').count() == 3
        && s.split('.')
            .all(|n| n.parse::<u64>().is_ok_and(|x| x.to_string() == n))
}

/// What a reader must support to load `edit`, beyond the tables.
fn required(edit: &DevelopSettings) -> Option<Baseline> {
    match (edit.process_version, edit.v2_minor) {
        (ProcessVersion::V1, _) => None,
        (ProcessVersion::V2, V2Minor::V2_0 | V2Minor::V2_1) => Some(V2_BASELINE),
        (ProcessVersion::V2, V2Minor::V2_2) => Some(V2_2_BASELINE),
    }
}

fn format(catalog: &crate::Catalog) -> Result<i32> {
    Ok(catalog
        .conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Format 9 is the shared baseline supported by desktop 0.6.1 and the
/// first iPad release. Raise this only after compatible readers are deployed
/// on both platforms. Development builds remain available for schema work.
pub const SHARED_WRITE_SCHEMA: i32 = 9;
const _: () = assert!(
    SCHEMA_VERSION <= SHARED_WRITE_SCHEMA,
    "Automatic catalog migration requires a reader deployed on both platforms"
);

pub(crate) fn allow_upgrade(previous: i32, target: i32) -> Result<()> {
    check_upgrade(previous, target, development_writes())
}

/// A shipped iPad binary is built outside the desktop tag workflow.
fn development_writes() -> bool {
    KIND == "development"
        && !cfg!(target_os = "ios")
        && cfg!(feature = "unreleased-catalog-testing")
}

/// Choose the latest V2 minor permitted for the catalog and this build.
pub fn upgrade_minor(catalog: &crate::Catalog) -> Result<V2Minor> {
    let format = format(catalog)?;
    Ok(
        if development_writes() || format.max(SHARED_WRITE_SCHEMA) >= V2_2_BASELINE.0 {
            V2Minor::V2_2
        } else {
            V2Minor::V2_1
        },
    )
}

fn check_upgrade(previous: i32, target: i32, development: bool) -> Result<()> {
    if target > previous && target > SHARED_WRITE_SCHEMA && !development {
        return Err(CatalogError::SchemaNotReleased(target));
    }
    Ok(())
}

/// The latest V2 minor that fits the catalog's current format.
pub(crate) fn stored_v2_minor(catalog: &crate::Catalog) -> Result<Option<V2Minor>> {
    let format = format(catalog)?;
    Ok(if format >= V2_2_BASELINE.0 {
        Some(V2Minor::V2_2)
    } else if format >= V2_BASELINE.0 {
        Some(V2Minor::V2_1)
    } else {
        None
    })
}

/// Whether switching a photo to V2 raises the format, so that older versions
/// can't open the catalog. Check before asking the user to opt in. The edit
/// transaction repeats this check before writing, even if the catalog has
/// changed since.
pub fn needs_process_upgrade(catalog: &crate::Catalog) -> Result<bool> {
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit.v2_minor = upgrade_minor(catalog)?;
    let format = format(catalog)?;
    Ok(required(&edit).is_some_and(|(needed, _)| format < needed))
}

/// Whether the catalog has ever stored a V2 edit, of any version.
pub fn has_stored_v2(catalog: &crate::Catalog) -> Result<bool> {
    if format(catalog)? == ORGANIZED.0 {
        return Ok(catalog
            .conn
            .query_row("SELECT used_v2 FROM library_identity", [], |r| r.get(0))?);
    }
    Ok(format(catalog)? >= V2_BASELINE.0)
}

/// Called before any writes in the edit transaction. The first read pins
/// the snapshot for the backup. If another writer commits first, SQLite
/// rejects promotion of this stale read transaction to a writer.
pub(crate) fn require_process(
    tx: &rusqlite::Transaction<'_>,
    path: Option<&Path>,
    edit: &DevelopSettings,
) -> Result<()> {
    require_process_with(tx, path, edit, None)
}

/// [`require_process`] that reports how far the backup is.
pub(crate) fn require_process_with(
    tx: &rusqlite::Transaction<'_>,
    path: Option<&Path>,
    edit: &DevelopSettings,
    report: Option<backup::Report<'_>>,
) -> Result<()> {
    let Some((needed, minimum)) = required(edit) else {
        return Ok(());
    };
    let version: i32 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > MAX_READABLE_SCHEMA {
        return Err(CatalogError::SchemaTooNew(version, MAX_READABLE_SCHEMA));
    }
    if version == ORGANIZED.0 {
        tx.execute("UPDATE library_identity SET used_v2=1 WHERE used_v2=0", [])?;
    }
    if version >= needed {
        return Ok(());
    }
    allow_upgrade(version, needed)?;
    if let Some(path) = path {
        let reason = BackupReason::PreMigration;
        backup::perform_backup_with(tx, path, reason, |_| Ok(()), report)?;
    }
    tx.pragma_update(None, "user_version", needed)?;
    tx.execute(
        "UPDATE catalog_compatibility SET schema_version=?1, minimum_version=?2
         WHERE id=1 AND format=1",
        params![needed, minimum],
    )?;
    Ok(())
}

pub(crate) fn attach(db: &Connection, previous: i32) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS catalog_compatibility(
        id INTEGER PRIMARY KEY CHECK(id=1), format INTEGER NOT NULL,
        schema_version INTEGER NOT NULL,minimum_version TEXT,
        writer_version TEXT NOT NULL,writer_kind TEXT NOT NULL,writer_commit TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS gui_library_state(id INTEGER PRIMARY KEY CHECK(id=1),json TEXT NOT NULL);")?;
    let existing = db
        .query_row(
            "SELECT format FROM catalog_compatibility WHERE id=1",
            [],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    if existing.is_some_and(|format| format != 1) {
        return Ok(());
    }
    let (schema, minimum) = [V2_BASELINE, V2_2_BASELINE, ORGANIZED]
        .into_iter()
        .find(|(format, _)| *format == previous)
        .unwrap_or(BASELINE);
    if previous != schema || existing.is_none() {
        db.execute(
            "INSERT OR REPLACE INTO catalog_compatibility VALUES(1,1,?1,?2,?3,?4,?5)",
            params![schema, minimum, VERSION, KIND, COMMIT],
        )?;
    } else if let Some(minimum) = minimum {
        db.execute("UPDATE catalog_compatibility SET minimum_version=?1 WHERE id=1 AND minimum_version IS NULL",[minimum])?;
    }
    // Only actual changes advance the writer. Connection-local triggers
    // participate in the caller's transaction and never travel in backups.
    db.execute_batch("CREATE TEMP TABLE current_writer(version TEXT,kind TEXT,sha TEXT)")?;
    db.execute(
        "INSERT INTO current_writer VALUES(?1,?2,?3)",
        params![VERSION, KIND, COMMIT],
    )?;
    let mut sql = String::new();
    for table in [
        "assets",
        "imports",
        "tags",
        "asset_tags",
        "develop_versions",
        "develop_version_sequences",
        "develop_history",
        "develop_snapshots",
        "asset_active_versions",
        "collections",
        "collection_assets",
        "collection_aliases",
        "gui_library_state",
    ] {
        for op in ["INSERT", "DELETE", "UPDATE"] {
            sql.push_str(&format!("CREATE TEMP TRIGGER stamp_{table}_{op} AFTER {op} ON main.{table}
            BEGIN UPDATE catalog_compatibility SET writer_version=(SELECT version FROM current_writer),
                writer_kind=(SELECT kind FROM current_writer),writer_commit=(SELECT sha FROM current_writer)
            WHERE id=1 AND EXISTS(SELECT 1 FROM current_writer WHERE version<>writer_version OR kind<>writer_kind OR sha<>writer_commit); END;"));
        }
    }
    db.execute_batch(&sql)?;
    Ok(())
}

#[cfg(test)]
#[path = "compatibility_tests.rs"]
mod tests;
