use eframe::egui::{vec2, Rect, Sense, Ui, UiBuilder};
use rpe_core::{
    develop::{
        offers_v2_switch, set_spatial_dehaze, supports_smooth_vibrance, uses_fixed_recovery,
    },
    DevelopSettings,
};

use super::switch::{toggle, toggle_enabled};
use super::{adjustment, EditHistory, Knob, Lens};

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
    use eframe::egui;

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
