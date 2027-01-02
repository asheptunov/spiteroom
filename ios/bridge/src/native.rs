//! The native adapter retains the coordination callback until release.
use crate::{resolver::ReadableLease, AccessError, Provider, Request};
use std::{
    ffi::{c_char, c_void, CStr, CString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::NonNull,
};

extern "C" {
    fn spiteroom_scope_acquire(
        bookmark: *const u8,
        length: usize,
        relative: *const c_char,
        error: *mut i32,
        cancelled: extern "C" fn(*const c_void) -> i32,
        context: *const c_void,
    ) -> *mut c_void;
    fn spiteroom_scope_path(lease: *mut c_void) -> *const c_char;
    fn spiteroom_scope_release(lease: *mut c_void);
}

extern "C" fn cancelled(context: *const c_void) -> i32 {
    // The request stays borrowed until the synchronous acquire returns.
    i32::from(unsafe { &*context.cast::<Request>() }.cancelled())
}

pub struct NativeProvider;
pub struct NativeLease {
    handle: NonNull<c_void>,
    path: PathBuf,
}
// The opaque Objective-C object owns immutable path bytes after acquisition;
// release only signals its thread-safe semaphore. Rust owns the handle once.
unsafe impl Send for NativeLease {}
unsafe impl Sync for NativeLease {}

impl ReadableLease for NativeLease {
    fn path(&self) -> &Path {
        &self.path
    }
}
impl Drop for NativeLease {
    fn drop(&mut self) {
        unsafe { spiteroom_scope_release(self.handle.as_ptr()) }
    }
}
impl Provider for NativeProvider {
    type Lease = NativeLease;
    fn acquire(
        &self,
        bookmark: &[u8],
        relative: &Path,
        request: &Request,
    ) -> Result<NativeLease, AccessError> {
        if request.cancelled() {
            return Err(AccessError::Cancelled);
        }
        let relative =
            CString::new(relative.as_os_str().as_bytes()).map_err(|_| AccessError::Permission)?;
        let mut error = 0;
        let handle = unsafe {
            spiteroom_scope_acquire(
                bookmark.as_ptr(),
                bookmark.len(),
                relative.as_ptr(),
                &mut error,
                cancelled,
                (request as *const Request).cast(),
            )
        };
        let Some(handle) = NonNull::new(handle) else {
            return Err(match error {
                1 => AccessError::StaleGrant,
                2 => AccessError::Permission,
                3 => AccessError::Offline,
                4 => AccessError::Missing,
                5 => AccessError::Cancelled,
                _ => AccessError::Other,
            });
        };
        let path = unsafe { spiteroom_scope_path(handle.as_ptr()) };
        if path.is_null() {
            unsafe { spiteroom_scope_release(handle.as_ptr()) };
            return Err(AccessError::Other);
        }
        let path = unsafe { CStr::from_ptr(path) };
        let lease = NativeLease {
            handle,
            path: PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes())),
        };
        if request.cancelled() {
            return Err(AccessError::Cancelled);
        }
        Ok(lease)
    }
}
