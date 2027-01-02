//! Owned staging files for destinations that require atomic publication.
use super::{
    claim::{flush, holds},
    FileIdentity,
};
use crate::import::hash_reader_until;
use std::{
    fs::File,
    io::{self, Seek, SeekFrom},
    path::Path,
};

#[derive(Debug)]
pub(super) struct AtomicStage(pub File);

impl AtomicStage {
    pub(super) fn check_path(&self, path: &Path) -> io::Result<()> {
        if holds(path, &self.0)? {
            Ok(())
        } else {
            Err(io::Error::other("the staged file was replaced"))
        }
    }

    pub(super) fn rewind_for_write(&mut self, path: &Path) -> io::Result<&mut File> {
        self.check_path(path)?;
        self.0.set_len(0)?;
        self.0.seek(SeekFrom::Start(0))?;
        Ok(&mut self.0)
    }

    pub(super) fn verified_identity(
        &self,
        path: &Path,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<FileIdentity> {
        self.check_path(path)?;
        flush(&self.0)?;
        // Read the exact file created exclusively, even if its pathname has
        // changed. The identity checker also rechecks the named entry.
        let mut reader = self.0.try_clone()?;
        reader.seek(SeekFrom::Start(0))?;
        let identity = FileIdentity::hash_with(path, |_| hash_reader_until(reader, cancelled))?;
        self.check_path(path)?;
        Ok(identity)
    }
}
