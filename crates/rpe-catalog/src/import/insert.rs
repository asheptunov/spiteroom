//! The serial stage of an import: probed files become catalog entries.

use rusqlite::{params, Transaction, TransactionBehavior};

use super::located::ManagedOriginal;
#[cfg(doc)]
use super::ProbePlan;
use super::{ImportReport, ProbedFile};
use crate::error::Result;
use crate::model::ImportId;
use crate::store::{insert_asset_in, Catalog};

/// Fold one probed file into the catalog, all of its frames or none, deduping
/// by (hash, frame): frames of one roll share the file's hash, so hash alone
/// would treat every frame after the first as a duplicate. Updates `report`
/// exactly as the blocking import functions do. `import_id` stamps every newly
/// inserted asset; a frame that is already catalogued keeps whichever import
/// first brought it in.
///
/// Files this import wrote belong to the catalog only once the entries are
/// committed. On an error, and for frames that turn out to be duplicates, they
/// are removed again once nothing refers to them; [`ProbePlan::left_behind`]
/// has those that could not be.
pub fn insert_probed(
    catalog: &Catalog,
    file: ProbedFile,
    import_id: Option<ImportId>,
    report: &mut ImportReport,
) -> Result<()> {
    insert_located(catalog, file, import_id, report, None, Incoming::Unbound)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Incoming {
    Unbound,
    Bound,
    Recovery,
}

pub(super) fn insert_located(
    catalog: &Catalog,
    mut file: ProbedFile,
    import_id: Option<ImportId>,
    report: &mut ImportReport,
    managed: Option<&ManagedOriginal>,
    incoming: Incoming,
) -> Result<()> {
    report.rolls_detected += usize::from(file.frames > 1);
    report.failed.append(&mut file.failed);
    report.not_extracted.append(&mut file.not_extracted);

    let landed = match insert_frames(catalog, &file, import_id, managed, incoming) {
        Ok(landed) => landed,
        Err(e) => {
            let reason = format!("could not be added to the catalog: {e}");
            report.failed.push((file.path.clone(), reason));
            return Err(e);
        }
    };
    let added = !landed.imported.is_empty();
    if added {
        for sidecar in &file.companions {
            sidecar.keep();
        }
    }
    // Identical photos share a copy, which counts for the first one catalogued.
    report.copied += usize::from(file.copied && landed.files_kept > 0);
    report.rolls_extracted += usize::from(file.extracted && added);
    if file.frames > 1 {
        report.roll_frames_imported += landed.imported.len();
    }
    report.imported.extend(landed.imported);
    report.restored += landed.restored;
    report.skipped_duplicates += landed.duplicates;
    report.failed.extend(landed.unavailable);
    report.extracted_bursts.extend(file.original.take());
    Ok(())
}

#[derive(Default)]
struct Frames {
    /// Files this import wrote that the catalog now owns.
    files_kept: usize,
    imported: Vec<crate::AssetId>,
    restored: usize,
    duplicates: usize,
    /// One entry at most: a burst's frames share the explanation.
    unavailable: Option<(std::path::PathBuf, String)>,
}

fn insert_frames(
    catalog: &Catalog,
    file: &ProbedFile,
    import_id: Option<ImportId>,
    managed: Option<&ManagedOriginal>,
    incoming: Incoming,
) -> Result<Frames> {
    let v2 = crate::v2_choice::ready_for_import(catalog)?;
    let tx = Transaction::new_unchecked(&catalog.conn, TransactionBehavior::Immediate)?;
    let mut frames = Frames::default();
    let mut used = Vec::new();
    for cand in &file.candidates {
        // An extracted frame has its own bytes, so only its provenance can
        // recognise the same burst imported again.
        let new = &cand.new;
        let existing = match &new.roll_origin {
            Some(origin) => catalog.find_by_roll_origin(origin)?,
            None => content_match(catalog, new, file)?,
        };
        let written = cand.created.as_ref();
        // Another import may have found the file this one wrote and catalogued
        // it already. Then it must survive whatever happens here.
        if let (Some(file), Some(existing)) = (written, &existing) {
            if file.path() == existing.path {
                file.keep();
            }
        }
        match existing {
            // Re-importing a hidden asset restores it in place (#231); its row
            // and develop state were never touched while hidden.
            Some(existing) if existing.hidden && incoming != Incoming::Recovery => {
                tx.execute(
                    "UPDATE assets SET hidden = 0 WHERE id = ?1",
                    params![existing.id],
                )?;
                frames.restored += 1;
            }
            // Calling this a duplicate would suggest that the photo is safely
            // in the library. A host that has already bound this exact input
            // can resolve the existing photo through its new local grant.
            Some(existing) if incoming == Incoming::Unbound && !existing_available(catalog, &existing) => frames.unavailable = Some((
                file.path.clone(),
                format!(
                    "already in the catalog, but {} is unavailable. Reconnect its drive or locate the photo",
                    existing.path.display()
                ),
            )),
            Some(_) => frames.duplicates += 1,
            None => {
                let mut new = new.clone();
                new.import_id = import_id;
                if let Some(minor) = v2 {
                    if new.develop.upgrade_process() {
                        new.develop.v2_minor = minor;
                    }
                }
                let id = insert_asset_in(&tx, catalog, &new)?;
                if let (Some(manual),Some(_))=(&file.manual,file.group) {
                    manual.assign(&tx,id,new.captured_at.as_deref(),import_id)?;
                } else if let Some(minutes)=file.group {
                    crate::shoots::assign(&tx, id, new.captured_at.as_deref(),minutes)?;
                }
                if let Some(dest) = &file.destination {
                    dest.record(&tx, id, &new.path)?;
                }
                if let Some(managed) = managed {
                    managed.record(&tx, id)?;
                }
                frames.imported.push(id);
                used.extend(written);
            }
        }
    }
    tx.commit()?;
    frames.files_kept = used.into_iter().filter(|created| created.keep()).count();
    Ok(frames)
}

fn existing_available(catalog: &Catalog, existing: &crate::Asset) -> bool {
    if catalog.resolver.is_none() {
        existing.path.exists()
    } else {
        catalog.resolve_original(existing.id).is_ok()
    }
}

/// Run inside the serial write transaction. A reviewed alternate path can
/// bypass only the content match, never path identity or a hidden restore.
fn content_match(
    catalog: &Catalog,
    new: &crate::NewAsset,
    file: &ProbedFile,
) -> Result<Option<crate::Asset>> {
    let allow = file.allow_distinct_content_duplicate
        && file.frames == 1
        && file.stamp.is_some()
        && !file.copied
        && !file.extracted;
    let path = new.path.to_string_lossy();
    let canonical = if allow {
        new.path.canonicalize().ok()
    } else {
        None
    };
    let canonical = canonical.as_deref().map(std::path::Path::to_string_lossy);
    let mut matches = catalog.conn.prepare_cached(if allow {
        "SELECT id, path, hidden FROM assets
         WHERE frame_index = ?2 AND (content_hash = ?1 OR path = ?3 OR path = ?4)
         ORDER BY (path = ?3 OR path = ?4) DESC, hidden DESC, id"
    } else {
        "SELECT id, path, hidden FROM assets WHERE content_hash = ?1 AND frame_index = ?2
         ORDER BY (path = ?3 OR path = ?4) DESC, hidden DESC, id"
    })?;
    let mut rows = matches.query(params![
        new.content_hash,
        new.frame_index,
        path,
        canonical.as_deref().unwrap_or(&path)
    ])?;
    let mut bypassed = None;
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        let old = std::path::PathBuf::from(row.get::<_, String>(1)?);
        let hidden: bool = row.get(2)?;
        if !allow || old == new.path || hidden || !distinct_originals(&old, &new.path) {
            let mut existing = catalog.get(id)?;
            if let Some(asset) = &mut existing {
                // A different replacement file at a catalogued path is not a
                // restore of the hidden original.
                if asset.content_hash != new.content_hash {
                    asset.hidden = false;
                }
            }
            return Ok(existing);
        }
        bypassed.get_or_insert(id);
    }
    if let Some(id) = bypassed {
        let stable = file.identity.as_ref().is_some_and(|identity| {
            identity
                .recheck(&new.path, crate::file_ops::CheckDepth::Content)
                .is_ok_and(crate::file_ops::Recheck::is_same)
        });
        if !stable {
            return catalog.get(id);
        }
    }
    Ok(None)
}

fn distinct_originals(old: &std::path::Path, incoming: &std::path::Path) -> bool {
    let (Ok(old), Ok(incoming)) = (old.canonicalize(), incoming.canonicalize()) else {
        return false;
    };
    if old == incoming {
        return false;
    }
    use crate::file_ops::FileIdentity;
    match (FileIdentity::read(&old), FileIdentity::read(&incoming)) {
        (Ok(old), Ok(incoming)) => old.proves_different_file(&incoming),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{file_ops::FileIdentity, import::Candidate, NewAsset};
    use std::path::Path;

    fn probed_photo(path: &Path, allow: bool) -> ProbedFile {
        let identity = FileIdentity::read_with_hash(path).unwrap();
        ProbedFile {
            companions: vec![],
            manual: None,
            group: None,
            destination: None,
            path: path.to_owned(),
            candidates: vec![Candidate {
                new: NewAsset {
                    path: path.to_owned(),
                    filename: path.file_name().unwrap().to_string_lossy().into_owned(),
                    content_hash: identity.sha256().unwrap().into(),
                    file_size: identity.size(),
                    captured_at: None,
                    metadata: rpe_core::ImageMetadata {
                        make: "Test".into(),
                        model: "Test".into(),
                        lens: None,
                        iso: None,
                        shutter_speed: None,
                        aperture: None,
                        focal_length: None,
                        captured_at: None,
                        orientation: rpe_core::Orientation::Normal,
                        width: 1,
                        height: 1,
                        cfa_pattern: "RGGB".into(),
                        cpp: 1,
                        bits_per_sample: 16,
                        white_level: 1,
                        black_levels: vec![0.0; 4],
                        wb_coeffs: [1.0; 4],
                        color_matrix: [[0.0; 3]; 3],
                        active_area: None,
                        crop_area: None,
                        gps: None,
                        copyright: None,
                        artist: None,
                    },
                    develop: Default::default(),
                    frame_index: 0,
                    import_id: None,
                    roll_origin: None,
                },
                created: None,
            }],
            failed: vec![],
            not_extracted: vec![],
            frames: 1,
            stamp: Some(identity.clone()),
            identity: Some(identity),
            copied: false,
            allow_distinct_content_duplicate: allow,
            extracted: false,
            original: None,
        }
    }

    fn import_photo(catalog: &Catalog, path: &Path, allow: bool) -> ImportReport {
        let mut report = ImportReport::default();
        insert_probed(catalog, probed_photo(path, allow), None, &mut report).unwrap();
        report
    }

    #[test]
    fn opted_in_content_duplicates_require_distinct_paths_and_protect_hidden_photos() {
        let dir = tempfile::tempdir().unwrap();
        let [a, b, c, alias] =
            ["a.arw", "b.arw", "c.arw", "alias.arw"].map(|name| dir.path().join(name));
        for path in [&a, &b, &c] {
            std::fs::write(path, b"identical contents").unwrap();
        }
        std::fs::hard_link(&b, &alias).unwrap();
        let catalog = Catalog::open_in_memory().unwrap();
        let original = import_photo(&catalog, &a, false).imported[0];
        assert_eq!(import_photo(&catalog, &b, false).skipped_duplicates, 1);
        let opted_in = import_photo(&catalog, &b, true);
        // Some platforms and volumes do not provide persistent physical IDs.
        if !distinct_originals(&a, &b) {
            assert_eq!(opted_in.skipped_duplicates, 1);
            assert!(opted_in.imported.is_empty());
            assert_eq!(import_photo(&catalog, &a, true).skipped_duplicates, 1);
            assert_eq!(import_photo(&catalog, &alias, true).skipped_duplicates, 1);
            catalog.hide_assets(&[original]).unwrap();
            assert_eq!(import_photo(&catalog, &c, true).restored, 1);
            return;
        }
        let alternate = opted_in.imported[0];
        assert_ne!(original, alternate);
        assert_eq!(import_photo(&catalog, &b, true).skipped_duplicates, 1);
        assert_eq!(import_photo(&catalog, &alias, true).skipped_duplicates, 1);

        catalog.hide_assets(&[original]).unwrap();
        let restored = import_photo(&catalog, &c, true);
        assert_eq!(restored.restored, 1);
        assert!(restored.imported.is_empty());
        assert!(!catalog.get(original).unwrap().unwrap().hidden);
        assert_eq!(import_photo(&catalog, &c, true).imported.len(), 1);

        catalog.hide_assets(&[alternate]).unwrap();
        std::fs::write(&b, b"externally replaced file").unwrap();
        let replaced = import_photo(&catalog, &b, true);
        assert_eq!(replaced.skipped_duplicates, 1);
        assert_eq!(replaced.restored, 0);
        assert!(catalog.get(alternate).unwrap().unwrap().hidden);
        assert_eq!(std::fs::read(&b).unwrap(), b"externally replaced file");
    }
    #[test]
    fn opted_in_content_duplicates_recheck_bytes_even_if_mtime_is_restored() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.arw");
        let b = dir.path().join("b.arw");
        for path in [&a, &b] {
            std::fs::write(path, b"same").unwrap();
        }
        let catalog = Catalog::open_in_memory().unwrap();
        let original = import_photo(&catalog, &a, false).imported[0];
        let probed = probed_photo(&b, true);
        let modified = std::fs::metadata(&b).unwrap().modified().unwrap();
        std::fs::write(&b, b"swap").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&b)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(modified))
            .unwrap();
        assert_eq!(std::fs::metadata(&b).unwrap().modified().unwrap(), modified);
        let mut report = ImportReport::default();
        insert_probed(&catalog, probed, None, &mut report).unwrap();
        assert!(report.imported.is_empty());
        assert_eq!(report.skipped_duplicates, 1);
        assert_eq!(catalog.get(original).unwrap().unwrap().path, a);
        assert_eq!(std::fs::read(b).unwrap(), b"swap");
    }
}
