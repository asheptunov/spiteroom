//! Linux calls, declared here for the same reason as on macOS.
use super::identity::Snapshot;
use std::{
    ffi::{c_char, c_int, c_uint, CString},
    fs::File,
    io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

const AT_FDCWD: c_int = -100;
const RENAME_NOREPLACE: c_uint = 1;

/// Linux assigns device numbers when it finds a drive, so a restart can change
/// them.
pub(super) const VOLUME_IDS_PERSIST: bool = false;

unsafe extern "C" {
    fn renameat2(
        old_dir: c_int,
        old: *const c_char,
        new_dir: c_int,
        new: *const c_char,
        flags: c_uint,
    ) -> c_int;
}

fn native_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(io::Error::from)
}

pub(super) fn rename_exclusive(src: &Path, dst: &Path) -> io::Result<()> {
    let (src, dst) = (native_path(src)?, native_path(dst)?);
    // SAFETY: both strings are NUL-terminated and outlive the call.
    let result = unsafe {
        renameat2(
            AT_FDCWD,
            src.as_ptr(),
            AT_FDCWD,
            dst.as_ptr(),
            RENAME_NOREPLACE,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn snapshot(path: &Path) -> io::Result<Snapshot> {
    let metadata = std::fs::metadata(path)?;
    Ok(Snapshot {
        volume: metadata.dev(),
        file_id: Some(u128::from(metadata.ino())),
        // Linux is not a release platform, so rely on content instead of listing
        // the filesystems whose inode numbers persist.
        id_stable: false,
        size: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

/// Volume and file number of an open file.
pub(super) fn open_file_id(file: &File) -> io::Result<(u64, u128)> {
    let metadata = file.metadata()?;
    Ok((metadata.dev(), u128::from(metadata.ino())))
}

pub(super) fn volume(path: &Path) -> io::Result<u64> {
    std::fs::metadata(path).map(|metadata| metadata.dev())
}

/// Best effort: the rename already happened, and some filesystems cannot sync a
/// folder.
pub(super) fn sync_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = File::open(parent).and_then(|folder| folder.sync_all());
    }
}

pub(super) fn is_unsupported(error: &io::Error) -> bool {
    // EINVAL, ENOSYS, EOPNOTSUPP
    matches!(error.raw_os_error(), Some(22 | 38 | 95))
}

pub(super) fn is_in_use(error: &io::Error) -> bool {
    // EBUSY, ETXTBSY
    matches!(error.raw_os_error(), Some(16 | 26))
}
