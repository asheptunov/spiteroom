//! Desktop legacy cache identity. Keep path and key compatibility with existing
//! cache entries; only validated result bytes may become portable attachments.
use crate::{denoise_attachment as attachment, file_ops::PendingFile};
use rpe_core::denoise_codec;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

type Stamp = (u64, Option<SystemTime>);

pub struct Input<'a> {
    pub catalog: &'a Path,
    pub original: &'a Path,
    pub frame: u32,
    pub stamp: Stamp,
    pub lens: bool,
    pub detail: bool,
}

fn digest(path: &Path, tag: u32) -> String {
    let path: PathBuf = path.components().collect();
    format!(
        "{:x}",
        Sha256::new()
            .chain_update(path.as_os_str().as_encoded_bytes())
            .chain_update(tag.to_le_bytes())
            .finalize()
    )
}

pub fn source_id(path: &Path, frame: u32) -> String {
    digest(path, frame)
}

pub fn catalog_dir(root: &Path, catalog: &Path) -> PathBuf {
    root.join(digest(catalog, 0))
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Denoise result does not match original and model",
    )
}

fn check_cancel(cancel: Option<&AtomicBool>) -> io::Result<()> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Denoise transfer cancelled",
        ))
    } else {
        Ok(())
    }
}

impl Input<'_> {
    pub fn path(&self, root: &Path) -> PathBuf {
        catalog_dir(root, self.catalog).join(format!(
            "{}-{}.srnr",
            source_id(self.original, self.frame),
            u8::from(self.lens) | (u8::from(self.detail) << 1)
        ))
    }

    pub fn key(&self, model: &[Stamp], size: (usize, usize)) -> io::Result<[u8; 32]> {
        self.fingerprint(model, size, None, |_| {})
    }

    /// Derive both digests in one read, keeping the ordinary desktop cache
    /// key path as cheap as before when no transfer was requested.
    fn portable_key(
        &self,
        model: &[Stamp],
        size: (usize, usize),
        cancel: Option<&AtomicBool>,
    ) -> io::Result<([u8; 32], String)> {
        let mut source = Sha256::new();
        let key = self.fingerprint(model, size, cancel, |bytes| source.update(bytes))?;
        Ok((key, format!("{:x}", source.finalize())))
    }

    fn fingerprint(
        &self,
        model: &[Stamp],
        size: (usize, usize),
        cancel: Option<&AtomicBool>,
        mut observe: impl FnMut(&[u8]),
    ) -> io::Result<[u8; 32]> {
        let mut file = File::open(self.original)?;
        let matches = |m: fs::Metadata| (m.len(), m.modified().ok()) == self.stamp;
        if !matches(file.metadata()?) {
            return Err(invalid());
        }
        let mut hash = Sha256::new()
            .chain_update(if self.detail { b"srnr-v2" } else { b"srnr-v1" })
            .chain_update(
                serde_json::to_vec(&(self.stamp, self.frame, self.lens, model, size))
                    .map_err(io::Error::other)?,
            );
        let mut buffer = [0; 64 * 1024];
        loop {
            check_cancel(cancel)?;
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
            observe(&buffer[..n]);
        }
        if !matches(file.metadata()?) {
            return Err(invalid());
        }
        Ok(hash.finalize().into())
    }
}

/// Explicit desktop handoff operation. The caller supplies the installed model
/// stamps and decoded full camera dimensions. Creates the destination attachment
/// directory only after the cache key and all strips have been validated.
/// Re-export atomically replaces the same derived attachment path; ordinary
/// cache loads and saves never call this or write beside the catalog.
pub fn export_attachment(
    root: &Path,
    input: &Input<'_>,
    model: &[Stamp],
    size: (usize, usize),
    destination_catalog: &Path,
    cancel: Option<&AtomicBool>,
) -> io::Result<PathBuf> {
    let mut cached = File::open(input.path(root))?;
    let mut stored = [0; 32];
    cached.read_exact(&mut stored)?;
    let (expected, source_hash) = input.portable_key(model, size, cancel)?;
    if stored != expected {
        return Err(invalid());
    }
    denoise_codec::validate(&mut cached, size, cancel)?;
    cached.seek(SeekFrom::Start(32))?;
    let identity = attachment::Identity {
        source_hash: &source_hash,
        frame: input.frame,
        lens: input.lens,
        detail: input.detail,
    };
    let path = attachment::path(destination_catalog, identity).ok_or_else(invalid)?;
    let dir = path.parent().ok_or_else(invalid)?;
    fs::create_dir_all(dir)?;
    let pending = PendingFile::create(dir).map_err(io::Error::other)?;
    let mut out = File::create(pending.path())?;
    out.write_all(&attachment::header(identity, size)?)?;
    let mut buffer = [0; 64 * 1024];
    loop {
        check_cancel(cancel)?;
        let count = cached.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        out.write_all(&buffer[..count])?;
    }
    out.sync_all()?;
    drop(out);
    // Validate the exact staged bytes before publishing; cached paths can be
    // replaced by another desktop process while the transfer is in progress.
    let mut staged = File::open(pending.path())?;
    staged.seek(SeekFrom::Start(
        attachment::header(identity, size)?.len() as u64
    ))?;
    denoise_codec::validate(&mut staged, size, cancel)?;
    drop(staged);
    check_cancel(cancel)?;
    fs::rename(pending.path(), &path)?;
    crate::file_ops::sync_parent(&path);
    Ok(path)
}

#[cfg(test)]
#[path = "denoise_cache_tests.rs"]
mod tests;
