//! Catalog backups via the SQLite Online Backup API (safe against a live
//! WAL-mode connection, unlike a raw file copy — see `docs/CATALOG-COMPAT.md`).
//!
//! Backups live in a `backups/` directory next to the catalog file, named
//! `<stem>-<YYYYMMDD-HHMMSS.ffffff>-<reason>.rpedb`. They are plain SQLite
//! files: a user can rename one over the catalog by hand as a last resort.
//! Sub-second precision matters: a "scheduled" backup at open and an
//! immediately-following "manual" backup (e.g. a CLI test doing both in one
//! run) can otherwise land in the same wall-clock second, and "restore
//! defaults to the newest backup" needs a real, not tied, ordering.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::NaiveDateTime;
use rusqlite::backup::{Backup, StepResult};
use rusqlite::Connection;

use crate::error::Result;

/// Why a backup was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupReason {
    /// Taken automatically right before a schema migration runs.
    PreMigration,
    /// Taken automatically at open time when the newest scheduled backup is
    /// stale (see [`crate::store::Catalog::open`]).
    Scheduled,
    /// Taken on explicit user request (GUI menu item, `rpe catalog backup`).
    Manual,
}

impl BackupReason {
    pub fn as_str(self) -> &'static str {
        match self {
            BackupReason::PreMigration => "premigration",
            BackupReason::Scheduled => "scheduled",
            BackupReason::Manual => "manual",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "premigration" => Some(BackupReason::PreMigration),
            "scheduled" => Some(BackupReason::Scheduled),
            "manual" => Some(BackupReason::Manual),
            _ => None,
        }
    }
}

/// A backup file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupInfo {
    pub path: PathBuf,
    pub reason: BackupReason,
    /// Parsed from the filename (not the file's mtime — mtimes lie after
    /// file copies, e.g. when a backup dir itself is copied). Carries
    /// microsecond precision for unambiguous sorting; use
    /// [`BackupInfo::created_at_display`] to show it to a user.
    pub created_at: NaiveDateTime,
}

impl BackupInfo {
    /// Elapsed local wall-clock seconds, using the timestamp in the filename.
    /// Treat future dates (e.g. a clock adjustment) as just created.
    pub fn age_seconds(&self) -> i64 {
        (chrono::Local::now().naive_local() - self.created_at)
            .num_seconds()
            .max(0)
    }

    /// `created_at` at whole-second precision, for CLI/GUI display — the
    /// stored microseconds exist to break sort ties, not to be read by a
    /// human.
    pub fn created_at_display(&self) -> String {
        self.created_at.format("%Y-%m-%d %H:%M:%S").to_string()
    }
}

/// Timestamp format used in backup filenames and parsed back out of them.
/// Microsecond precision (not just whole seconds) so two backups taken
/// moments apart still sort deterministically instead of tying.
const TIMESTAMP_FORMAT: &str = "%Y%m%d-%H%M%S%.6f";

/// Backup directory. Standard `.rpedb` catalogs retain the legacy sibling
/// directory; other extensions get a filename namespace to avoid stem collisions.
pub fn backups_dir(catalog_path: &Path) -> PathBuf {
    let directory = catalog_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("backups");
    if catalog_path.extension().is_some_and(|e| e == "rpedb") {
        return directory;
    }
    let identity: String = catalog_path
        .file_name()
        .unwrap_or_default()
        .as_encoded_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    directory.join(format!("catalog-{identity}"))
}

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// `path`'s file stem as `&str`, or `default` if it has none / isn't valid
/// UTF-8 (e.g. a bare `..` or a non-Unicode path).
fn stem_or<'a>(path: &'a Path, default: &'a str) -> &'a str {
    path.file_stem().and_then(|s| s.to_str()).unwrap_or(default)
}

/// Take an online backup of `conn` (the catalog living at `catalog_path`) into
/// the sibling `backups/` directory, creating it if needed.
pub(crate) fn perform_backup(
    conn: &Connection,
    catalog_path: &Path,
    reason: BackupReason,
) -> Result<BackupInfo> {
    perform_backup_with(conn, catalog_path, reason, |_| Ok(()), None)
}

/// Called with the pages copied so far and the pages in all.
pub(crate) type Report<'a> = &'a mut dyn FnMut(usize, usize);

/// 4 MB at a time, so that a large catalog reports often enough.
const REPORT_EVERY: i32 = 1024;

pub(crate) fn copy_all(backup: &Backup<'_, '_>, report: Option<Report<'_>>) -> Result<()> {
    let wait = Duration::from_millis(50);
    // Copy everything in one step. Pausing between small steps held up the
    // launch of a large catalog for a minute (#576), and gains nothing: in
    // WAL mode, which catalogs use wherever the file system supports it,
    // the copy does not block writers, and a write between two steps would
    // restart it. The pause only applies while another connection holds a
    // lock.
    let Some(report) = report else {
        return Ok(backup.run_to_completion(i32::MAX, wait, None)?);
    };
    // Reporting needs steps. They follow each other without a pause, and the
    // caller reads in a transaction, so a write elsewhere restarts nothing.
    loop {
        match backup.step(REPORT_EVERY)? {
            StepResult::Done => return Ok(()),
            StepResult::Busy | StepResult::Locked => std::thread::sleep(wait),
            _ => {
                let at = backup.progress();
                let pages = |n: i32| usize::try_from(n).unwrap_or(0);
                let total = pages(at.pagecount);
                report(total.saturating_sub(pages(at.remaining)), total);
            }
        }
    }
}

/// [`perform_backup`] with a look at the destination before the copy.
pub(crate) fn perform_backup_with(
    conn: &Connection,
    catalog_path: &Path,
    reason: BackupReason,
    prepare: impl FnOnce(&Connection) -> Result<()>,
    report: Option<Report<'_>>,
) -> Result<BackupInfo> {
    let dir = backups_dir(catalog_path);
    std::fs::create_dir_all(&dir)?;

    let created_at = chrono::Local::now().naive_local();
    let stem = stem_or(catalog_path, "catalog");
    let filename = format!(
        "{stem}-{}-{}.rpedb",
        created_at.format(TIMESTAMP_FORMAT),
        reason.as_str()
    );
    let dest = dir.join(filename);
    // Copy under a name `list_backups` ignores, so a copy that fails (a full
    // disk, say) is never offered as a backup.
    let partial = dest.with_extension("partial");
    let copied = (|| -> Result<()> {
        let mut dst_conn = Connection::open(&partial)?;
        prepare(&dst_conn)?;
        let backup = Backup::new(conn, &mut dst_conn)?;
        copy_all(&backup, report)
    })()
    .and_then(|()| Ok(std::fs::rename(&partial, &dest)?));
    if let Err(error) = copied {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    Ok(BackupInfo {
        path: dest,
        reason,
        created_at,
    })
}

fn parse_backup_file(path: &Path) -> Option<BackupInfo> {
    if path.extension().and_then(|e| e.to_str()) != Some("rpedb") {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    // Parse from the right: `<catalog-stem>-<YYYYMMDD>-<HHMMSS>-<reason>`.
    // rsplitn keeps the (possibly dashed) catalog stem intact as the remainder.
    let mut parts = stem.rsplitn(4, '-');
    let reason = BackupReason::parse(parts.next()?)?;
    let time_str = parts.next()?;
    let date_str = parts.next()?;
    parts.next()?; // catalog stem, unused but required for the format to match
    let created_at =
        NaiveDateTime::parse_from_str(&format!("{date_str}-{time_str}"), TIMESTAMP_FORMAT).ok()?;
    Some(BackupInfo {
        path: path.to_path_buf(),
        reason,
        created_at,
    })
}

/// List backups for the catalog at `catalog_path`, newest first. Tolerates
/// unrelated files in the `backups/` directory (skips anything that doesn't
/// match the naming scheme).
pub fn list_backups(catalog_path: impl AsRef<Path>) -> Result<Vec<BackupInfo>> {
    let catalog_path = catalog_path.as_ref();
    let dir = backups_dir(catalog_path);
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let owner = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.rsplitn(4, '-').nth(3));
        if owner != Some(stem_or(catalog_path, "catalog")) {
            continue;
        }
        if let Some(info) = parse_backup_file(&path) {
            out.push(info);
        }
    }
    // Microsecond `created_at` collisions should be exceedingly rare, but a
    // tie there must still resolve the same way every time rather than
    // falling back to `read_dir`'s platform-dependent enumeration order —
    // `restore` picking a different backup on a rerun of the exact same
    // scenario would defeat the point of "newest" being well-defined.
    out.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(out)
}

/// Prune old `scheduled` + `manual` backups, keeping the newest 10 combined.
/// `premigration` backups are never pruned automatically (one per version
/// bump, tiny in count). Returns the backups that were removed.
pub fn prune_backups(catalog_path: impl AsRef<Path>) -> Result<Vec<BackupInfo>> {
    prune_backup_list(list_backups(catalog_path.as_ref())?) // newest-first
}

/// Same as [`prune_backups`], but for a listing the caller already fetched
/// (e.g. [`crate::store::Catalog`]'s open-time staleness check), avoiding a
/// second directory scan.
pub(crate) fn prune_backup_list(backups: Vec<BackupInfo>) -> Result<Vec<BackupInfo>> {
    const KEEP: usize = 10;
    let mut prunable: Vec<&BackupInfo> = backups
        .iter()
        .filter(|b| b.reason != BackupReason::PreMigration)
        .collect();
    let stale = if prunable.len() > KEEP {
        prunable.split_off(KEEP)
    } else {
        Vec::new()
    };
    let mut removed = Vec::with_capacity(stale.len());
    for info in stale {
        std::fs::remove_file(&info.path)?;
        removed.push(info.clone());
    }
    Ok(removed)
}

/// Remove unfinished backups of this catalog that a killed process left. One
/// from the last day is kept, because another process may still be writing it.
/// Best-effort: a file that cannot be removed is tried again next time.
pub(crate) fn remove_abandoned(catalog_path: &Path) {
    let Ok(entries) = std::fs::read_dir(backups_dir(catalog_path)) else {
        return;
    };
    let stem = stem_or(catalog_path, "catalog");
    for path in entries.flatten().map(|entry| entry.path()) {
        let extension = path.extension().and_then(|e| e.to_str());
        if !matches!(extension, Some("partial" | "partial-journal")) {
            continue;
        }
        let finished = path.with_extension("rpedb");
        let owner = finished.file_stem().and_then(|s| s.to_str());
        let owner = owner.and_then(|s| s.rsplitn(4, '-').nth(3));
        let abandoned = parse_backup_file(&finished).is_some_and(|b| b.age_seconds() >= 86_400);
        if owner == Some(stem) && abandoned {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Restore `catalog_path` from `backup_path`. The catalog must NOT be open
/// (every `Connection` to it dropped) — this is a plain file operation and
/// doesn't coordinate with a live connection.
///
/// The existing file at `catalog_path` (if any), plus its `-wal`/`-shm`
/// sidecars, are moved aside to `<stem>.corrupt-<ts>.<ext>` (never deleted)
/// before the backup is copied into place. Returns the aside path.
pub fn restore_backup(
    catalog_path: impl AsRef<Path>,
    backup_path: impl AsRef<Path>,
) -> Result<PathBuf> {
    let catalog_path = catalog_path.as_ref();
    let backup_path = backup_path.as_ref();
    crate::management::validate(backup_path)?;

    let ts = chrono::Local::now().format(TIMESTAMP_FORMAT);
    let stem = stem_or(catalog_path, "catalog");
    let ext = catalog_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("rpedb");
    let aside = catalog_path.with_file_name(format!("{stem}.corrupt-{ts}.{ext}"));
    let staged = catalog_path.with_file_name(format!("{stem}.restore-{ts}.{ext}"));
    // Complete the copy before touching the destination. A failed read/copy
    // cannot leave the user with a partial database in place of their catalog.
    if let Err(error) = std::fs::copy(backup_path, &staged) {
        let _ = std::fs::remove_file(&staged);
        return Err(error.into());
    }
    if let Err(error) = crate::management::validate(&staged) {
        let _ = std::fs::remove_file(&staged);
        return Err(error);
    }

    replace_files(catalog_path, &staged, &aside)?;

    Ok(aside)
}

fn replace_files(catalog_path: &Path, staged: &Path, aside: &Path) -> Result<()> {
    let mut preserved = false;
    let mut moved_sidecars = Vec::new();
    let replacement = (|| -> std::io::Result<()> {
        if catalog_path.exists() {
            std::fs::rename(catalog_path, aside)?;
            preserved = true;
            for suffix in ["-wal", "-shm"] {
                let sidecar = sidecar_path(catalog_path, suffix);
                if sidecar.exists() {
                    std::fs::rename(&sidecar, sidecar_path(aside, suffix))?;
                    moved_sidecars.push(suffix);
                }
            }
        }
        std::fs::rename(staged, catalog_path)
    })();
    if let Err(error) = replacement {
        // Restore every component already moved, including a partial sidecar
        // move. Keep the aside path in the error if rollback itself is blocked.
        let rollback = (|| -> std::io::Result<()> {
            if preserved {
                std::fs::rename(aside, catalog_path)?;
            }
            for suffix in moved_sidecars {
                let moved = sidecar_path(aside, suffix);
                if moved.exists() {
                    std::fs::rename(moved, sidecar_path(catalog_path, suffix))?;
                }
            }
            Ok(())
        })();
        let _ = std::fs::remove_file(staged);
        return Err(std::io::Error::other(format!(
            "restore failed: {error}; rollback: {rollback:?}; preserved database: {}",
            aside.display()
        ))
        .into());
    }

    Ok(())
}

#[cfg(test)]
#[path = "backup_restore_tests.rs"]
mod backup_restore_tests;
