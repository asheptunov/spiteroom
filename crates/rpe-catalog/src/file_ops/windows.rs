//! Windows calls. Declared here because the standard library neither renames
//! without replacing nor exposes file ids, and three functions do not justify
//! another direct dependency.
use super::identity::Snapshot;
use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, RawHandle},
    },
    path::Path,
};

const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
const FILE_ID_INFO_CLASS: i32 = 18;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

/// Volume serial numbers are stored on the volume, so they survive a restart or
/// a new drive letter.
pub(super) const VOLUME_IDS_PERSIST: bool = true;

#[repr(C)]
struct FileIdInfo {
    volume: u64,
    id: [u8; 16],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    fn GetFileInformationByHandleEx(
        file: RawHandle,
        class: i32,
        info: *mut c_void,
        size: u32,
    ) -> i32;
    fn GetFileInformationByHandle(file: RawHandle, info: *mut u32) -> i32;
    fn GetVolumeInformationByHandleW(
        file: RawHandle,
        name: *mut u16,
        name_len: u32,
        serial: *mut u32,
        max_component: *mut u32,
        flags: *mut u32,
        fs_name: *mut u16,
        fs_name_len: u32,
    ) -> i32;
}

pub(super) fn rename_exclusive(src: &Path, dst: &Path) -> io::Result<()> {
    let (src, dst) = (native_path(src)?, native_path(dst)?);
    // Neither MOVEFILE_REPLACE_EXISTING nor MOVEFILE_COPY_ALLOWED: an occupied
    // name and another volume must both fail.
    // SAFETY: both buffers are NUL-terminated and outlive the call.
    if unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// A NUL-terminated path in the `\\?\` form, which has no 260-character limit.
fn native_path(path: &Path) -> io::Result<Vec<u16>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid Windows filename");
    let absolute = std::path::absolute(path)?;
    // Windows drops trailing dots and spaces and redirects device names such as
    // NUL. Refuse those instead of renaming to or from a different name. A colon
    // would address an alternate data stream.
    let name = path.file_name().ok_or_else(invalid)?;
    if absolute.file_name() != Some(name) || name.encode_wide().any(|c| c == u16::from(b':')) {
        return Err(invalid());
    }
    let wide: Vec<u16> = absolute.as_os_str().encode_wide().collect();
    let text = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let mut native = if wide.starts_with(&text(r"\\?\")) {
        wide
    } else if wide.starts_with(&text(r"\\.\")) {
        return Err(invalid());
    } else if wide.starts_with(&text(r"\\")) {
        [&text(r"\\?\UNC\"), &wide[2..]].concat()
    } else {
        [&text(r"\\?\"), wide.as_slice()].concat()
    };
    if native.contains(&0) {
        return Err(invalid());
    }
    native.push(0);
    Ok(native)
}

/// Open for attributes only, which works while another application holds the
/// file exclusively.
fn open_attributes(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

pub(super) fn snapshot(path: &Path) -> io::Result<Snapshot> {
    let file = open_attributes(path)?;
    let metadata = file.metadata()?;
    let (volume, id_stable) = volume_of(&file);
    let file_id = file_id(&file).ok();
    Ok(Snapshot {
        volume,
        file_id,
        id_stable: file_id.is_some() && id_stable,
        size: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

/// Volume and file number of an open file.
pub(super) fn open_file_id(file: &File) -> io::Result<(u64, u128)> {
    Ok((volume_of(file).0, file_id(file)?))
}

fn file_id(file: &File) -> io::Result<u128> {
    let mut info = FileIdInfo {
        volume: 0,
        id: [0; 16],
    };
    // SAFETY: the handle is open and the buffer is a FILE_ID_INFO of this size.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FILE_ID_INFO_CLASS,
            std::ptr::from_mut(&mut info).cast(),
            size_of::<FileIdInfo>() as u32,
        )
    };
    if ok != 0 {
        return Ok(u128::from_le_bytes(info.id));
    }
    // FAT and some network drives offer only the older 64-bit index, in the last
    // two of the 13 fields of BY_HANDLE_FILE_INFORMATION.
    let mut info = [0u32; 13];
    // SAFETY: the handle is open and the buffer has the size of the structure,
    // which contains only 32-bit fields.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    match (u128::from(info[11]) << 32) | u128::from(info[12]) {
        0 => Err(io::ErrorKind::Unsupported.into()),
        index => Ok(index),
    }
}

pub(super) fn volume(path: &Path) -> io::Result<u64> {
    Ok(volume_of(&open_attributes(path)?).0)
}

/// The volume serial number, and whether its filesystem keeps file ids. FAT and
/// exFAT derive ids from the directory entry, so a rename can change them. Some
/// network and virtual drives report nothing, which leaves contents to decide.
fn volume_of(file: &File) -> (u64, bool) {
    let mut serial = 0;
    let mut fs_name = [0u16; 32];
    // SAFETY: the handle is open, null outputs are optional, and the length
    // matches the buffer.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            &mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs_name.as_mut_ptr(),
            fs_name.len() as u32,
        )
    };
    if ok == 0 {
        return (0, false);
    }
    let end = fs_name.iter().position(|&c| c == 0).unwrap_or(0);
    let fs_name = String::from_utf16_lossy(&fs_name[..end]);
    (
        u64::from(serial),
        matches!(fs_name.as_str(), "NTFS" | "ReFS"),
    )
}

/// `MOVEFILE_WRITE_THROUGH` already waited for the rename to reach the disk.
pub(crate) fn sync_parent(_path: &Path) {}

pub(super) fn is_unsupported(error: &io::Error) -> bool {
    // ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_CALL_NOT_IMPLEMENTED
    matches!(error.raw_os_error(), Some(1 | 50 | 120))
}

pub(super) fn is_in_use(error: &io::Error) -> bool {
    // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
    matches!(error.raw_os_error(), Some(32 | 33))
}
