//! Bridge the AppKit menu action to the next eframe frame.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock,
};

static CONTEXT: OnceLock<egui::Context> = OnceLock::new();
static REQUESTED: AtomicBool = AtomicBool::new(false);
static INSTALLED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    fn rpe_install_settings_menu_item() -> bool;
}

#[no_mangle]
extern "C" fn rpe_native_settings_requested() {
    REQUESTED.store(true, Ordering::Release);
    if let Some(ctx) = CONTEXT.get() {
        ctx.request_repaint();
    }
}

fn take_request(ctx: &egui::Context) -> bool {
    if !INSTALLED.load(Ordering::Relaxed) {
        CONTEXT.get_or_init(|| ctx.clone());
        // The adapter is called on AppKit's event-loop thread. The bridge
        // checks that thread again and waits for winit's menu to exist.
        if unsafe { rpe_install_settings_menu_item() } {
            INSTALLED.store(true, Ordering::Relaxed);
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
    REQUESTED.swap(false, Ordering::AcqRel)
}

pub(crate) fn service(app: &mut crate::RpeApp, ctx: &egui::Context) {
    if take_request(ctx) && app.catalog_flow.reconnect.is_none() && app.overlays.settings.is_none()
    {
        app.open_settings_overlay();
    }
}

#[cfg(test)]
pub(crate) fn request_for_test() {
    rpe_native_settings_requested();
}
