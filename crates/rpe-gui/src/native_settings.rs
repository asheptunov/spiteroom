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
    if take_request(ctx)
        && !crate::input_owner::dialog_open_except_import(app, ctx)
        && !egui::Popup::is_any_open(ctx)
        && !ctx.any_popup_open()
        && !app.overlays.asking_about_originals()
        && !app.overlays.rename.is_open()
        && app.catalog_flow.reconnect.is_none()
        && app.catalog_flow.request.is_none()
        && app.catalog_flow.upgrade.is_none()
        && app.develop.process_prompt.is_none()
        && app.support_flow.diagnostics_dialog.is_none()
        && !app.support_flow.feedback.is_open()
    {
        app.open_settings_overlay();
    }
}

#[cfg(test)]
pub(crate) fn request_for_test() -> std::sync::MutexGuard<'static, ()> {
    static TEST_REQUEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = TEST_REQUEST.lock().unwrap();
    rpe_native_settings_requested();
    guard
}

#[test]
fn native_settings_leaves_an_existing_modal_in_control() {
    let (mut app, id) = crate::smoke_helpers::app_in_develop();
    app.open_export_dialog_for(vec![id]);
    let ctx = egui::Context::default();
    let _request = request_for_test();
    service(&mut app, &ctx);
    assert!(app.export_flow.dialog.is_some());
    assert!(app.overlays.settings.is_none());
}
