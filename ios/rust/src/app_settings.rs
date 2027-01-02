use eframe::egui;
use std::ffi::CString;
#[cfg(target_os = "ios")]
use std::ffi::{c_char, CStr};

#[cfg(target_os = "ios")]
extern "C" {
    fn spiteroom_reduce_motion() -> bool;
    fn spiteroom_build_version() -> *const c_char;
    fn spiteroom_share_diagnostics(report: *const c_char) -> bool;
}

pub(super) struct Settings {
    pub open: bool,
    pub shortcuts: super::shortcut_settings::Shortcuts,
    size: u32,
    version: String,
    share_failed: bool,
    animation_time: f32,
    preferences: Option<std::path::PathBuf>,
}

impl Settings {
    #[cfg(target_os = "ios")]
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
            shortcuts: super::shortcut_settings::Shortcuts::new(
                preferences
                    .as_ref()
                    .map(|path| path.with_file_name("keyboard-shortcuts.json")),
            ),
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
        let animation = if reduce_motion() {
            0.0
        } else {
            self.animation_time
        };
        if ctx.global_style().animation_time != animation {
            ctx.global_style_mut(|style| style.animation_time = animation);
        }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        library_ready: bool,
        mut catalog: impl FnMut(&mut egui::Ui),
    ) {
        if self.shortcuts.editing() {
            self.shortcuts.show(ctx);
            return;
        }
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
                    let response = ui.add_sized([70.0, 44.0], egui::Button::new("Close"));
                    #[cfg(test)]
                    ui.ctx().data_mut(|data| data.insert_temp(egui::Id::new("settings-close-rect"), response.rect));
                    if response.clicked() { self.open = false; }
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
                    ui.horizontal(|ui| {
                        ui.label("Keyboard shortcuts");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add_sized([104., 44.], egui::Button::new("Customize")).clicked() {
                                self.shortcuts.begin();
                            }
                        });
                    });
                    catalog(ui);
                    ui.separator();
                    ui.heading("Help");
                    ui.label("Select a photo to edit it. Pinch to zoom and drag to pan a zoomed photo. Tap Previous or Next to move through the library.");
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
                                !share_diagnostics(&report)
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

fn reduce_motion() -> bool {
    #[cfg(target_os = "ios")]
    {
        unsafe { spiteroom_reduce_motion() }
    }
    #[cfg(not(target_os = "ios"))]
    {
        false
    }
}

fn share_diagnostics(report: &std::ffi::CStr) -> bool {
    #[cfg(target_os = "ios")]
    {
        unsafe { spiteroom_share_diagnostics(report.as_ptr()) }
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = report;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_close_button_is_touch_reachable() {
        let ctx = egui::Context::default();
        super::super::tablet::style(&ctx);
        let mut settings = Settings {
            open: true,
            shortcuts: super::super::shortcut_settings::Shortcuts::new(None),
            size: 0,
            version: "Test".into(),
            share_failed: false,
            animation_time: 0.1,
            preferences: None,
        };
        let mut frame = |events| {
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1100.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |_| {
                    settings.show(&ctx, true, |_| {});
                },
            );
            settings.open
        };
        frame(vec![]);
        frame(vec![]);
        let pos = ctx
            .data(|data| data.get_temp::<egui::Rect>(egui::Id::new("settings-close-rect")))
            .unwrap()
            .center();
        assert!(frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE
            }
        ]));
        assert!(!frame(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE
        }]));
    }
}
