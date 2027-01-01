//! The eframe adapter: one frame of whichever state the app is in.

use super::*;

impl eframe::App for RpeAppState {
    /// The last chance to save a change that is still pending.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let RpeAppState::Open(app) = self {
            app.commit_edit();
        }
    }

    #[cfg(feature = "stress-harness")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let RpeAppState::Open(app) = self {
            stress_harness::input(app, ctx, raw);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        texture_cleanup::run(frame);
        match self {
            RpeAppState::Open(app) => {
                #[cfg(target_os = "macos")]
                crate::native_settings::service(app, ui.ctx());
                if app.catalog_flow.reconnect.is_some() {
                    crate::settings::appearance::sync(app, ui.ctx());
                }
                if !crate::catalog_reconnect::show(app, ui.ctx()) {
                    app.ui(ui, frame);
                }
                #[cfg(any(windows, target_os = "macos"))]
                app.preview_state.screen.check_window(ui.ctx(), frame);
                #[cfg(feature = "stress-harness")]
                stress_harness::sample(app, ui.ctx(), frame);
            }
            RpeAppState::Recovery(screen) => match screen.ui(ui) {
                RecoveryOutcome::None => {}
                RecoveryOutcome::Recovered(catalog) => {
                    *self =
                        RpeAppState::Open(Box::new(RpeApp::new(catalog).enable_panic_recovery()));
                    if let RpeAppState::Open(app) = self {
                        rename_flow::check(app);
                        catalog_lifecycle::remember(app);
                    }
                }
                // Same shutdown path as the OS close button / quit shortcut,
                // rather than a raw process exit from inside a paint callback.
                RecoveryOutcome::Quit => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
            },
        }
        catalog_lifecycle::process_request(self);
    }
}
