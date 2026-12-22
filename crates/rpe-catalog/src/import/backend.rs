//! The slow or fallible engine and disk steps of an import, behind a seam.
//!
//! Production always uses [`SystemBackend`]. Tests substitute one that fails a
//! chosen frame, tears a copy short, or holds two workers at the same step, so
//! every fault is deterministic and none needs a full disk or a real burst.

use std::path::Path;

use rpe_core::ImageMetadata;

use crate::file_ops::{PublishedFile, Removal};

type StepResult<T> = std::result::Result<T, String>;

/// Everything an import does to a file that can fail part-way.
pub trait ImportBackend: Send + Sync {
    fn frame_count(&self, path: &Path) -> StepResult<usize> {
        rpe_core::frame_count(path).map_err(|e| e.to_string())
    }

    fn probe_frame(&self, path: &Path, frame: usize) -> StepResult<ImageMetadata> {
        rpe_core::probe_frame(path, frame).map_err(|e| e.to_string())
    }

    /// Write `frame` of `src` to `dst` as a DNG whose samples are verified to
    /// be identical to the source frame's.
    fn extract_frame(&self, src: &Path, frame: usize, dst: &Path) -> StepResult<()> {
        rpe_core::extract_frame_to_dng(src, frame, dst).map_err(|e| e.to_string())
    }

    fn copy(&self, src: &Path, dst: &Path) -> std::io::Result<()> {
        std::fs::copy(src, dst).map(drop)
    }

    /// Remove a file this import wrote and no longer needs. Some drives cannot
    /// do that safely, and then the file stays.
    fn discard(&self, file: PublishedFile) -> std::io::Result<Removal> {
        file.discard()
    }
}

/// The real engine and file system.
pub struct SystemBackend;

impl ImportBackend for SystemBackend {}
