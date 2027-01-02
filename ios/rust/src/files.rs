//! Native Files selection. Callbacks copy opaque bookmarks before returning.
use crate::staged_drop::StagedFiles;
use std::{
    cell::{Cell, RefCell},
    ffi::{c_char, CStr},
};

pub use crate::file_registry::Grant;
#[cfg(target_os = "ios")]
use crate::file_registry::PhotoSource;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Open,
    Copy,
}

#[derive(Default)]
pub struct Selection {
    pub mode: Mode,
    pub grants: Vec<Grant>,
    pub staged: StagedFiles,
    pub error: Option<String>,
}

#[derive(Clone, Copy)]
enum Picker {
    Photos,
    Profile,
    CopyDestination,
}

/// Ephemeral grant for one explicit Copy originals action.
/// This grant is never added to the source registry.
pub struct CopyDestination {
    pub bookmark: Vec<u8>,
}

type CopySelection = Result<Option<CopyDestination>, String>;

thread_local! {
    static PICKING: Cell<Option<Picker>> = const { Cell::new(None) };
    static PENDING: RefCell<Selection> = RefCell::new(Selection::default());
    static DROPPED: RefCell<StagedFiles> = RefCell::new(StagedFiles::default());
    static FINISHED: RefCell<Option<Selection>> = const { RefCell::new(None) };
    static PROFILE_FINISHED: RefCell<Option<Selection>> = const { RefCell::new(None) };
    static COPY_FINISHED: RefCell<Option<CopySelection>> = const { RefCell::new(None) };
}

extern "C" {
    fn spiteroom_pick_files(folders: bool);
    fn spiteroom_drop_enabled(enabled: bool);
    fn spiteroom_drop_loading() -> bool;
    fn spiteroom_drop_cancelling() -> bool;
    fn spiteroom_drop_cancel();
    fn spiteroom_pick_profile() -> bool;
    fn spiteroom_pick_copy_destination() -> bool;
}

pub fn pick(folders: bool, mode: Mode) {
    if busy() {
        return;
    }
    PICKING.set(Some(Picker::Photos));
    PENDING.with_borrow_mut(|pending| pending.mode = mode);
    unsafe {
        spiteroom_drop_enabled(false);
        spiteroom_pick_files(folders);
    }
}

pub fn set_drop_enabled(enabled: bool) {
    unsafe { spiteroom_drop_enabled(enabled && !busy()) }
}

pub fn busy() -> bool {
    PICKING.get().is_some()
        || FINISHED.with_borrow(Option::is_some)
        || PROFILE_FINISHED.with_borrow(Option::is_some)
        || COPY_FINISHED.with_borrow(Option::is_some)
        || drop_loading()
}

pub fn drop_loading() -> bool {
    unsafe { spiteroom_drop_loading() }
}

pub fn drop_cancelling() -> bool {
    unsafe { spiteroom_drop_cancelling() }
}

pub fn cancel_drop() {
    unsafe { spiteroom_drop_cancel() }
}

#[no_mangle]
extern "C" fn spiteroom_drop_stage_root() -> *const c_char {
    use std::{ffi::CString, os::unix::ffi::OsStrExt, sync::OnceLock};
    static ROOT: OnceLock<CString> = OnceLock::new();
    ROOT.get_or_init(|| CString::new(crate::staged_drop::root().as_os_str().as_bytes()).unwrap())
        .as_ptr()
}

#[no_mangle]
unsafe extern "C" fn spiteroom_drop_accepts_name(name: *const c_char) -> bool {
    use std::{os::unix::ffi::OsStrExt, path::Path};
    let name = unsafe { CStr::from_ptr(name) }.to_bytes();
    rpe_core::is_supported(Path::new(std::ffi::OsStr::from_bytes(name)))
}

#[no_mangle]
unsafe extern "C" fn spiteroom_dropped_file(path: *const c_char) -> bool {
    use std::{os::unix::ffi::OsStrExt, path::PathBuf};
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(
        unsafe { CStr::from_ptr(path) }.to_bytes(),
    ));
    DROPPED.with_borrow_mut(|staged| staged.push(path))
}

#[no_mangle]
unsafe extern "C" fn spiteroom_drop_finished(error: *const c_char) {
    let error = (!error.is_null()).then(|| {
        unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned()
    });
    let staged = DROPPED.with_borrow_mut(std::mem::take);
    FINISHED.with_borrow_mut(|finished| {
        *finished = Some(Selection {
            mode: Mode::Copy,
            staged,
            error,
            ..Default::default()
        })
    });
}

pub fn pick_profile() -> bool {
    if busy() {
        return false;
    }
    PICKING.set(Some(Picker::Profile));
    PROFILE_FINISHED.with_borrow_mut(|slot| *slot = None);
    if unsafe {
        spiteroom_drop_enabled(false);
        spiteroom_pick_profile()
    } {
        true
    } else {
        PICKING.set(None);
        false
    }
}

pub fn pick_copy_destination() -> bool {
    if busy() {
        return false;
    }
    PICKING.set(Some(Picker::CopyDestination));
    if unsafe {
        spiteroom_drop_enabled(false);
        spiteroom_pick_copy_destination()
    } {
        true
    } else {
        PICKING.set(None);
        false
    }
}

pub fn take_copy_destination() -> Option<CopySelection> {
    COPY_FINISHED.with_borrow_mut(Option::take)
}

fn copy_destination(selection: Selection) -> CopySelection {
    if let Some(error) = selection.error {
        return Err(error);
    }
    let mut grants = selection.grants.into_iter();
    let Some(grant) = grants.next() else {
        return Ok(None);
    };
    if !grant.folder || grant.bookmark.is_empty() || grants.next().is_some() {
        return Err("Choose one destination folder in Files.".into());
    }
    Ok(Some(CopyDestination {
        bookmark: grant.bookmark,
    }))
}

pub fn take_profile_selection() -> Option<Selection> {
    PROFILE_FINISHED.with_borrow_mut(Option::take)
}

pub fn take_selection() -> Option<Selection> {
    FINISHED.with_borrow_mut(Option::take)
}

#[no_mangle]
unsafe extern "C" fn spiteroom_picker_record(
    name: *const c_char,
    bytes: *const u8,
    length: usize,
    folder: bool,
) {
    if PICKING.get().is_none() {
        return;
    }
    let name = unsafe { CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned();
    let bookmark = unsafe { std::slice::from_raw_parts(bytes, length) }.to_vec();
    PENDING.with_borrow_mut(|pending| {
        pending.grants.push(Grant {
            name,
            bookmark,
            folder,
            managed: false,
        })
    });
}

#[no_mangle]
unsafe extern "C" fn spiteroom_picker_finished(error: *const c_char) {
    let Some(picker) = PICKING.replace(None) else {
        return;
    };
    let mut selection = PENDING.with_borrow_mut(std::mem::take);
    if !error.is_null() {
        selection.error = Some(
            unsafe { CStr::from_ptr(error) }
                .to_string_lossy()
                .into_owned(),
        );
    }
    match picker {
        Picker::Profile => PROFILE_FINISHED.with_borrow_mut(|finished| *finished = Some(selection)),
        Picker::Photos => FINISHED.with_borrow_mut(|finished| *finished = Some(selection)),
        Picker::CopyDestination => {
            COPY_FINISHED.with_borrow_mut(|finished| *finished = Some(copy_destination(selection)))
        }
    }
}

#[cfg(target_os = "ios")]
pub fn enumerate(
    grant: Grant,
    request: &spiteroom_ios_bridge::Request,
) -> Result<Vec<PhotoSource>, String> {
    use spiteroom_ios_bridge::{native::NativeProvider, resolver::ReadableLease};
    let mut photos = Vec::new();
    for candidate in crate::source_scan::discover(grant, &NativeProvider, request)? {
        let lease = candidate.acquire(&NativeProvider, request)?;
        let hash = rpe_catalog::import::hash_file_until(lease.path(), || request.cancelled())
            .map_err(|error| error.to_string())?;
        photos.push(candidate.with_hash(hash));
    }
    if request.cancelled() {
        return Err("Import interrupted".into());
    }
    Ok(photos)
}
