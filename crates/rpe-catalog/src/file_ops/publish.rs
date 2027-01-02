//! Creating new files without overwriting anything or exposing partial ones.
use super::{
    atomic::AtomicStage,
    claim::{claim, copy_contents, flush, CopyStep},
    remove_if_same, rename_noreplace, FileIdentity, Removal, RenameError,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    hash::{BuildHasher, Hasher, RandomState},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

const PRIVATE_PREFIX: &str = env!("RPE_BRAND_PRIVATE_PREFIX");
const PRIVATE_SUFFIX: &str = ".partial";
const MAX_SUFFIX: u32 = 10_000;

/// The steps that tests replace to act like another filesystem or to fail.
struct Steps<'a> {
    rename: &'a dyn Fn(&Path, &Path) -> Result<(), RenameError>,
    copy: CopyStep<'a>,
    cancelled: &'a dyn Fn() -> bool,
}

#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error("could not write {}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    /// The bytes on disk are not the expected ones.
    #[error("{} failed verification", path.display())]
    VerificationFailed { path: PathBuf },
    #[error(transparent)]
    Rename(#[from] RenameError),
    #[error("no free name for {} in {}", name.display(), dir.display())]
    NoFreeName { name: PathBuf, dir: PathBuf },
}

/// What to do when the requested name is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnCollision {
    /// Take the next free name: `photo-1.arw`, `photo-2.arw` and so on.
    Suffix,
    /// The same, but if a file in the way holds identical bytes, use that file.
    ReuseIdentical,
}

/// How [`PendingFile::publish`] ended.
#[derive(Debug)]
#[must_use]
pub enum Publication {
    Created(PublishedFile),
    /// An identical file was already here. This operation did not create it and
    /// never removes it.
    Existing(PathBuf),
}

/// A file being written under a private name in its destination folder.
///
/// Dropping it deletes the private file, so every early return cleans up. After
/// a crash the file remains, but it has no photo extension and
/// [`is_partial_name`] recognises it.
#[derive(Debug)]
pub struct PendingFile {
    path: PathBuf,
    expected: Option<String>,
    atomic: Option<AtomicStage>,
}

impl PendingFile {
    /// Create an empty private file in `dir`, which must exist.
    pub fn create(dir: &Path) -> Result<Self, PublishError> {
        Self::create_with_mode(dir, false)
    }

    /// Create a staging file for atomic publication only. Use `copy_from` to
    /// write it. The exclusive handle remains open until publication or cleanup.
    /// Filesystems without exclusive rename support refuse publication.
    pub fn create_atomic(dir: &Path) -> Result<Self, PublishError> {
        Self::create_with_mode(dir, true)
    }

    fn create_with_mode(dir: &Path, atomic: bool) -> Result<Self, PublishError> {
        loop {
            let path = dir.join(private_name());
            match OpenOptions::new()
                .write(true)
                .read(atomic)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        expected: None,
                        atomic: atomic.then_some(AtomicStage(file)),
                    })
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(source) => return Err(PublishError::Io { path, source }),
            }
        }
    }

    /// Where to write, for encoders that take a path. Close the file before
    /// calling [`PendingFile::publish`]. For atomic staging use `copy_from` instead.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Require these contents when publishing, as lowercase hexadecimal.
    pub fn expect_sha256(&mut self, sha256: impl Into<String>) {
        self.expected = Some(sha256.into());
    }

    /// Replace the contents with everything from `reader`. Publishing then checks
    /// the file on disk against the bytes read here.
    ///
    /// Fails if the bytes differ from an earlier [`PendingFile::expect_sha256`],
    /// for example because the source changed after it was scanned. To cancel,
    /// return an error from `reader`. Pass the source's modification date to keep
    /// it where the filesystem allows.
    pub fn copy_from(
        &mut self,
        mut reader: impl Read,
        modified: Option<SystemTime>,
    ) -> Result<(), PublishError> {
        let sha256 = self
            .write_contents(&mut reader, modified)
            .map_err(|source| self.io(source))?;
        if self.expected.as_ref().is_some_and(|e| *e != sha256) {
            return Err(self.verification_failed());
        }
        self.expected = Some(sha256);
        Ok(())
    }

    fn write_contents(
        &mut self,
        reader: &mut impl Read,
        modified: Option<SystemTime>,
    ) -> io::Result<String> {
        let mut conventional;
        let file = if let Some(atomic) = &mut self.atomic {
            atomic.rewind_for_write(&self.path)?
        } else {
            conventional = File::create(&self.path)?;
            &mut conventional
        };
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 1 << 20];
        loop {
            let n = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            hasher.update(&buffer[..n]);
            file.write_all(&buffer[..n])?;
        }
        if let Some(modified) = modified {
            // The date is a courtesy. A filesystem that cannot store it should
            // not fail a good copy.
            let _ = file.set_modified(modified);
        }
        Ok(format!("{:x}", hasher.finalize()))
    }

    /// Flush the file to disk, read it back, and give it the first free name
    /// based on `name`. On any error the private file is deleted.
    ///
    /// Some filesystems cannot rename without a risk of overwriting. There, this
    /// creates the final file exclusively, copies the private file into it and
    /// verifies the copy. That never overwrites either, but it is not atomic: the
    /// final name is visible while the copy runs, and a crash can leave a partial
    /// file under it. Add the file to the catalog only after this returns, so
    /// that the catalog never refers to a partial file. Files created with
    /// [`Self::create_atomic`] instead return the unsupported rename error.
    pub fn publish(
        self,
        name: &OsStr,
        on_collision: OnCollision,
    ) -> Result<Publication, PublishError> {
        self.publish_until(name, on_collision, || false)
    }

    /// Like [`Self::publish`], with cancellation during the staged content
    /// verification and before each publication attempt.
    pub fn publish_until(
        self,
        name: &OsStr,
        on_collision: OnCollision,
        cancelled: impl Fn() -> bool,
    ) -> Result<Publication, PublishError> {
        let steps = Steps {
            rename: &rename_noreplace,
            copy: &copy_contents,
            cancelled: &cancelled,
        };
        self.publish_with(name, on_collision, &steps)
    }

    fn publish_with(
        self,
        name: &OsStr,
        on_collision: OnCollision,
        steps: &Steps,
    ) -> Result<Publication, PublishError> {
        let mut components = Path::new(name).components();
        if !matches!(components.next(), Some(Component::Normal(n)) if n == name) {
            return Err(self.io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a filename without a folder",
            )));
        }
        let identity = match &self.atomic {
            Some(atomic) => atomic.verified_identity(&self.path, steps.cancelled),
            None => OpenOptions::new()
                .write(true)
                .open(&self.path)
                .and_then(|file| flush(&file))
                .and_then(|()| FileIdentity::read_with_hash_until(&self.path, steps.cancelled)),
        }
        .map_err(|source| self.io(source))?;
        if self.expected.is_some() && self.expected.as_deref() != identity.sha256() {
            return Err(self.verification_failed());
        }
        for n in 0..MAX_SUFFIX {
            if (steps.cancelled)() {
                return Err(self.io(io::ErrorKind::Interrupted.into()));
            }
            if let Some(atomic) = &self.atomic {
                atomic
                    .check_path(&self.path)
                    .map_err(|source| self.io(source))?;
            }
            let path = self.path.with_file_name(suffixed(name, n));
            let published = match (steps.rename)(&self.path, &path) {
                Ok(()) => {
                    if let Some(atomic) = &self.atomic {
                        atomic.check_path(&path).map_err(|source| self.io(source))?;
                    }
                    Ok(identity.clone())
                }
                Err(RenameError::Unsupported { .. }) if self.atomic.is_none() => {
                    claim(&self.path, &path, &identity, steps.copy)
                }
                Err(error) => Err(error.into()),
            };
            match published {
                Ok(identity) => {
                    return Ok(Publication::Created(PublishedFile {
                        path,
                        identity,
                        kept: false,
                    }))
                }
                Err(PublishError::Rename(RenameError::DestinationExists { .. })) => {
                    if on_collision == OnCollision::ReuseIdentical
                        && same_bytes(&path, &identity, steps.cancelled)
                    {
                        return Ok(Publication::Existing(path));
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Err(PublishError::NoFreeName {
            name: name.into(),
            dir: self.path.parent().unwrap_or(Path::new("")).into(),
        })
    }

    fn io(&self, source: io::Error) -> PublishError {
        PublishError::Io {
            path: self.path.clone(),
            source,
        }
    }

    fn verification_failed(&self) -> PublishError {
        PublishError::VerificationFailed {
            path: self.path.clone(),
        }
    }
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        // No other application uses this random name. After a publishing rename,
        // nothing is left here.
        if self
            .atomic
            .as_ref()
            .is_none_or(|atomic| atomic.check_path(&self.path).is_ok())
        {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// A file this operation published, deleted on drop unless [`kept`].
///
/// Keep it once the catalog refers to it. The deletion rechecks the contents, so
/// a file that replaced or edited this one in the meantime stays.
///
/// Deleting needs [`rename_noreplace`]. Where the filesystem does not support it,
/// the file stays after a drop. [`PublishedFile::discard`] reports that.
///
/// [`kept`]: PublishedFile::keep
#[derive(Debug)]
#[must_use = "dropping this deletes the file, so call keep() once it is in use"]
pub struct PublishedFile {
    path: PathBuf,
    identity: FileIdentity,
    kept: bool,
}

impl PublishedFile {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The file's identity, including the hash of its contents.
    pub fn identity(&self) -> &FileIdentity {
        &self.identity
    }

    /// Leave the file in place.
    pub fn keep(mut self) -> (PathBuf, FileIdentity) {
        self.kept = true;
        (self.path.clone(), self.identity.clone())
    }

    /// Delete the file now and report the outcome, which dropping cannot do.
    pub fn discard(mut self) -> io::Result<Removal> {
        self.kept = true;
        remove_if_same(&self.path, &self.identity)
    }
}

impl Drop for PublishedFile {
    fn drop(&mut self) {
        if !self.kept {
            let _ = remove_if_same(&self.path, &self.identity);
        }
    }
}

/// Whether `name` is a private file from this module, left by an interrupted
/// operation. Another running operation may still be writing it.
pub fn is_partial_name(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|n| n.starts_with(PRIVATE_PREFIX) && n.ends_with(PRIVATE_SUFFIX))
}

pub(super) fn private_name() -> String {
    // RandomState is seeded by the operating system and differs on every call.
    let random = || RandomState::new().build_hasher().finish();
    let pid = std::process::id();
    format!(
        "{PRIVATE_PREFIX}{pid:x}-{:016x}{:016x}{PRIVATE_SUFFIX}",
        random(),
        random()
    )
}

fn suffixed(name: &OsStr, n: u32) -> OsString {
    if n == 0 {
        return name.to_owned();
    }
    let path = Path::new(name);
    let mut out = path.file_stem().unwrap_or(name).to_owned();
    out.push(format!("-{n}"));
    if let Some(extension) = path.extension() {
        out.push(".");
        out.push(extension);
    }
    out
}

/// Whether `path` is a regular file with these contents. An unreadable file
/// counts as different, which only costs another suffix.
fn same_bytes(path: &Path, identity: &FileIdentity, cancelled: impl Fn() -> bool) -> bool {
    FileIdentity::read(path).is_ok_and(|found| found.size() == identity.size())
        && FileIdentity::read_with_hash_until(path, cancelled)
            .is_ok_and(|found| found.sha256() == identity.sha256())
}

#[cfg(test)]
#[path = "publish_tests.rs"]
mod tests;
