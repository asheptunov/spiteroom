//! Reads the Recycle Bin settings that apply to one file.

use std::ffi::{c_void, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use super::{Bin, BinSettings};

const CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
const LOCAL_MACHINE: isize = 0x8000_0002_u32 as i32 as isize;
const NOT_FOUND: i32 = 2;
const NO_MORE_ITEMS: i32 = 259;
const BIT_BUCKET: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket";
const POLICIES: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";

#[repr(C)]
struct BinUsage {
    struct_size: u32,
    bytes: i64,
    items: i64,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetVolumePathNameW(file: *const u16, root: *mut u16, len: u32) -> i32;
    fn GetVolumeNameForVolumeMountPointW(root: *const u16, name: *mut u16, len: u32) -> i32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetDiskFreeSpaceExW(
        root: *const u16,
        available: *mut u64,
        total: *mut u64,
        free: *mut u64,
    ) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(
        root: isize,
        key: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
    fn RegOpenKeyExW(
        root: isize,
        key: *const u16,
        options: u32,
        access: u32,
        out: *mut isize,
    ) -> i32;
    fn RegEnumKeyExW(
        key: isize,
        index: u32,
        name: *mut u16,
        len: *mut u32,
        reserved: *mut u32,
        class: *mut u16,
        class_len: *mut u32,
        written: *mut c_void,
    ) -> i32;
    fn RegCloseKey(key: isize) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn SHQueryRecycleBinW(root: *const u16, usage: *mut BinUsage) -> i32;
    fn SHGetKnownFolderPath(
        id: *const [u8; 16],
        flags: u32,
        token: isize,
        path: *mut *mut u16,
    ) -> i32;
}

#[link(name = "ole32")]
extern "system" {
    fn CLSIDFromString(text: *const u16, id: *mut [u8; 16]) -> i32;
    fn CoTaskMemFree(memory: *mut c_void);
}

/// `None` when the drive is not a fixed disk and so has no Recycle Bin.
pub(super) fn settings(path: &Path) -> io::Result<Option<BinSettings>> {
    const DRIVE_FIXED: u32 = 3;
    let path = real_path(path)?;
    let file = wide(path.as_os_str());
    let mut root = vec![0u16; file.len().max(260) + 1];
    // SAFETY: here and below, strings are NUL-terminated, every pointer outlives
    // its call, and each length passed is the buffer's own.
    ok(unsafe { GetVolumePathNameW(file.as_ptr(), root.as_mut_ptr(), root.len() as u32) })?;
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return Ok(None);
    }
    let mut name = [0u16; 64];
    ok(unsafe {
        GetVolumeNameForVolumeMountPointW(root.as_ptr(), name.as_mut_ptr(), name.len() as u32)
    })?;
    let name = text(&name);
    let guid = name
        .find('{')
        .and_then(|start| Some(&name[start..=name.find('}')?]))
        .ok_or(io::ErrorKind::InvalidData)?;
    let mut drive_bytes = 0;
    ok(unsafe { GetDiskFreeSpaceExW(root.as_ptr(), null_mut(), &mut drive_bytes, null_mut()) })?;

    let mut bins = vec![bin(&format!(r"{BIT_BUCKET}\Volume\{guid}"))?];
    let folders = format!(r"{BIT_BUCKET}\KnownFolder");
    for id in subkeys(&folders)? {
        // A folder that cannot be located might be the one holding the file.
        if known_folder(&id).is_none_or(|folder| contains(&folder, &path)) {
            bins.push(bin(&format!(r"{folders}\{id}"))?);
        }
    }
    // Windows documents both policies per user. The machine-wide value is
    // honoured too, since refusing wrongly costs less than erasing wrongly.
    let user = dword(CURRENT_USER, POLICIES, "NoRecycleFiles")?;
    let machine = dword(LOCAL_MACHINE, POLICIES, "NoRecycleFiles")?;
    Ok(Some(BinSettings {
        volume: text(&root).into(),
        no_recycle_policy: user.max(machine),
        size_policy_percent: dword(CURRENT_USER, POLICIES, "RecycleBinSize")?,
        bins,
        drive_bytes,
    }))
}

/// Bytes in this person's bin on the drive with this root.
pub(super) fn used_bytes(volume: &Path) -> io::Result<u64> {
    let root = wide(volume.as_os_str());
    let mut usage = BinUsage {
        struct_size: std::mem::size_of::<BinUsage>() as u32,
        bytes: 0,
        items: 0,
    };
    if unsafe { SHQueryRecycleBinW(root.as_ptr(), &mut usage) } < 0 {
        return Err(io::ErrorKind::Other.into());
    }
    Ok(usage.bytes.max(0) as u64)
}

/// The path with junctions and substituted drives in its folders resolved, as
/// the deletion itself will see it, and without the `\\?\` prefix.
fn real_path(path: &Path) -> io::Result<PathBuf> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let real = parent.canonicalize()?.join(name);
    let plain = real.to_str().and_then(|p| p.strip_prefix(r"\\?\"));
    Ok(match plain {
        Some(p) => match p.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}").into(),
            None => p.into(),
        },
        None => real,
    })
}

fn contains(folder: &Path, path: &Path) -> bool {
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.into());
    let lower = |p: &Path| {
        let p = p.to_string_lossy().to_lowercase();
        PathBuf::from(p.strip_prefix(r"\\?\").unwrap_or(&p))
    };
    lower(path).starts_with(lower(&folder))
}

fn bin(key: &str) -> io::Result<Bin> {
    Ok(Bin {
        nuke_on_delete: dword(CURRENT_USER, key, "NukeOnDelete")?,
        max_capacity_mb: dword(CURRENT_USER, key, "MaxCapacity")?,
    })
}

/// A DWORD value, or `None` if the key or the value does not exist.
fn dword(root: isize, key: &str, value: &str) -> io::Result<Option<u32>> {
    const DWORD_ONLY: u32 = 0x10;
    let (key, value) = (wide(key), wide(value));
    let mut data = 0u32;
    let mut size = 4u32;
    let code = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            value.as_ptr(),
            DWORD_ONLY,
            null_mut(),
            (&raw mut data).cast(),
            &mut size,
        )
    };
    match code {
        0 => Ok(Some(data)),
        NOT_FOUND => Ok(None),
        code => Err(io::Error::from_raw_os_error(code)),
    }
}

/// Names of the keys below `key` for this user; none if it does not exist.
fn subkeys(key: &str) -> io::Result<Vec<String>> {
    const READ: u32 = 0x2_0019;
    let key = wide(key);
    let mut open = 0;
    match unsafe { RegOpenKeyExW(CURRENT_USER, key.as_ptr(), 0, READ, &mut open) } {
        0 => {}
        NOT_FOUND => return Ok(Vec::new()),
        code => return Err(io::Error::from_raw_os_error(code)),
    }
    let mut names = Vec::new();
    let end = loop {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        let code = unsafe {
            RegEnumKeyExW(
                open,
                names.len() as u32,
                name.as_mut_ptr(),
                &mut len,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if code != 0 {
            break code;
        }
        names.push(text(&name));
    };
    unsafe { RegCloseKey(open) };
    match end {
        NO_MORE_ITEMS => Ok(names),
        code => Err(io::Error::from_raw_os_error(code)),
    }
}

/// Where a known folder such as Pictures is now.
fn known_folder(id: &str) -> Option<PathBuf> {
    let id = wide(id);
    let mut guid = [0u8; 16];
    if unsafe { CLSIDFromString(id.as_ptr(), &mut guid) } < 0 {
        return None;
    }
    let mut found = null_mut();
    let code = unsafe { SHGetKnownFolderPath(&guid, 0, 0, &mut found) };
    let path = (code >= 0 && !found.is_null()).then(|| {
        // SAFETY: on success this is a NUL-terminated string.
        let len = (0..).take_while(|&i| unsafe { *found.add(i) } != 0).count();
        OsString::from_wide(unsafe { std::slice::from_raw_parts(found, len) }).into()
    });
    unsafe { CoTaskMemFree(found.cast()) };
    path
}

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn text(buffer: &[u16]) -> String {
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

fn ok(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads this machine's real settings and changes nothing.
    #[test]
    fn settings_of_a_fixed_drive_can_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let found = settings(&dir.path().join("a.arw")).unwrap();
        // The temp folder may be on a drive without a bin; reading must work.
        if let Some(found) = found {
            assert!(!found.bins.is_empty() && found.drive_bytes > 0);
            used_bytes(&found.volume).unwrap();
        }
    }

    #[test]
    fn absent_keys_and_values_are_not_errors() {
        let gone = format!(r"{BIT_BUCKET}\Volume\{{spiteroom-no-such-volume}}");
        assert_eq!(dword(CURRENT_USER, &gone, "NukeOnDelete").unwrap(), None);
        assert!(subkeys(&gone).unwrap().is_empty());
    }

    #[test]
    fn a_redirected_folder_is_found_and_matched_by_whole_names() {
        let windows = known_folder("{F38BF404-1D43-42F2-9305-67DE0B28FC23}").unwrap();
        assert!(contains(&windows, &windows.join("a.arw")));
        let beside = PathBuf::from(format!("{}2", windows.display()));
        assert!(!contains(&windows, &beside.join("a.arw")));
        assert_eq!(known_folder("not a guid"), None);
    }

    #[test]
    fn an_unreachable_share_is_refused() {
        assert!(settings(Path::new(r"\\nas.invalid\photos\a.arw")).is_err());
    }
}
