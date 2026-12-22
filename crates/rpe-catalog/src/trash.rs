//! One batch of files on its way to the Trash or Recycle Bin.
//!
//! The caller supplies the call that moves a file. A [`Trash`] puts the
//! Recycle Bin check in front of it, so a file only goes where it can come back
//! from, and counts what the batch has already sent, so a large batch cannot
//! push its own first files out of the bin.

use std::collections::hash_map::{Entry, HashMap};
use std::path::{Path, PathBuf};

use crate::recycle_bin::{refusal, BinState, RecycleBins, SystemBins};

type Sent = std::result::Result<(), String>;

/// Added to each file's size when counting what a batch sent. Windows also
/// stores a small record per file, and may count whole clusters.
const PER_FILE: u64 = 128 * 1024;

pub struct Trash<'a> {
    send: Box<dyn Fn(&Path) -> Sent + 'a>,
    bins: Box<dyn RecycleBins + 'a>,
    /// Bytes in each drive's bin, this batch included. Asking Windows takes up
    /// to a quarter of a second, so it is asked once per drive.
    used: HashMap<PathBuf, u64>,
}

impl<'a> Trash<'a> {
    /// `send` moves one file to the Trash or Recycle Bin, or says why it could
    /// not. Create a new `Trash` for each batch.
    pub fn new(send: impl Fn(&Path) -> Sent + 'a) -> Trash<'a> {
        Trash::with_bins(send, SystemBins)
    }

    /// Like [`Trash::new`] with other Recycle Bin settings than this computer's.
    pub fn with_bins(send: impl Fn(&Path) -> Sent + 'a, bins: impl RecycleBins + 'a) -> Trash<'a> {
        Trash {
            send: Box::new(send),
            bins: Box::new(bins),
            used: HashMap::new(),
        }
    }

    /// Move one file. Fails, leaving the file alone, when it could not be
    /// restored from there or is still in place afterwards.
    pub(crate) fn take(&mut self, path: &Path) -> Sent {
        self.reserve(path)?;
        (self.send)(path)?;
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            _ => Err("the file could not be moved to the Trash".into()),
        }
    }

    /// Check that the bin has room for `path` and count it as used. A file that
    /// then fails to move is still counted, which can only refuse too much.
    fn reserve(&mut self, path: &Path) -> Sent {
        let unreadable =
            |_| "the Recycle Bin settings could not be read, so the file was kept".to_string();
        let settings = match self.bins.bin_for(path).map_err(unreadable)? {
            BinState::Limited(settings) => settings,
            BinState::Absent => {
                return Err("this drive has no Recycle Bin, so the file was kept".into())
            }
            BinState::TrashDecides => return Ok(()),
        };
        let size = std::fs::symlink_metadata(path).map_err(unreadable)?.len();
        let used = match self.used.entry(settings.volume.clone()) {
            Entry::Occupied(used) => used.into_mut(),
            Entry::Vacant(unknown) => {
                let used = self.bins.used_bytes(&settings.volume);
                unknown.insert(used.map_err(unreadable)?)
            }
        };
        if let Some(reason) = refusal(&settings, *used, size) {
            return Err(reason.into());
        }
        *used = used.saturating_add(size).saturating_add(PER_FILE);
        Ok(())
    }
}

#[cfg(test)]
#[path = "trash_tests.rs"]
mod tests;
