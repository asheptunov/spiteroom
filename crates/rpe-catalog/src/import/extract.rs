//! Splitting a burst into one DNG per frame. All or nothing: unless every frame
//! the file holds was read, extracted and verified, nothing is kept and the
//! burst is imported as the single file it already is.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::landing::{publish, seal, Staging};
use super::{dated_subdir, FileHandling, ProbePlan, ProbedFile, RollPolicy};
use crate::originals::{roll_origin, BurstOriginal, Stamp};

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
    let original = BurstOriginal {
        path: file.path.clone(),
        content_hash: hash,
        frames: file.frames,
        file_size: file.candidates[0].new.file_size,
    };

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
        FileHandling::Add => file.original = Some(original),
    }
    Extraction::Done
}

/// Extract, verify, then publish every frame. `Ok(false)` if cancelled. Dropping
/// the staging folder and any published files undoes a partial attempt.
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
    let staging = Staging::new(&dir)?;
    let mut staged = Vec::new();
    for cand in &file.candidates {
        if cancel.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let frame = cand.new.frame_index as usize;
        let name = format!("{stem}_{frame:03}.dng");
        let path = staging.path(&name);
        plan.backend
            .extract_frame(&file.path, frame, &path)
            .map_err(|e| format!("frame {}: {e}", frame + 1))?;
        let hash = seal(&path)?;
        let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
        staged.push((name, path, hash, size));
    }
    if Stamp::of(&file.path) != file.stamp {
        return Err("the burst changed while it was being read".into());
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(false);
    }
    let mut created = Vec::new();
    for (name, path, hash, _) in &staged {
        created.push(Arc::new(publish(path, &dir, name, hash)?));
    }

    let frames = created.into_iter().zip(staged).zip(origins);
    for (cand, ((dng, (_, _, hash, size)), origin)) in file.candidates.iter_mut().zip(frames) {
        cand.new.path = dng.path().to_path_buf();
        cand.new.filename = file_name(dng.path());
        cand.new.content_hash = hash;
        cand.new.file_size = size;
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
