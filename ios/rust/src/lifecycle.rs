//! UIKit callbacks and the active request generation. All callbacks run on the main thread.
use std::{
    cell::{Cell, RefCell},
    sync::LazyLock,
};

use eframe::egui::Context;
use spiteroom_ios_bridge::{Lifecycle, Request};

static LIFECYCLE: LazyLock<Lifecycle> = LazyLock::new(Lifecycle::default);
thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
}

pub fn set_context(context: &Context) {
    CONTEXT.with_borrow_mut(|slot| *slot = Some(context.clone()));
}

pub fn lifecycle() -> Lifecycle {
    LIFECYCLE.clone()
}

pub fn request() -> Option<Request> {
    lifecycle().request()
}

fn repaint() {
    CONTEXT.with_borrow(|context| {
        if let Some(context) = context {
            context.request_repaint();
        }
    });
}

#[no_mangle]
extern "C" fn spiteroom_scene_attached(attached: bool) {
    LIFECYCLE.set_attached(attached);
    repaint();
}

#[no_mangle]
extern "C" fn spiteroom_scene_active(active: bool) {
    if ACTIVE.with(|was_active| was_active.replace(active)) && !active {
        crate::pending_journal::checkpoint();
    }
    LIFECYCLE.set_active(active);
    repaint();
}

#[no_mangle]
extern "C" fn spiteroom_cancel_requests() {
    LIFECYCLE.cancel();
    repaint();
}

#[cfg(test)]
#[test]
fn scene_resign_checkpoints_published_edit_without_egui_context() {
    use crate::pending_journal::{self, Candidate, Identity};
    use rpe_catalog::{Catalog, DevelopAction, RollPolicy};
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("fixture.dng");
    std::fs::write(
        &original,
        rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 512]),
    )
    .unwrap();
    let catalog = Catalog::open(directory.path().join("catalog.rpedb")).unwrap();
    let id = rpe_catalog::import::import_files(&catalog, &[original], RollPolicy::First)
        .unwrap()
        .imported[0];
    let asset = catalog.get(id).unwrap().unwrap();
    let path = pending_journal::path(catalog.path().unwrap());
    let mut target = asset.develop.clone();
    target.exposure = 0.75;
    let candidate = Candidate {
        format: 1,
        identity: Identity::new(&catalog, &asset).unwrap(),
        latest: None,
        base: asset.develop,
        target: target.clone(),
        action: DevelopAction::Auto.into(),
    };
    spiteroom_scene_active(true);
    pending_journal::publish(Some((path.clone(), candidate)), false);
    assert!(!path.exists());
    spiteroom_scene_active(false);
    pending_journal::await_write();
    assert_eq!(
        pending_journal::read(&path).unwrap().unwrap().target,
        target
    );
    pending_journal::publish(None, false);
    pending_journal::await_write();
    assert!(!path.exists());
}
