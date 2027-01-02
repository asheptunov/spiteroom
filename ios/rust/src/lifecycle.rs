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
