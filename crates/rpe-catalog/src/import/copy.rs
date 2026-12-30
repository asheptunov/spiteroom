//! Copy mode: landing a probed file at the import's destination.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::extract::file_name;
use super::landing::{copy_into, CreatedFile, Landed};
use super::{dated_subdir, ProbePlan, ProbedFile};

/// Where the library holds some bytes, and the file behind that if this run
/// wrote it.
#[derive(Clone)]
pub(super) struct Known {
    pub(super) path: PathBuf,
    pub(super) created: Option<Arc<CreatedFile>>,
    pub(super) companions: Vec<Arc<CreatedFile>>,
}

#[derive(Default)]
pub(super) struct ManagedCopies {
    reservations: crate::rename::organize::Reservations,
    sources: crate::rename::sidecar::Folders,
}

fn land(src: &Path, dir: &Path, hash: &str, plan: &ProbePlan) -> Result<Known, String> {
    let mut companions = vec![];
    let mut target = dir.to_owned();
    if let Some(dest) = &plan.destination {
        let mut batch = plan.copies.lock().unwrap();
        target = batch
            .reservations
            .reserve(dest, src, dir)
            .map_err(|e| e.to_string())?;
        let folder = src.parent().ok_or("Missing source folder.")?;
        let photo = file_name(src);
        let sidecars = batch.sources.sidecars(folder, &photo);
        if sidecars.by_stem.len() > 1 || sidecars.by_name.len() > 1 {
            return Err(format!("Check the matching XMP files for {photo}."));
        }
        // Publish companions first. The same cleanup guards as the RAW
        // remove our copies on cancellation, duplicate or insert failure.
        for name in sidecars.all() {
            let from = folder.join(name);
            if !std::fs::symlink_metadata(&from)
                .map_err(|e| e.to_string())?
                .is_file()
            {
                return Err(format!("Check the linked companion {name}."));
            }
            let digest = super::hash_file(&from).map_err(|e| e.to_string())?;
            let expected = target.join(name);
            match copy_into(&from, &target, &digest, plan)? {
                Landed::Created(file) if file.path() == expected => companions.push(file),
                Landed::Existing(path) if path == expected => {}
                _ => return Err(format!("Another file took the name {name}.")),
            }
        }
    }
    let (path, created) = match copy_into(src, &target, hash, plan)? {
        Landed::Existing(path) => (path, None),
        Landed::Created(file) => (file.path().to_owned(), Some(file)),
    };
    if plan.destination.is_some() && path.file_name() != src.file_name() {
        return Err("Another file took the destination name. Try importing again.".into());
    }
    Ok(Known {
        path,
        created,
        companions,
    })
}

/// Land a probed file at its Copy destination and re-point every candidate
/// frame at the copy. Bytes the library already holds (or that landed earlier
/// this run) are pointed at their existing home instead of copied again. Any
/// failure turns the whole file into a failed entry. The source is never
/// modified either way.
pub(super) fn stage_copy(file: &mut ProbedFile, dest: &Path, dated: bool, plan: &ProbePlan) {
    // Nothing probed (whole-file failure) → nothing to copy.
    let Some(first) = file.candidates.first() else {
        return;
    };
    let hash = first.new.content_hash.clone();
    // The lock is held across the copy on purpose: it makes identical files
    // within one run land exactly one copy (lookup and insert are atomic),
    // and serializing the writes costs nothing — copies to one disk don't
    // parallelize, and the CPU-heavy hash/probe work stays parallel.
    let mut known = plan.known.lock().unwrap();
    if let Some(home) = known.get(&hash).cloned() {
        drop(known);
        repoint(file, &home);
        return;
    }
    let dir = if dated {
        dest.join(dated_subdir(first.new.captured_at.as_deref(), &file.path))
    } else {
        dest.to_path_buf()
    };
    let home = match land(&file.path, &dir, &hash, plan) {
        Ok(home) => home,
        Err(reason) => {
            file.candidates.clear();
            file.failed
                .push((file.path.clone(), format!("copy: {reason}")));
            return;
        }
    };
    known.insert(hash, home.clone());
    drop(known);
    repoint(file, &home);
}

/// Re-point every candidate frame of `file` at `home` (the copy, or the
/// library's existing home for these bytes).
fn repoint(file: &mut ProbedFile, home: &Known) {
    file.copied = home.created.is_some();
    file.companions.clone_from(&home.companions);
    for cand in &mut file.candidates {
        cand.new.path = home.path.clone();
        cand.new.filename = file_name(&home.path);
        cand.created = home.created.clone();
    }
}
