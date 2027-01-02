use eframe::egui::{self, vec2, Color32, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder};
use rpe_core::{
    develop::{
        offers_v2_switch, set_spatial_dehaze, supports_smooth_vibrance, uses_fixed_recovery,
    },
    DevelopSettings,
};

use super::{adjustment, EditHistory, Knob, Lens, CONTROL, INK, SECONDARY};

pub(super) fn show(
    ui: &mut Ui,
    history: &mut EditHistory,
    active: &Option<Knob>,
    fine: bool,
    columns: usize,
    next: &mut Option<Knob>,
    fine_detail_supported: bool,
) {
    let columns = if ui.available_width() < 440.0 {
        1
    } else {
        columns
    };
    let edit = history.working_mut();
    if offers_v2_switch(edit, edit.edge_demosaic) {
        let ai = edit.ai_denoise.requested();
        let mut enabled = fine_detail_supported
            && if ai {
                edit.ai_denoise.detailed_input()
            } else {
                edit.edge_demosaic
            };
        let help = if !fine_detail_supported {
            "Choose a Bayer or X-Trans RAW photo to use this setting."
        } else if ai && edit.ai_denoise.detailed_input() {
            "Denoise recovers fine detail automatically. Turn off Denoise to choose this setting."
        } else if ai {
            "Turn off Denoise to recover fine detail."
        } else {
            "Rebuild fine edges from the original RAW samples. The first preview can take longer."
        };
        if toggle_enabled(
            ui,
            &mut enabled,
            "Recover fine detail",
            help,
            fine_detail_supported && !ai,
        ) {
            edit.set_edge_demosaic(enabled);
        }
    }
    processing(ui, edit, Lens::Detail);
    for (title, group) in [
        ("Sharpening", Knob::SHARPEN.as_slice()),
        ("Manual noise reduction", Knob::NOISE.as_slice()),
    ] {
        ui.heading(title);
        rows(ui, history, active, fine, columns, next, group, (0.0, 0.0));
    }
}

pub(super) fn rows(
    ui: &mut Ui,
    history: &mut EditHistory,
    active: &Option<Knob>,
    fine: bool,
    columns: usize,
    next: &mut Option<Knob>,
    group: &[Knob],
    as_shot: (f32, f32),
) {
    let controls: Vec<_> = group
        .iter()
        .copied()
        .filter(|kind| kind.available(history.working()))
        .collect();
    let width = (ui.available_width() - 12.0 * (columns - 1) as f32) / columns as f32;
    for group in controls.chunks(columns) {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 88.0), Sense::hover());
        for (column, &kind) in group.iter().enumerate() {
            let rect = Rect::from_min_size(
                row.min + vec2(column as f32 * (width + 12.0), 0.0),
                vec2(width, 88.0),
            );
            let mut value = kind.value(history.working(), as_shot);
            let original = value;
            let enabled = kind.enabled(history.working());
            let mut child = ui.new_child(UiBuilder::new().id_salt(kind.label()).max_rect(rect));
            child.set_clip_rect(rect.intersect(ui.clip_rect()));
            if !enabled {
                child.disable();
            }
            if adjustment(&mut child, rect, kind, &mut value, *active, fine) {
                *next = Some(kind);
            }
            if original != value {
                kind.set(history.working_mut(), value, as_shot);
            }
        }
    }
}

fn toggle(ui: &mut Ui, value: &mut bool, label: &str, help: &str) -> bool {
    toggle_enabled(ui, value, label, help, true)
}

fn toggle_enabled(ui: &mut Ui, value: &mut bool, label: &str, help: &str, enabled: bool) -> bool {
    ui.horizontal(|ui| {
        ui.add_sized(
            [ui.available_width() - 112.0, CONTROL],
            egui::Label::new(label).wrap(),
        )
        .on_hover_text(help);
        let help_id = ui.id().with((label, "help"));
        let info = ui.add_sized([44.0, CONTROL], egui::Button::new("ⓘ"));
        info.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{label} help"))
        });
        if info.clicked() {
            let open = ui.data(|d| d.get_temp::<bool>(help_id).unwrap_or(false));
            ui.data_mut(|d| d.insert_temp(help_id, !open));
        }
        if info.has_focus() {
            info.show_tooltip_text(help);
        }
        if ui.data(|d| d.get_temp::<bool>(help_id).unwrap_or(false)) {
            let mut open = true;
            egui::Window::new(label)
                .id(help_id)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ui.ctx(), |ui| {
                    ui.label(help);
                });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                open = false;
            }
            ui.data_mut(|d| d.insert_temp(help_id, open));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (hit, response) = ui
                .add_enabled_ui(enabled, |ui| {
                    ui.allocate_exact_size(vec2(52.0, CONTROL), Sense::click())
                })
                .inner;
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Checkbox,
                    enabled && ui.is_enabled(),
                    *value,
                    label,
                )
            });
            let rail = Rect::from_center_size(hit.center(), vec2(46.0, 26.0));
            let fill = if *value {
                Color32::from_gray(110)
            } else {
                Color32::from_gray(55)
            };
            let rim = if response.has_focus() || response.hovered() {
                INK
            } else {
                SECONDARY
            };
            let painter = ui.painter();
            let ink = if enabled { INK } else { SECONDARY };
            painter.rect(rail, 13, fill, Stroke::new(1.0, rim), StrokeKind::Inside);
            let x = if *value {
                rail.right() - 13.0
            } else {
                rail.left() + 13.0
            };
            painter.circle_filled(egui::pos2(x, rail.center().y), 9.0, ink);
            if response.has_focus() {
                response.show_tooltip_text(help);
            }
            let response = response.on_hover_text(help).on_disabled_hover_text(help);
            if response.clicked() {
                *value = !*value;
                true
            } else {
                false
            }
        })
        .inner
    })
    .inner
}

pub(super) fn processing(ui: &mut Ui, edit: &mut DevelopSettings, lens: Lens) {
    match lens {
        Lens::Light => {
            let complete = edit.adaptive_tone && uses_fixed_recovery(edit);
            if offers_v2_switch(edit, complete) {
                let mut enabled = edit.adaptive_tone;
                if toggle(ui, &mut enabled, "Adaptive tone", "Use the whole photo’s brightness to adjust Highlights and Shadows before bright colors clip.") {
                    edit.set_adaptive_tone(enabled);
                }
                if enabled && edit.adaptive_tone_version.supports_fixed_recovery() {
                    let mut reduce = uses_fixed_recovery(edit);
                    if toggle(ui, &mut reduce, "Reduce highlight casts", "Use the original white balance to reduce tints in clipped whites. Bright colors can lose saturation.") {
                        edit.set_fixed_recovery(reduce);
                    }
                }
            }
        }
        Lens::Color => {
            if supports_smooth_vibrance(edit) && offers_v2_switch(edit, edit.smooth_vibrance) {
                toggle(
                    ui,
                    &mut edit.smooth_vibrance,
                    "Smooth Vibrance",
                    "Increase Vibrance more gently to protect strong colors. Applies above zero.",
                );
            }
            let mut enabled = edit.spatial_dehaze;
            if offers_v2_switch(edit, enabled) && toggle(ui, &mut enabled, "Adaptive Dehaze", "Adjust Dehaze to the amount of haze in each area of the photo, including inside masks.") {
                set_spatial_dehaze(edit, enabled);
            }
        }
        Lens::Grading => {}
        Lens::Detail => {
            if offers_v2_switch(edit, edit.float_sharpen) {
                toggle(
                    ui,
                    &mut edit.float_sharpen,
                    "Precision sharpening",
                    "Sharpen fine texture while limiting halos around edges.",
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_processing_switches_are_undoable() {
        let mut legacy = DevelopSettings::default();
        legacy.upgrade_process();
        rpe_core::test_support::saved_in_v2_0(&mut legacy);
        legacy.set_adaptive_tone(false);
        let mut history = EditHistory::new(legacy.clone());
        assert!(offers_v2_switch(history.working(), false));
        history.working_mut().set_adaptive_tone(true);
        assert!(history.commit());
        assert!(history.working().adaptive_tone);
        assert!(history.undo());
        assert_eq!(history.working(), &legacy);
        assert!(history.redo());
        assert!(history.working().adaptive_tone);
    }

    #[test]
    fn lens_scroll_ids_are_distinct_and_stable() {
        let ctx = egui::Context::default();
        let root = egui::Id::new("adjustments");
        let light = root.with(("lens-controls", Lens::Light));
        let color = root.with(("lens-controls", Lens::Color));
        let detail = root.with(("lens-controls", Lens::Detail));
        let mut state = egui::scroll_area::State::default();
        state.offset.y = 260.0;
        state.store(&ctx, detail);
        assert!(egui::scroll_area::State::load(&ctx, light).is_none());
        assert!(egui::scroll_area::State::load(&ctx, color).is_none());
        assert_eq!(
            egui::scroll_area::State::load(&ctx, detail)
                .unwrap()
                .offset
                .y,
            260.0
        );
    }
}
