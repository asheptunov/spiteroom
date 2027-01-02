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
            None => catalog.find_by_hash_and_frame(&new.content_hash, new.frame_index)?,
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
