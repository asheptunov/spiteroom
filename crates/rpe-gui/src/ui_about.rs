//! `impl RpeApp` method for the About window.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    pub(crate) fn about_overlay_ui(&mut self, ctx: &egui::Context) {
        if !self.overlays.about {
            return;
        }

        let mut keep_open = true;
        let window = egui::Window::new(format!("About {}", branding::APP_NAME))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    // The full pose, which carries the artist's own signature
                    // in the artwork -- so About is where it belongs.
                    let art = branding::texture(ui.ctx(), "brand_about", branding::ABOUT_PNG);
                    let width = 300.0;
                    let aspect = art.size()[1] as f32 / art.size()[0] as f32;
                    branding::art_on_plate(ui, &art, egui::vec2(width, width * aspect));

                    ui.add_space(4.0);
                    ui.heading(branding::APP_NAME);
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    crate::v2::note(ui, crate::catalog_upgrade::build_label());

                    ui.add_space(8.0);
                    ui.label(branding::ARTWORK_CREDIT);
                });
            });

        crate::v2_focus::hold(&window);
        if !keep_open || crate::input_owner::escape_dialog(ctx) {
            self.overlays.about = false;
        }
    }
}
