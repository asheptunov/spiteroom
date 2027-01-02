//! Check the main-thread picker/drop callback protocol with a synthetic host.
#![allow(dead_code)]

#[path = "../src/file_registry.rs"]
mod file_registry;
#[path = "../src/files.rs"]
mod files;
#[path = "../src/source_scan.rs"]
mod source_scan;
#[path = "../src/staged_drop.rs"]
mod staged_drop;

use std::{cell::Cell, ffi::c_char};

thread_local! {
    static PICK_COUNT: Cell<usize> = const { Cell::new(0) };
    static PROFILE_COUNT: Cell<usize> = const { Cell::new(0) };
    static DESTINATION_COUNT: Cell<usize> = const { Cell::new(0) };
    static DROP_ENABLED: Cell<bool> = const { Cell::new(false) };
    static DROP_LOADING: Cell<bool> = const { Cell::new(false) };
}

#[no_mangle]
extern "C" fn spiteroom_pick_files(_: bool) {
    PICK_COUNT.set(PICK_COUNT.get() + 1);
}

#[no_mangle]
extern "C" fn spiteroom_pick_profile() -> bool {
    PROFILE_COUNT.set(PROFILE_COUNT.get() + 1);
    true
}

#[no_mangle]
extern "C" fn spiteroom_pick_copy_destination() -> bool {
    DESTINATION_COUNT.set(DESTINATION_COUNT.get() + 1);
    true
}

#[no_mangle]
extern "C" fn spiteroom_drop_enabled(enabled: bool) {
    DROP_ENABLED.set(enabled);
}

#[no_mangle]
extern "C" fn spiteroom_drop_loading() -> bool {
    DROP_LOADING.get()
}

extern "C" {
    fn spiteroom_picker_record(name: *const c_char, bytes: *const u8, length: usize, folder: bool);
    fn spiteroom_picker_finished(error: *const c_char);
    fn spiteroom_drop_finished(error: *const c_char);
}

#[test]
fn picker_and_drop_hold_admission_until_the_result_is_consumed() {
    files::set_drop_enabled(true);
    assert!(DROP_ENABLED.get());
    files::pick(false, files::Mode::Open);
    assert!(!DROP_ENABLED.get());
    files::pick(true, files::Mode::Copy);
    assert_eq!(PICK_COUNT.get(), 1);
    files::set_drop_enabled(true);
    assert!(!DROP_ENABLED.get());
    unsafe {
        spiteroom_picker_record(c"fixture.dng".as_ptr(), [1u8, 2].as_ptr(), 2, false);
        spiteroom_picker_finished(std::ptr::null());
        spiteroom_picker_finished(std::ptr::null());
    }
    // Dismissal has happened, but the result still belongs to the picker.
    files::set_drop_enabled(true);
    files::pick(true, files::Mode::Copy);
    assert!(!DROP_ENABLED.get());
    assert_eq!(PICK_COUNT.get(), 1);
    let selection = files::take_selection().unwrap();
    assert!(selection.mode == files::Mode::Open);
    assert_eq!(selection.grants[0].name, "fixture.dng");
    assert_eq!(selection.grants[0].bookmark, vec![1, 2]);
    files::set_drop_enabled(true);
    assert!(DROP_ENABLED.get());

    DROP_LOADING.set(true);
    files::pick(false, files::Mode::Copy);
    assert_eq!(PICK_COUNT.get(), 1);
    DROP_LOADING.set(false);
    unsafe { spiteroom_drop_finished(c"Drop cancelled.".as_ptr()) };
    files::set_drop_enabled(true);
    assert!(!DROP_ENABLED.get());
    files::pick(false, files::Mode::Copy);
    assert_eq!(PICK_COUNT.get(), 1);
    assert_eq!(
        files::take_selection().unwrap().error.as_deref(),
        Some("Drop cancelled.")
    );
    files::set_drop_enabled(true);
    assert!(DROP_ENABLED.get());
}

#[test]
fn profile_selection_is_independent_of_gallery_import_and_drop() {
    files::set_drop_enabled(true);
    assert!(DROP_ENABLED.get());
    assert!(files::pick_profile());
    assert!(!DROP_ENABLED.get());
    assert!(files::busy());
    files::pick(false, files::Mode::Copy);
    assert_eq!(PICK_COUNT.get(), 0);
    assert!(!files::pick_profile());
    assert_eq!(PROFILE_COUNT.get(), 1);
    unsafe {
        spiteroom_picker_record(c"proof.icc".as_ptr(), [1u8, 2].as_ptr(), 2, false);
        spiteroom_picker_finished(std::ptr::null());
        spiteroom_picker_finished(std::ptr::null());
    }
    assert!(files::take_selection().is_none());
    let selected = files::take_profile_selection().unwrap();
    assert_eq!(selected.grants[0].name, "proof.icc");
    assert!(!files::busy());
    files::pick(false, files::Mode::Copy);
    unsafe {
        spiteroom_picker_record(c"fixture.dng".as_ptr(), [3u8, 4].as_ptr(), 2, false);
        spiteroom_picker_finished(std::ptr::null());
    }
    assert!(files::take_profile_selection().is_none());
    assert!(files::take_selection().is_some());
}

#[test]
fn copy_destination_is_single_use_and_never_a_photo_import() {
    assert!(files::pick_copy_destination());
    assert!(!files::pick_profile());
    files::pick(true, files::Mode::Open);
    assert_eq!(PICK_COUNT.get(), 0);
    unsafe {
        spiteroom_picker_record(c"destination".as_ptr(), [7u8, 8].as_ptr(), 2, true);
        spiteroom_picker_finished(std::ptr::null());
        spiteroom_picker_finished(std::ptr::null());
    }
    assert!(files::take_selection().is_none());
    assert!(files::take_profile_selection().is_none());
    assert!(files::busy());
    assert!(!files::pick_copy_destination());
    files::set_drop_enabled(true);
    assert!(!DROP_ENABLED.get());
    let selected = files::take_copy_destination().unwrap().unwrap().unwrap();
    assert_eq!(selected.bookmark, vec![7, 8]);
    assert!(!files::busy());
    assert!(files::take_copy_destination().is_none());
    assert!(files::pick_copy_destination());
    unsafe { spiteroom_picker_finished(std::ptr::null()) };
    assert!(files::take_copy_destination().unwrap().unwrap().is_none());
    assert!(files::take_selection().is_none());
    assert!(files::pick_copy_destination());
    unsafe {
        spiteroom_picker_record(c"not-folder".as_ptr(), [1u8].as_ptr(), 1, false);
        spiteroom_picker_finished(std::ptr::null());
    }
    assert!(files::take_copy_destination().unwrap().is_err());
    assert!(!files::busy());
    assert_eq!(DESTINATION_COUNT.get(), 3);
}
