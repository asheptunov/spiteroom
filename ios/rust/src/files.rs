//! Native Files selection. Callbacks copy opaque bookmarks before returning.
use std::{
    cell::RefCell,
    ffi::{c_char, CStr},
    path::{Path, PathBuf},
    sync::Arc,
};

pub use crate::file_registry::{Grant, PhotoSource};

#[derive(Default)]
pub struct Selection {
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

pub fn pick(folders: bool) {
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

impl PhotoSource {
    pub fn acquire(
        &self,
        request: &spiteroom_ios_bridge::Request,
    ) -> Result<spiteroom_ios_bridge::native::NativeLease, String> {
        use spiteroom_ios_bridge::resolver::ReadableLease;
        use spiteroom_ios_bridge::Provider;
        let lease = spiteroom_ios_bridge::native::NativeProvider
            .acquire(&self.grant.bookmark, &self.relative, request)
            .map_err(|_| format!("Reconnect the source for {}", self.name()))?;
        let actual = rpe_catalog::import::hash_file_until(lease.path(), || request.cancelled())
            .map_err(|error| error.to_string())?;
        if actual != self.hash {
            return Err(format!(
                "The original for {} has changed. Open the original again.",
                self.name()
            ));
        }
        Ok(lease)
    }
}

pub fn enumerate(
    grant: Grant,
    request: &spiteroom_ios_bridge::Request,
) -> Result<Vec<PhotoSource>, String> {
    use spiteroom_ios_bridge::{resolver::ReadableLease, Provider};
    let grant = Arc::new(grant);
    let lease = spiteroom_ios_bridge::native::NativeProvider
        .acquire(&grant.bookmark, Path::new(""), request)
        .map_err(|_| format!("Could not open {}. Choose the source again.", grant.name))?;
    if !grant.folder {
        if !rpe_core::is_supported(lease.path()) {
            return Ok(Vec::new());
        }
        let hash = rpe_catalog::import::hash_file_until(lease.path(), || request.cancelled())
            .map_err(|error| error.to_string())?;
        if request.cancelled() {
            return Err("Import interrupted".into());
        }
        return Ok(vec![PhotoSource {
            grant,
            relative: PathBuf::new(),
            hash,
        }]);
    }
    let mut photos = Vec::new();
    let mut directories = vec![lease.path().to_path_buf()];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory).map_err(|error| error.to_string())? {
            if request.cancelled() {
                return Err("Import interrupted".into());
            }
            let entry = entry.map_err(|error| error.to_string())?;
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let kind = entry.file_type().map_err(|error| error.to_string())?;
            if kind.is_dir() {
                directories.push(entry.path());
            }
            if kind.is_file() && rpe_core::is_supported(&entry.path()) {
                let relative = entry
                    .path()
                    .strip_prefix(lease.path())
                    .map_err(|error| error.to_string())?
                    .to_owned();
                photos.push(PhotoSource {
                    grant: grant.clone(),
                    relative,
                    hash: String::new(),
                });
            }
        }
    }
    drop(lease);
    photos.sort_by(|left, right| left.relative.cmp(&right.relative));
    for photo in &mut photos {
        if request.cancelled() {
            return Err("Import interrupted".into());
        }
        let file = spiteroom_ios_bridge::native::NativeProvider
            .acquire(&grant.bookmark, &photo.relative, request)
            .map_err(|_| format!("Could not read {}", photo.name()))?;
        photo.hash = rpe_catalog::import::hash_file_until(file.path(), || request.cancelled())
            .map_err(|error| error.to_string())?;
    }
    if request.cancelled() {
        return Err("Import interrupted".into());
    }
    Ok(photos)
}
