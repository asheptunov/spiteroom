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
    let home = match copy_into(&file.path, &dir, &hash, plan) {
        Ok(Landed::Existing(path)) => Known {
            path,
            created: None,
        },
        Ok(Landed::Created(created)) => Known {
            path: created.path().to_path_buf(),
            created: Some(created),
        },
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
    for cand in &mut file.candidates {
        cand.new.path = home.path.clone();
        cand.new.filename = file_name(&home.path);
        cand.created = home.created.clone();
    }
}
