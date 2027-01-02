use eframe::egui;
use std::ffi::{c_char, CStr, CString};

extern "C" {
    fn spiteroom_reduce_motion() -> bool;
    fn spiteroom_build_version() -> *const c_char;
    fn spiteroom_share_diagnostics(report: *const c_char) -> bool;
}

pub(super) struct Settings {
    pub open: bool,
    size: u32,
    version: String,
    share_failed: bool,
    animation_time: f32,
    preferences: Option<std::path::PathBuf>,
}

impl Settings {
    pub fn new(ctx: &egui::Context, preferences: Option<std::path::PathBuf>) -> Self {
        let size = preferences
            .as_deref()
            .map_or(0, super::settings_preferences::load);
        let pointer = unsafe { spiteroom_build_version() };
        let version = if pointer.is_null() {
            "Unavailable".to_owned()
        } else {
            unsafe { CStr::from_ptr(pointer) }
                .to_string_lossy()
                .into_owned()
        };
        let settings = Self {
            open: false,
            size,
            version,
            share_failed: false,
            animation_time: ctx.global_style().animation_time,
            preferences,
        };
        settings.apply(ctx);
        settings
    }

    pub fn apply(&self, ctx: &egui::Context) {
        ctx.set_zoom_factor([1.0, 1.1, 1.2][self.size as usize]);
        self.apply_motion(ctx);
    }

    pub fn apply_motion(&self, ctx: &egui::Context) {
        let animation = if unsafe { spiteroom_reduce_motion() } {
            0.0
        } else {
            self.animation_time
        };
        if ctx.global_style().animation_time != animation {
            ctx.global_style_mut(|style| style.animation_time = animation);
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, library_ready: bool) {
        let report = format!(
            "Spiteroom {}\nRenderer: Metal\nLibrary: {}\nPeak memory: {}",
            self.version,
            if library_ready {
                "Available"
            } else {
                "Unavailable"
            },
            super::memory_label(crate::render::peak_footprint_mib())
        );
        let modal = super::tablet::dialog("app-settings", ctx).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(220.0, 500.0));
            ui.horizontal(|ui| {
                ui.heading("Settings");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_sized([70.0, 44.0], egui::Button::new("Close")).clicked() { self.open = false; }
                });
            });
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 130.0).max(100.0))
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .show(ui, |ui| {
                    ui.heading("Appearance");
                    ui.horizontal(|ui| {
                        ui.label("Interface size");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            egui::ComboBox::from_id_salt("interface-size")
                                .selected_text(["Default", "Large", "Extra large"][self.size as usize])
                                .show_ui(ui, |ui| {
                                    for (index, label) in ["Default", "Large", "Extra large"].iter().enumerate() {
                                        if ui.selectable_value(&mut self.size, index as u32, *label).changed() {
                                            if let Some(path) = &self.preferences {
                                                let _ = super::settings_preferences::save(path, self.size);
                                            }
                                            self.apply(ctx);
                                        }
                                    }
                                });
                        });
                    });
                    ui.separator();
                    ui.heading("Help");
                    ui.label("Select a photo to edit it. Pinch to zoom and drag to pan a zoomed photo. Tap Previous or Next to move through the library.");
                    ui.collapsing("Keyboard shortcuts", |ui| {
                        for (keys, action) in [
                            ("← / →", "Previous / next photo"),
                            ("Space", "Switch between fit and actual size"),
                            ("⌘ + / −", "Zoom in / out"),
                            ("[ / ]", "Decrease / increase brush size"),
                            ("Tab / Shift + Tab", "Move keyboard focus"),
                            ("Enter", "Activate focused control"),
                            ("Escape", "Dismiss dialog"),
                        ] {
                            ui.horizontal_wrapped(|ui| { ui.strong(keys); ui.label(action); });
                        }
                    });
                    ui.separator();
                    ui.heading("About Spiteroom");
                    ui.horizontal(|ui| {
                        ui.label("Version");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { ui.label(&self.version); });
                    });
                    ui.separator();
                    ui.heading("Diagnostics");
                    ui.label("Share the version, renderer, library availability and peak memory through iPadOS.");
                    ui.monospace(&report);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Share diagnostic report").clicked() {
                            self.share_failed = CString::new(report.as_str()).map_or(true, |report| {
                                !unsafe { spiteroom_share_diagnostics(report.as_ptr()) }
                            });
                        }
                    });
                    if self.share_failed { ui.label("Sharing is unavailable. Try again."); }
                });
        });
        if modal.should_close() {
            self.open = false;
        }
    }
}
