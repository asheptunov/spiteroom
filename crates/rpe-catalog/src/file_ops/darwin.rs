//! Darwin calls. Declared here because the standard library does not expose
//! exclusive renames or persistent file ID capabilities.
use super::identity::Snapshot;
use std::{
    ffi::{c_char, c_int, c_uint, CString},
    fs::File,
    io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

const RENAME_EXCL: c_uint = 0x4;

/// Darwin assigns device numbers at mount time, so a restart can change them.
pub(super) const VOLUME_IDS_PERSIST: bool = false;

/// `struct statfs` with 64-bit inodes, from `<sys/mount.h>`.
#[cfg(target_os = "macos")]
#[repr(C)]
struct StatFs {
    sizes: [u32; 2],
    counts: [u64; 5],
    fsid: [i32; 2],
    owner_type_flags_subtype: [u32; 4],
    type_name: [u8; 16],
    mounted_on: [u8; 1024],
    mounted_from: [u8; 1024],
    flags_ext: u32,
    reserved: [u32; 7],
}
#[cfg(target_os = "macos")]
const _: () = assert!(size_of::<StatFs>() == 2168);
#[cfg(target_os = "macos")]
const _: () = assert!(std::mem::offset_of!(StatFs, type_name) == 72);

unsafe extern "C" {
    fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    #[cfg(target_os = "macos")]
    #[cfg_attr(target_arch = "x86_64", link_name = "statfs$INODE64")]
    fn statfs(path: *const c_char, buf: *mut StatFs) -> c_int;
}

fn native_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(io::Error::from)
}

pub(super) fn rename_exclusive(src: &Path, dst: &Path) -> io::Result<()> {
    let (src, dst) = (native_path(src)?, native_path(dst)?);
    // SAFETY: both strings are NUL-terminated and outlive the call.
    if unsafe { renamex_np(src.as_ptr(), dst.as_ptr(), RENAME_EXCL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn snapshot(path: &Path) -> io::Result<Snapshot> {
    let metadata = std::fs::metadata(path)?;
    Ok(Snapshot {
        volume: metadata.dev(),
        file_id: Some(u128::from(metadata.ino())),
        id_stable: has_persistent_ids(path),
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

/// FAT, exFAT and network filesystems may invent file ids, so trust only the
/// native ones.
#[cfg(target_os = "macos")]
fn has_persistent_ids(path: &Path) -> bool {
    let Ok(path) = native_path(path) else {
        return false;
    };
    let mut info = std::mem::MaybeUninit::<StatFs>::zeroed();
    // SAFETY: the path is NUL-terminated and the buffer matches the C layout. An
    // all-zero StatFs is valid.
    let info = unsafe {
        if statfs(path.as_ptr(), info.as_mut_ptr()) != 0 {
            return false;
        }
        info.assume_init()
    };
    let name = info.type_name.split(|&c| c == 0).next();
    matches!(name, Some(b"apfs" | b"hfs"))
}

// iOS requires an approved reason to use statfs. The filesystem's persistent
// ID capability is available directly from CoreFoundation, without disk-space
// APIs. Missing or unsupported values retain the existing content-hash fallback.
#[cfg(any(target_os = "ios", test))]
#[path = "darwin_volume.rs"]
mod volume_capability;

#[cfg(target_os = "ios")]
use volume_capability::has_persistent_ids;

/// Best effort: the rename already happened, and some filesystems cannot sync a
/// folder.
pub(crate) fn sync_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = File::open(parent).and_then(|folder| folder.sync_all());
    }
}

pub(super) fn is_unsupported(error: &io::Error) -> bool {
    // EINVAL, ENOTSUP, ENOSYS, EOPNOTSUPP
    matches!(error.raw_os_error(), Some(22 | 45 | 78 | 102))
}

pub(super) fn is_in_use(error: &io::Error) -> bool {
    // EBUSY, ETXTBSY
    matches!(error.raw_os_error(), Some(16 | 26))
}
