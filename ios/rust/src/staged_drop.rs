//! Temporary copies received from UIKit item providers. These grants can only
//! be used by the verified copy-to-library worker, never persisted as bookmarks.
use crate::file_registry::Grant;
use spiteroom_ios_bridge::{resolver::ReadableLease, AccessError, Provider, Request};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const DROP_ROOT: &str = "spiteroom-private-drops";

pub fn root() -> PathBuf {
    std::env::temp_dir().join(DROP_ROOT)
}

pub struct StagedFiles {
    root: PathBuf,
    files: Vec<Arc<StagedFile>>,
}

impl Default for StagedFiles {
    fn default() -> Self {
        Self::new(root())
    }
}

impl StagedFiles {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            files: Vec::new(),
        }
    }

    pub fn push(&mut self, path: PathBuf) -> bool {
        let Some(parent) = path.parent() else {
            return false;
        };
        let Some(root) = parent.parent() else {
            return false;
        };
        let Ok(expected) = self.root.canonicalize() else {
            return false;
        };
        if root.canonicalize().ok().as_ref() != Some(&expected)
            || !fs::symlink_metadata(parent).is_ok_and(|info| info.is_dir())
            || !rpe_core::is_supported(&path)
            || !fs::symlink_metadata(&path).is_ok_and(|info| info.is_file())
        {
            return false;
        }
        self.files.push(Arc::new(StagedFile { path }));
        true
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn grants(&self) -> Vec<Grant> {
        self.files
            .iter()
            .enumerate()
            .map(|(index, file)| Grant {
                name: file
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                bookmark: index.to_le_bytes().to_vec(),
                folder: false,
                managed: false,
            })
            .collect()
    }
}

struct StagedFile {
    path: PathBuf,
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        if let Some(parent) = self.path.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
}

pub struct Lease(Arc<StagedFile>);

impl ReadableLease for Lease {
    fn path(&self) -> &Path {
        &self.0.path
    }
}

impl Provider for StagedFiles {
    type Lease = Lease;

    fn acquire(
        &self,
        bookmark: &[u8],
        relative: &Path,
        request: &Request,
    ) -> Result<Lease, AccessError> {
        if request.cancelled() {
            return Err(AccessError::Cancelled);
        }
        if !relative.as_os_str().is_empty() {
            return Err(AccessError::Permission);
        }
        let index = usize::from_le_bytes(bookmark.try_into().map_err(|_| AccessError::Permission)?);
        let file = self.files.get(index).ok_or(AccessError::Permission)?;
        if !fs::symlink_metadata(&file.path).is_ok_and(|info| info.is_file()) {
            return Err(AccessError::Missing);
        }
        Ok(Lease(file.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spiteroom_ios_bridge::Lifecycle;

    #[test]
    fn only_private_raw_copies_get_leases_and_cleanup_follows_last_lease() {
        let folder = tempfile::tempdir().unwrap();
        let staged = folder.path().join(DROP_ROOT).join("unique");
        fs::create_dir_all(&staged).unwrap();
        let raw = staged.join("photo.ARW");
        fs::write(&raw, b"copied bytes").unwrap();
        let jpeg = staged.join("photo.JPG");
        fs::write(&jpeg, b"preview bytes").unwrap();
        let external = folder.path().join("external.ARW");
        fs::write(&external, b"original bytes").unwrap();
        let symlink = staged.join("linked.ARW");
        std::os::unix::fs::symlink(&external, &symlink).unwrap();
        let mut files = StagedFiles::new(staged.parent().unwrap().to_path_buf());
        assert!(!files.push(external.clone()));
        assert!(!files.push(jpeg));
        assert!(!files.push(symlink));
        assert!(files.push(raw.clone()));
        let grant = files.grants().pop().unwrap();
        let lifecycle = Lifecycle::default();
        lifecycle.set_attached(true);
        lifecycle.set_active(true);
        let request = lifecycle.request().unwrap();
        assert!(files
            .acquire(&grant.bookmark, Path::new("../external.ARW"), &request)
            .is_err());
        let lease = files
            .acquire(&grant.bookmark, Path::new(""), &request)
            .unwrap();
        drop(files);
        assert_eq!(fs::read(lease.path()).unwrap(), b"copied bytes");
        drop(lease);
        assert!(!raw.exists());
        assert_eq!(fs::read(external).unwrap(), b"original bytes");
    }
}
