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
    fn spiteroom_destination_scope_acquire(
        bookmark: *const u8,
        length: usize,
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

#[derive(Clone, Copy)]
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
        NativeLease::from_handle(handle, error, request)
    }
}

impl NativeLease {
    fn from_handle(
        handle: *mut c_void,
        error: i32,
        request: &Request,
    ) -> Result<Self, AccessError> {
        let handle = NonNull::new(handle).ok_or_else(|| access_error(error))?;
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

/// A single coordinated write lease for an explicitly chosen destination folder.
/// This cannot be constructed from an existing source lease.
pub struct NativeDestinationLease(NativeLease);

impl NativeDestinationLease {
    pub fn acquire(bookmark: &[u8], request: &Request) -> Result<Self, AccessError> {
        if request.cancelled() {
            return Err(AccessError::Cancelled);
        }
        let mut error = 0;
        let handle = unsafe {
            spiteroom_destination_scope_acquire(
                bookmark.as_ptr(),
                bookmark.len(),
                &mut error,
                cancelled,
                (request as *const Request).cast(),
            )
        };
        NativeLease::from_handle(handle, error, request).map(Self)
    }

    pub fn directory(&self) -> &Path {
        self.0.path()
    }
}

// A separate write-capable folder grant. A readable original lease cannot be
// promoted to a catalog lease, even if both files currently share a volume.
extern "C" {
    fn spiteroom_catalog_scope_acquire(
        bookmark: *const u8,
        length: usize,
        filename: *const c_char,
        error: *mut i32,
        cancelled: extern "C" fn(*const c_void) -> i32,
        context: *const c_void,
    ) -> *mut c_void;
    fn spiteroom_catalog_scope_path(lease: *mut c_void) -> *const c_char;
    fn spiteroom_catalog_scope_valid(lease: *mut c_void) -> i32;
    fn spiteroom_catalog_scope_begin(
        lease: *mut c_void,
        resources: *const *const c_char,
        count: usize,
        error: *mut i32,
        cancelled: extern "C" fn(*const c_void) -> i32,
        context: *const c_void,
    ) -> *mut c_void;
    fn spiteroom_catalog_scope_end(operation: *mut c_void);
    fn spiteroom_catalog_scope_release(lease: *mut c_void);
}

pub struct NativeCatalogProvider;
pub struct NativeCatalogLease {
    handle: NonNull<c_void>,
    directory: PathBuf,
}

// The native object's path is immutable after acquisition. Its revocation flag
// is atomic, and its single owning Rust handle synchronizes scope teardown.
unsafe impl Send for NativeCatalogLease {}
unsafe impl Sync for NativeCatalogLease {}

impl crate::portable_host::WritableCatalogLease for NativeCatalogLease {
    fn directory(&self) -> &Path {
        &self.directory
    }
    fn valid(&self) -> bool {
        unsafe { spiteroom_catalog_scope_valid(self.handle.as_ptr()) != 0 }
    }
    fn coordinate(
        &self,
        resources: &[PathBuf],
        request: &Request,
    ) -> Result<rpe_catalog::portable_session::Coordination, AccessError> {
        if request.cancelled() || !self.valid() {
            return Err(AccessError::Cancelled);
        }
        let resources = resources
            .iter()
            .map(|path| {
                CString::new(path.as_os_str().as_bytes()).map_err(|_| AccessError::Permission)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let pointers = resources
            .iter()
            .map(|path| path.as_ptr())
            .collect::<Vec<_>>();
        let mut error = 0;
        let operation = unsafe {
            spiteroom_catalog_scope_begin(
                self.handle.as_ptr(),
                pointers.as_ptr(),
                pointers.len(),
                &mut error,
                cancelled,
                (request as *const Request).cast(),
            )
        };
        let operation = NonNull::new(operation).ok_or_else(|| access_error(error))?;
        Ok(Box::new(NativeCatalogOperation(operation)))
    }
}

struct NativeCatalogOperation(NonNull<c_void>);
// The single owned native operation handle synchronizes on its release semaphore.
unsafe impl Send for NativeCatalogOperation {}
impl Drop for NativeCatalogOperation {
    fn drop(&mut self) {
        unsafe { spiteroom_catalog_scope_end(self.0.as_ptr()) }
    }
}

impl Drop for NativeCatalogLease {
    fn drop(&mut self) {
        unsafe { spiteroom_catalog_scope_release(self.handle.as_ptr()) }
    }
}

impl crate::portable_host::CatalogFolderProvider for NativeCatalogProvider {
    type Lease = NativeCatalogLease;
    fn acquire(
        &self,
        bookmark: &[u8],
        filename: &Path,
        request: &Request,
    ) -> Result<Self::Lease, AccessError> {
        if request.cancelled() {
            return Err(AccessError::Cancelled);
        }
        let filename =
            CString::new(filename.as_os_str().as_bytes()).map_err(|_| AccessError::Permission)?;
        let mut error = 0;
        let handle = unsafe {
            spiteroom_catalog_scope_acquire(
                bookmark.as_ptr(),
                bookmark.len(),
                filename.as_ptr(),
                &mut error,
                cancelled,
                (request as *const Request).cast(),
            )
        };
        let Some(handle) = NonNull::new(handle) else {
            return Err(access_error(error));
        };
        let path = unsafe { spiteroom_catalog_scope_path(handle.as_ptr()) };
        if path.is_null() {
            unsafe { spiteroom_catalog_scope_release(handle.as_ptr()) };
            return Err(AccessError::Other);
        }
        let path = unsafe { CStr::from_ptr(path) };
        let lease = NativeCatalogLease {
            handle,
            directory: PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes())),
        };
        if request.cancelled() {
            return Err(AccessError::Cancelled);
        }
        Ok(lease)
    }
}

fn access_error(error: i32) -> AccessError {
    match error {
        1 => AccessError::StaleGrant,
        2 => AccessError::Permission,
        3 => AccessError::Offline,
        4 => AccessError::Missing,
        5 => AccessError::Cancelled,
        _ => AccessError::Other,
    }
}
