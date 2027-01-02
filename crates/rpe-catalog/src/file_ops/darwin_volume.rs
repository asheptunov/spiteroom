//! CoreFoundation's filesystem capability query. It is used on iOS and tested
//! on macOS, where the production catalog retains its existing implementation.
use std::{ffi::c_void, os::unix::ffi::OsStrExt, path::Path, ptr};

type CFRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFURLVolumeIsLocalKey: CFRef;
    static kCFURLVolumeSupportsPersistentIDsKey: CFRef;
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: CFRef,
        buffer: *const u8,
        len: isize,
        is_directory: u8,
    ) -> CFRef;
    fn CFURLCopyResourcePropertyForKey(
        url: CFRef,
        key: CFRef,
        value: *mut CFRef,
        error: *mut CFRef,
    ) -> u8;
    fn CFGetTypeID(value: CFRef) -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(value: CFRef) -> u8;
    fn CFRelease(value: CFRef);
}

pub(super) fn has_persistent_ids(path: &Path) -> bool {
    let path_bytes = path.as_os_str().as_bytes();
    let Ok(len) = isize::try_from(path_bytes.len()) else {
        return false;
    };
    // SAFETY: the path bytes remain live for this call. CoreFoundation copies
    // them into a newly owned URL; a null result means it could not create one.
    unsafe {
        let url = CFURLCreateFromFileSystemRepresentation(ptr::null(), path_bytes.as_ptr(), len, 0);
        if url.is_null() {
            return false;
        }
        let supported = property_is_true(url, kCFURLVolumeIsLocalKey)
            && property_is_true(url, kCFURLVolumeSupportsPersistentIDsKey);
        CFRelease(url);
        supported
    }
}

/// Query one documented Boolean resource property. An unavailable or invalid
/// result is conservatively treated as false.
unsafe fn property_is_true(url: CFRef, key: CFRef) -> bool {
    let mut value = ptr::null();
    // SAFETY: caller supplies a live URL and a CoreFoundation resource key.
    // The error result is optional, and a successful Copy owns the value.
    unsafe {
        if CFURLCopyResourcePropertyForKey(url, key, &mut value, ptr::null_mut()) == 0
            || value.is_null()
        {
            return false;
        }
        let is_true = CFGetTypeID(value) == CFBooleanGetTypeID() && CFBooleanGetValue(value) != 0;
        CFRelease(value);
        is_true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_native_volume_has_persistent_ids() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("native file ü");
        std::fs::write(&path, b"test").unwrap();
        assert!(has_persistent_ids(&path));
        let moved = directory.path().join("moved file");
        std::fs::rename(&path, &moved).unwrap();
        assert!(has_persistent_ids(&moved));
    }
}
