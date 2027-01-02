//! Native Files selection. Callbacks copy opaque bookmarks before returning.
use std::{
    cell::RefCell,
    ffi::{c_char, CStr},
};

pub use crate::file_registry::{Grant, PhotoSource};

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
    pub error: Option<String>,
}

thread_local! {
    static PENDING: RefCell<Selection> = RefCell::new(Selection::default());
    static FINISHED: RefCell<Option<Selection>> = const { RefCell::new(None) };
}

extern "C" {
    fn spiteroom_pick_files(folders: bool);
}

pub fn pick(folders: bool, mode: Mode) {
    PENDING.with_borrow_mut(|pending| pending.mode = mode);
    unsafe { spiteroom_pick_files(folders) }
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
    let mut selection = PENDING.with_borrow_mut(std::mem::take);
    if !error.is_null() {
        selection.error = Some(
            unsafe { CStr::from_ptr(error) }
                .to_string_lossy()
                .into_owned(),
        );
    }
    FINISHED.with_borrow_mut(|finished| *finished = Some(selection));
}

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
