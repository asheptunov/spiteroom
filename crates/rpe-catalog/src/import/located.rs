//! In-place import into a previously registered managed library. The host
//! enumerates logical names and grants temporary access to their bytes.
use super::{
    insert::{insert_located, Incoming},
    probe_file, ImportReport, ProbePlan, RollPolicy,
};
use crate::organization::locations::{
    first_readable, valid_relative, Location, ResolvedFile, Unavailable, UnavailableKind,
};
use crate::{AssetId, Catalog, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct ManagedOriginal {
    root: String,
    relative: String,
    path: PathBuf,
}

impl ManagedOriginal {
    fn new(root: &str, relative: &Path, binding: &str) -> Self {
        let relative = relative
            .iter()
            .map(|part| part.to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        // This binding is the existing desktop catalog's path spelling. Do
        // not replace it with a temporary path from a different device.
        let home = rpe_core::brand::MANAGED_LIBRARY_DIR;
        let windows = binding.starts_with("\\\\") || binding.as_bytes().get(1) == Some(&b':');
        let path = if windows {
            format!(
                "{}\\{home}\\Originals\\{}",
                binding.trim_end_matches(['/', '\\']),
                relative.replace('/', "\\")
            )
        } else {
            format!(
                "{}/{home}/Originals/{relative}",
                binding.trim_end_matches('/')
            )
        };
        Self {
            root: root.to_owned(),
            relative,
            path: path.into(),
        }
    }

    pub(super) fn record(&self, db: &Connection, id: AssetId) -> Result<()> {
        db.execute(
            "INSERT INTO managed_files VALUES(?1,?2,?3)",
            params![id, self.root, self.relative],
        )?;
        Ok(())
    }
}

/// Import photos in place into a managed root already known to this catalog.
/// The host's permission and mount binding remain valid only during each
/// read. Copies and burst extraction require a destination policy and use the
/// separate desktop import workflow.
pub fn import_managed_dir(
    catalog: &Catalog,
    root: &str,
    directory: &Path,
    recursive: bool,
    rolls: RollPolicy,
) -> Result<ImportReport> {
    let resolver = catalog
        .resolver
        .as_ref()
        .ok_or_else(|| Unavailable::new(UnavailableKind::Offline, "no location resolver"))?;
    let binding = if crate::organization::enabled(&catalog.conn)? {
        catalog
            .conn
            .query_row(
                "SELECT binding FROM library_roots WHERE token=?",
                [root],
                |row| row.get::<_, String>(0),
            )
            .optional()?
    } else {
        None
    };
    let binding = binding.ok_or_else(|| {
        Unavailable::new(UnavailableKind::Offline, "managed root is not registered")
    })?;
    if !valid_relative(directory, true) {
        return Err(invalid_directory().into());
    }
    let source = Location::Managed {
        root: root.to_owned(),
        relative: directory.to_owned(),
    };
    let locations = resolver.enumerate(&source, recursive)?;
    for location in &locations {
        let Location::Managed {
            root: found,
            relative,
        } = &location
        else {
            return Err(invalid_directory().into());
        };
        let inside = relative.strip_prefix(directory).ok().is_some_and(|tail| {
            !tail.as_os_str().is_empty() && (recursive || tail.components().count() == 1)
        });
        if found != root || !valid_relative(relative, false) || !inside {
            return Err(invalid_directory().into());
        }
    }
    let mut report = ImportReport::default();
    let label = ManagedOriginal::new(root, directory, &binding);
    let import_id = catalog.begin_import(Some(&label.path))?;
    report.import_id = Some(import_id);
    let plan = ProbePlan::add(rolls);
    let cancel = AtomicBool::new(false);

    for location in locations {
        let Location::Managed { relative, .. } = &location else {
            unreachable!("validated above")
        };
        if !rpe_core::is_supported(relative) {
            continue;
        }
        let managed = ManagedOriginal::new(root, relative, &binding);
        let access = first_readable(resolver.access(&location).into_iter(), None);
        let file = match access {
            Ok(file) => file,
            Err(error) => {
                report.failed.push((managed.path, error.to_string()));
                continue;
            }
        };
        if let Some(mut probe) = probe_file(file.path(), &plan, &cancel) {
            let local_path = file.path().to_string_lossy();
            let label = managed.path.to_string_lossy();
            probe.path = managed.path.clone();
            for (path, reason) in probe.failed.iter_mut().chain(&mut probe.not_extracted) {
                *path = managed.path.clone();
                *reason = reason.replace(local_path.as_ref(), label.as_ref());
            }
            for candidate in &mut probe.candidates {
                candidate.new.path = managed.path.clone();
                candidate.new.filename = super::file_name(relative);
            }
            insert_located(
                catalog,
                probe,
                Some(import_id),
                &mut report,
                Some(&managed),
                Incoming::Unbound,
            )?;
        }
    }
    Ok(report)
}

fn invalid_directory() -> Unavailable {
    Unavailable::new(
        UnavailableKind::Permission,
        "location is outside the selected managed folder",
    )
}

/// Add a real file accessed through a host-owned lease. The selected bytes
/// must still have the expected identity when probed. Use the normal importer
/// for metadata, frame handling, deduplication and transactional insertion.
/// The file is never copied or altered and the lease lasts until insertion.
pub fn import_referenced_file(
    catalog: &Catalog,
    file: &ResolvedFile,
    expected_hash: &str,
    import_id: crate::ImportId,
    rolls: RollPolicy,
    cancel: &AtomicBool,
) -> Result<ImportReport> {
    referenced_file(
        catalog,
        file,
        expected_hash,
        import_id,
        rolls,
        cancel,
        Incoming::Bound,
    )
}

/// Resume an interrupted import without restoring previously hidden assets.
pub fn recover_referenced_file(
    catalog: &Catalog,
    file: &ResolvedFile,
    expected_hash: &str,
    import_id: crate::ImportId,
    rolls: RollPolicy,
    cancel: &AtomicBool,
) -> Result<ImportReport> {
    referenced_file(
        catalog,
        file,
        expected_hash,
        import_id,
        rolls,
        cancel,
        Incoming::Recovery,
    )
}

fn referenced_file(
    catalog: &Catalog,
    file: &ResolvedFile,
    expected_hash: &str,
    import_id: crate::ImportId,
    rolls: RollPolicy,
    cancel: &AtomicBool,
    incoming: Incoming,
) -> Result<ImportReport> {
    let path = file.path();
    let mut report = ImportReport::default();
    if !path.is_absolute() || !rpe_core::is_supported(path) {
        return Err(Unavailable::new(UnavailableKind::Permission, "invalid original path").into());
    }
    let plan = ProbePlan::add(rolls);
    let Some(probed) = probe_file(path, &plan, cancel) else {
        return Ok(report);
    };
    if cancel.load(Ordering::Relaxed) {
        return Ok(report);
    }
    if probed
        .candidates
        .iter()
        .any(|candidate| candidate.new.content_hash != expected_hash)
    {
        return Err(Unavailable::new(
            UnavailableKind::Damaged,
            "original contents changed during import",
        )
        .into());
    }
    // A path may have been reused for different bytes. Keep its former photo
    // and edits until the user has reconnected or explicitly relinked it.
    if catalog
        .find_by_path(path)?
        .is_some_and(|asset| asset.content_hash != expected_hash)
    {
        return Err(Unavailable::new(
            UnavailableKind::Damaged,
            "A different photo uses this file path. Choose a different name or folder for the new file, then import it again.",
        )
        .into());
    }
    report.import_id = Some(import_id);
    insert_located(
        catalog,
        probed,
        Some(import_id),
        &mut report,
        None,
        incoming,
    )?;
    Ok(report)
}
