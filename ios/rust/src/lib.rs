//! Shared iPad app runtime. UIKit's entry point is provided by winit.

#[cfg(target_os = "ios")]
mod app;
#[cfg(target_os = "ios")]
mod card_copy;
#[cfg(target_os = "ios")]
mod card_import;
#[cfg(target_os = "ios")]
mod catalog_session;
#[cfg(target_os = "ios")]
mod copy_originals;
#[cfg(target_os = "ios")]
mod diagnostics;
#[cfg(target_os = "ios")]
mod file_registry;
#[cfg(target_os = "ios")]
mod files;
#[cfg(target_os = "ios")]
mod gallery_thumbs;
#[cfg(target_os = "ios")]
mod gestures;
#[cfg(target_os = "ios")]
mod lifecycle;
#[cfg(target_os = "ios")]
mod local_backup;
#[cfg(target_os = "ios")]
mod local_rename;
#[cfg(target_os = "ios")]
mod pending_journal;
#[cfg(target_os = "ios")]
mod render;
#[cfg(target_os = "ios")]
mod render_denoise;
#[cfg(target_os = "ios")]
mod source_scan;
#[cfg(target_os = "ios")]
mod staged_drop;

#[cfg(target_os = "ios")]
extern "C" {
    fn spiteroom_attach_view(view: *mut std::ffi::c_void);
    fn spiteroom_log(message: *const std::ffi::c_char);
}

#[cfg(target_os = "ios")]
fn log(message: &str) {
    if let Ok(message) = std::ffi::CString::new(message) {
        // The Objective-C logger borrows the message only for this call.
        unsafe { spiteroom_log(message.as_ptr()) }
    }
}

/// Run the app on the UIKit main thread.
///
/// # Safety
/// `raw_path` may be null for an empty app. Otherwise, it must point to a readable
/// NUL-terminated filesystem path until this function has copied it.
#[cfg(target_os = "ios")]
#[no_mangle]
pub unsafe extern "C" fn spiteroom_main(raw_path: *const std::ffi::c_char) {
    use std::{ffi::CStr, os::unix::ffi::OsStrExt, path::PathBuf};

    diagnostics::install();
    render::recover_exports();
    let _ = std::fs::remove_dir_all(staged_drop::root());

    let path = if raw_path.is_null() {
        None
    } else {
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(
            unsafe { CStr::from_ptr(raw_path) }.to_bytes(),
        )))
    };
    let mut options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        run_and_return: false,
        event_loop_builder: Some(Box::new(|_| {
            log("[spiteroom-ios] configuring winit event loop");
        })),
        window_builder: Some(Box::new(|builder| {
            log("[spiteroom-ios] configuring UIKit window");
            builder
        })),
        ..Default::default()
    };

    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        let default_descriptor = std::sync::Arc::clone(&setup.device_descriptor);
        setup.device_descriptor = std::sync::Arc::new(move |adapter| {
            let mut descriptor = default_descriptor(adapter);
            // Metal on iPad can expose 15 varyings. The egui shaders need fewer.
            let supported = adapter.limits().max_inter_stage_shader_variables;
            let requested = &mut descriptor.required_limits.max_inter_stage_shader_variables;
            *requested = (*requested).min(supported);
            log(&format!(
                "[spiteroom-ios] Metal varyings adapter={supported} requested={requested}"
            ));
            descriptor
        });
    }

    log("[spiteroom-ios] starting egui/WGPU (Metal)");
    if let Err(error) = eframe::run_native(
        "Spiteroom",
        options,
        Box::new(move |context| {
            use wgpu::rwh::{HasWindowHandle, RawWindowHandle};

            log("[spiteroom-ios] eframe window and Metal surface created");
            gestures::set_context(&context.egui_ctx);
            lifecycle::set_context(&context.egui_ctx);
            if let Ok(handle) = context.window_handle() {
                if let RawWindowHandle::UiKit(handle) = handle.as_raw() {
                    // The current eframe window owns this UIView through the call.
                    unsafe { spiteroom_attach_view(handle.ui_view.as_ptr()) };
                }
            }
            let app: Box<dyn eframe::App> = Box::new(app::EmptyApp::new(path, context));
            Ok(app)
        }),
    ) {
        log(&format!("[spiteroom-ios] startup failed: {error}"));
    }
}
