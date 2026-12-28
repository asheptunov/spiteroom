//! Splitting a burst into one DNG per frame. All or nothing: unless every frame
//! the file holds was read, extracted and verified, nothing is kept and the
//! burst is imported as the single file it already is.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::landing::{publish, start, Landed};
use super::{dated_subdir, FileHandling, ProbePlan, ProbedFile, RollPolicy};
use crate::file_ops::{FileIdentity, OnCollision};
use crate::originals::{roll_origin, BurstOriginal};

pub(super) enum Extraction {
    /// Not asked for, or not a burst.
    NotNeeded,
    Done,
    Cancelled,
    /// Nothing was kept; the caller imports the burst whole.
    Failed(String),
}

pub(super) fn extract_roll(
    file: &mut ProbedFile,
    plan: &ProbePlan,
    cancel: &AtomicBool,
) -> Extraction {
    let options = &plan.options;
    // First and Skip leave frames out on purpose, so they never extract.
    if !options.extract_frames || file.frames < 2 || options.rolls != RollPolicy::Unpack {
        return Extraction::NotNeeded;
    }
    if file.candidates.len() != file.frames {
        let unread = file.frames - file.candidates.len();
        return Extraction::Failed(format!("{unread} of {} frames unreadable", file.frames));
    }
    let hash = file.candidates[0].new.content_hash.clone();
    let origins: Vec<_> = file
        .candidates
        .iter()
        .map(|c| roll_origin(&hash, c.new.frame_index))
        .collect();

    if origins.iter().all(|o| plan.extracted.contains(o)) {
        // An earlier import did this; the origins alone identify the frames.
        for (cand, origin) in file.candidates.iter_mut().zip(origins) {
            cand.new.roll_origin = Some(origin);
        }
    } else {
        match extract_frames(file, plan, cancel, origins) {
            Ok(true) => file.extracted = true,
            Ok(false) => return Extraction::Cancelled,
            Err(reason) => return Extraction::Failed(reason),
        }
    }
    match &options.handling {
        FileHandling::Copy { .. } => file.copied = file.extracted,
        // Without an identity (a symbolic link) removal is never offered.
        FileHandling::Add => {
            file.original = file.identity.clone().map(|identity| BurstOriginal {
                path: file.path.clone(),
                frames: file.frames,
                identity,
            })
        }
    }
    Extraction::Done
}

/// Extract, verify, then publish every frame. `Ok(false)` if cancelled. Dropping
/// the private files and any published ones undoes a partial attempt.
fn extract_frames(
    file: &mut ProbedFile,
    plan: &ProbePlan,
    cancel: &AtomicBool,
    origins: Vec<String>,
) -> Result<bool, String> {
    let dir = extraction_dir(file, &plan.options.handling).ok_or("no folder to extract into")?;
    let stem = file
        .path
        .file_stem()
        .map_or_else(|| "frame".into(), |s| s.to_string_lossy().into_owned());
    let mut pending = Vec::new();
    for cand in &file.candidates {
        if cancel.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let frame = cand.new.frame_index as usize;
        let dng = start(&dir, plan)?;
        plan.backend
            .extract_frame(&file.path, frame, dng.path())
            .map_err(|e| format!("frame {}: {e}", frame + 1))?;
        // The private file exists from the start, so check that it was filled.
        if FileIdentity::read(dng.path()).map_or(0, |file| file.size()) == 0 {
            return Err(format!("frame {}: no DNG was written", frame + 1));
        }
        pending.push((format!("{stem}_{frame:03}.dng"), dng));
    }
    if FileIdentity::read(&file.path).ok() != file.stamp {
        return Err("the burst changed while it was being read".into());
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(false);
    }
    let mut created = Vec::new();
    for (name, dng) in pending {
        match publish(dng, name.as_ref(), OnCollision::Suffix, plan)? {
            Landed::Created(dng) => created.push(dng),
            // Suffixing never reuses a file. One that did would not be this
            // burst's own, so it could not stand in for the original.
            Landed::Existing(path) => return Err(format!("{} already exists", path.display())),
        }
    }

    for ((cand, dng), origin) in file.candidates.iter_mut().zip(created).zip(origins) {
        cand.new.path = dng.path().to_path_buf();
        cand.new.filename = file_name(dng.path());
        cand.new.content_hash = dng.identity().sha256().unwrap_or_default().to_string();
        cand.new.file_size = dng.identity().size();
        cand.new.frame_index = 0;
        cand.new.roll_origin = Some(origin);
        cand.created = Some(dng);
    }
    Ok(true)
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The Copy destination, or the burst's own folder when adding in place.
fn extraction_dir(file: &ProbedFile, handling: &FileHandling) -> Option<PathBuf> {
    match handling {
        FileHandling::Copy { dest, dated: false } => Some(dest.clone()),
        FileHandling::Copy { dest, dated: true } => {
            let captured = file.candidates[0].new.captured_at.as_deref();
            Some(dest.join(dated_subdir(captured, &file.path)))
        }
        FileHandling::Add => file.path.parent().map(Path::to_path_buf),
    }
}
