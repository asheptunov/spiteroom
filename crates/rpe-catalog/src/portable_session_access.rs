//! Persistent identity and advisory lock beside the catalog. The lock file
//! is never unlinked: replacing it could let another session own a different
//! lock at the same pathname while this session still operates.
use super::Coordination;
use crate::{file_ops::FileIdentity, CatalogError, Result};
use rusqlite::Connection;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

type CoordinateResources = dyn Fn(&[PathBuf]) -> Result<Coordination> + Send + Sync;

pub(super) struct CatalogAccess {
    path: PathBuf,
    identity_path: PathBuf,
    identity: Option<String>,
    live_file: FileIdentity,
    // Drop the lock before releasing native permission to the directory.
    _lock: File,
    _grant: Box<dyn Send + Sync>,
    valid: Box<dyn Fn() -> bool + Send + Sync>,
    coordinate: Box<CoordinateResources>,
}

impl CatalogAccess {
    pub(super) fn acquire(
        path: &Path,
        grant: impl Send + Sync + 'static,
        valid: impl Fn() -> bool + Send + Sync + 'static,
        coordinate: impl Fn(&[PathBuf]) -> Result<Coordination> + Send + Sync + 'static,
    ) -> Result<Self> {
        if !valid() {
            return Err(invalid("The catalog folder permission expired."));
        }
        regular(path)?;
        let path = path.canonicalize()?;
        regular_sidecars(&path)?;
        let live_file = FileIdentity::read(&path)?;
        if !live_file.same_live_id(&live_file) {
            return Err(invalid(
                "The catalog filesystem cannot identify its open files.",
            ));
        }
        let lock = open_lock(&sidecar(&path, ".portable-lock"))?;
        lock.try_lock().map_err(io::Error::from)?;
        Ok(Self {
            identity_path: sidecar(&path, ".portable-id"),
            path,
            identity: None,
            live_file,
            _lock: lock,
            _grant: Box::new(grant),
            valid: Box::new(valid),
            coordinate: Box::new(coordinate),
        })
    }

    pub(super) fn coordinate(&self, resources: &[PathBuf]) -> Result<Coordination> {
        self.check_grant()?;
        self.validate_resources(resources)?;
        let coordination = (self.coordinate)(resources)?;
        self.validate_resources(resources)?;
        self.check_grant()?;
        Ok(coordination)
    }

    fn validate_resources(&self, resources: &[PathBuf]) -> Result<()> {
        let root = self
            .path
            .parent()
            .ok_or_else(|| invalid("Missing catalog folder."))?;
        for resource in resources {
            if resource.as_os_str().is_empty()
                || resource
                    .components()
                    .any(|part| !matches!(part, Component::Normal(_)))
            {
                return Err(invalid("Resource path must be catalog-relative."));
            }
            let path = root.join(resource);
            let parent = path
                .parent()
                .ok_or_else(|| invalid("Missing resource parent."))?;
            if parent.canonicalize()? != parent {
                return Err(invalid("Resource parent cannot be redirected."));
            }
            match fs::symlink_metadata(&path) {
                Ok(info) if !info.is_file() => {
                    return Err(invalid("Resource must be a regular file."))
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn verify_expected(&mut self, expected: Option<&str>) -> Result<()> {
        self.identity = match read_identity(&self.identity_path) {
            Ok(identity) => Some(identity),
            Err(CatalogError::Io(error)) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if let Some(expected) = expected {
            if self.identity.as_deref() != Some(expected) {
                return Err(invalid(
                    "This is a different catalog. Select the original catalog drive.",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn establish_identity(
        &mut self,
        conn: &Connection,
        bounded: bool,
    ) -> Result<String> {
        if let Some(identity) = &self.identity {
            return Ok(identity.clone());
        }
        // Identity is stored beside the SQLite file, so it can also identify
        // format 8/9 catalogs without opting them into organization format 11.
        let identity: String =
            conn.query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))?;
        let parent = self
            .identity_path
            .parent()
            .ok_or_else(|| invalid("Catalog parent is missing."))?;
        if bounded {
            // The iPad coordinator must know every mutation path before a
            // batch begins. A deterministic private path is opened exclusively;
            // a pre-existing file is never overwritten or deleted.
            let pending = sidecar(&self.path, ".portable-id.pending");
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&pending)?;
            let written = (|| -> Result<()> {
                file.write_all(identity.as_bytes())?;
                file.sync_all()?;
                drop(file);
                crate::file_ops::rename_noreplace(&pending, &self.identity_path)
                    .map_err(io::Error::other)?;
                Ok(())
            })();
            if written.is_err() {
                let _ = fs::remove_file(&pending);
            }
            written?;
        } else {
            let pending = crate::file_ops::PendingFile::create(parent).map_err(io::Error::other)?;
            let mut file = OpenOptions::new().write(true).open(pending.path())?;
            file.write_all(identity.as_bytes())?;
            file.sync_all()?;
            drop(file);
            crate::file_ops::rename_noreplace(pending.path(), &self.identity_path)
                .map_err(io::Error::other)?;
        }
        #[cfg(unix)]
        File::open(parent)?.sync_all()?;
        self.identity = Some(identity.clone());
        Ok(identity)
    }

    pub(super) fn check_grant(&self) -> Result<()> {
        if !(self.valid)() {
            return Err(invalid("The catalog folder permission expired."));
        }
        Ok(())
    }

    pub(super) fn verify(&self) -> Result<()> {
        self.check_grant()?;
        regular(&self.path)?;
        regular_sidecars(&self.path)?;
        let current = FileIdentity::read(&self.path)?;
        if !self.live_file.same_live_id(&current) {
            return Err(invalid(
                "The open catalog file was replaced. Reopen the catalog.",
            ));
        }
        let actual = read_identity(&self.identity_path)?;
        if self.identity.as_deref() != Some(&actual) {
            return Err(invalid(
                "The catalog drive changed. Reconnect the original catalog.",
            ));
        }
        self.check_grant()
    }

    pub(super) fn reject_renames(&self) -> Result<()> {
        // This journal contains originating-machine absolute paths. Do not
        // run ordinary startup rename recovery against those on another host.
        let directory = crate::rename::journal_dir(&self.path);
        match fs::symlink_metadata(&directory) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
            Ok(metadata) if metadata.is_dir() => (),
            Ok(_) => return Err(invalid("Unexpected catalog rename recovery location.")),
        }
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                return Err(invalid("The catalog has an unfinished original rename. Resolve it on the originating device before handoff."));
            }
        }
        Ok(())
    }

    pub(super) fn has_sidecars(&self) -> Result<bool> {
        for suffix in ["-wal", "-shm", "-journal"] {
            match fs::symlink_metadata(sidecar(&self.path, suffix)) {
                Ok(_) => return Ok(true),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(false)
    }

    pub(super) fn sync_closed(&self) -> Result<()> {
        // Open no raw file handle until all catalog connections are closed.
        // On Windows a write handle is required for FlushFileBuffers.
        let file = OpenOptions::new().read(true).write(true).open(&self.path)?;
        file.sync_all()?;
        #[cfg(unix)]
        File::open(
            self.path
                .parent()
                .ok_or_else(|| invalid("Catalog parent is missing."))?,
        )?
        .sync_all()?;
        Ok(())
    }
}

fn regular_sidecars(path: &Path) -> io::Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        match regular(&sidecar(path, suffix)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            result => result?,
        }
    }
    Ok(())
}

fn open_lock(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    match options.clone().create_new(true).open(path) {
        Ok(file) => Ok(file),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            regular(path)?;
            options.open(path)
        }
        Err(error) => Err(error),
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

fn regular(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Catalog and session files must be regular files.",
        ));
    }
    Ok(())
}

fn read_identity(path: &Path) -> Result<String> {
    regular(path)?;
    let mut bytes = Vec::new();
    File::open(path)?.take(33).read_to_end(&mut bytes)?;
    if bytes.len() != 32
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(invalid("The portable catalog identity is damaged."));
    }
    String::from_utf8(bytes).map_err(|_| invalid("The portable catalog identity is invalid."))
}

fn invalid(message: &str) -> CatalogError {
    io::Error::new(io::ErrorKind::InvalidData, message).into()
}
