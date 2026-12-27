//! Adaptive tone and its optional highlight cast correction.
use crate::egui;
use rpe_core::{
    develop::{offers_v2_switch, uses_fixed_recovery},
    DevelopSettings,
};

const REPAIR: &str = "Reduce highlight casts";
const HELP: &str = "Use the original white balance to reduce tints in clipped whites, even when Highlights is zero. Bright colors can lose saturation.";

pub(super) fn controls(ui: &mut egui::Ui, edit: &mut DevelopSettings) -> bool {
    let complete = edit.adaptive_tone && uses_fixed_recovery(edit);
    if !offers_v2_switch(edit, complete) {
        return false;
    }
    let mut enabled = edit.adaptive_tone;
    let response = crate::v2::toggle(ui, &mut enabled, "Adaptive tone");
    let changed = response.changed();
    if changed {
        edit.set_adaptive_tone(enabled);
    }
    let modern = edit.adaptive_tone_version.supports_fixed_recovery();
    let help = if enabled && !modern {
        "Turn Adaptive tone off and back on to use the latest adjustments and see Reduce highlight casts."
    } else {
        "Use the whole photo’s brightness to adjust Highlights and Shadows before bright colors clip."
    };
    crate::v2::help(response, help);
    if !enabled || !modern {
        return changed;
    }

    let mut reduce = uses_fixed_recovery(edit);
    let response = crate::v2::toggle(ui, &mut reduce, REPAIR);
    let toggled = response.changed();
    crate::v2::help(response, HELP);
    let repair_changed = toggled && edit.set_fixed_recovery(reduce);
    changed || repair_changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smoke_helpers::app_in_develop;
    use egui_kittest::{kittest::Queryable, Harness};
    use rpe_core::{test_support::saved_in_v2_0, AdaptiveToneVersion as Rev};

    #[test]
    fn cast_switch_preserves_existing_v7_edits() {
        let mut edit = DevelopSettings::default();
        saved_in_v2_0(&mut edit);
        edit.set_adaptive_tone(true);
        edit.adaptive_tone_version = Rev::LocalContrastV7;
        let mut h = Harness::new_ui_state(
            |ui, edit: &mut DevelopSettings| {
                controls(ui, edit);
            },
            edit,
        );
        h.run();
        for expected in [Rev::FixedRecovery, Rev::LocalContrastV7] {
            h.get_by_label(REPAIR).click();
            h.run();
            assert_eq!(h.state().adaptive_tone_version, expected);
        }
    }

    #[test]
    fn cast_correction_has_its_own_focus_help_and_history_step() {
        for preview in [false, true] {
            for theme in [egui::Theme::Light, egui::Theme::Dark] {
                let (mut app, _) = app_in_develop();
                let edit = app.develop.working_mut();
                saved_in_v2_0(edit);
                edit.set_adaptive_tone(true);
                edit.adaptive_tone_version = Rev::LocalContrastV6;
                app.commit_edit();
                let mut h = Harness::new_ui_state(
                    |ui, app: &mut crate::RpeApp| {
                        if app.light_controls(ui, false) {
                            app.stage_working(rpe_catalog::DevelopAction::Auto);
                        }
                        app.record_history(ui.ctx());
                    },
                    app,
                );
                crate::v2::enable(&h.ctx, preview);
                h.ctx.set_theme(theme);
                h.set_size(egui::vec2(265., 620.));
                h.run();
                assert!(h.query_by_label(REPAIR).is_none());
                for visible in [false, true] {
                    h.get_by_label("Adaptive tone").click();
                    h.run();
                    assert_eq!(h.query_by_label(REPAIR).is_some(), visible);
                }
                let ctrl = h.get_by_label(REPAIR);
                assert!(ctrl.rect().right() <= 265.);
                ctrl.focus();
                h.run();
                assert!(h.query_by_label(HELP).is_some());
                h.key_press(egui::Key::Space);
                h.run();
                assert!(rpe_core::develop::uses_fixed_recovery(
                    h.state().develop.working()
                ));
                h.state_mut().undo();
                h.run();
                assert_eq!(
                    h.state().develop.working().adaptive_tone_version,
                    Rev::LocalContrastV13
                );
                h.state_mut().redo();
                h.run();
                assert!(rpe_core::develop::uses_fixed_recovery(
                    h.state().develop.working()
                ));
                h.get_by_label(REPAIR).click();
                h.run();
                assert_eq!(
                    h.state().develop.working().adaptive_tone_version,
                    Rev::LocalContrastV13
                );
            }
        }
    }
}
