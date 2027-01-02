//! Light and Color slider controls.
use super::*;

impl RpeApp {
    pub(crate) fn light_controls(&mut self, ui: &mut egui::Ui, fine: bool) -> bool {
        let d = DevelopSettings::default();
        let w = self.develop.working_mut();
        let mut edited = false;
        let (exposure_changed, exposure_resp) = slider_with_response(
            ui,
            "Exposure",
            &mut w.exposure,
            Adjustment::Exposure.range(),
            d.exposure,
            fine,
        );
        edited |= exposure_changed;
        if w.process_version == rpe_core::ProcessVersion::V2 {
            edited |= tone::controls(ui, w);
        }
        edited |= slider(
            ui,
            "Contrast",
            &mut w.contrast,
            Adjustment::Contrast.range(),
            d.contrast,
            fine,
        );
        edited |= slider(
            ui,
            "Highlights",
            &mut w.highlights,
            Adjustment::Highlights.range(),
            d.highlights,
            fine,
        );
        edited |= slider(
            ui,
            "Shadows",
            &mut w.shadows,
            Adjustment::Shadows.range(),
            d.shadows,
            fine,
        );
        let (whites_changed, whites_resp) = slider_with_response(
            ui,
            "Whites",
            &mut w.whites,
            Adjustment::Whites.range(),
            d.whites,
            fine,
        );
        edited |= whites_changed;
        let (blacks_changed, blacks_resp) = slider_with_response(
            ui,
            "Blacks",
            &mut w.blacks,
            Adjustment::Blacks.range(),
            d.blacks,
            fine,
        );
        edited |= blacks_changed;

        // Alt-drag Whites/Blacks/Exposure previews the clipping overlay
        // (Lightroom-style): Whites -> highlight only, Blacks -> shadow only,
        // Exposure -> both (it can push either end). Transient, recomputed
        // every frame this panel runs - stored in `ClipOverlayState`'s alt inputs
        // (not resolved into final visibility here) because this panel is
        // skipped entirely in Develop fullscreen mode (no sidebar), while the
        // hold hotkey and sticky toggle must still work there; the final
        // `ClipOverlayState::resolve` call happens unconditionally in
        // `develop_view` instead, reading these as inputs.
        let clip_gesture = ui.input(|i| {
            self.settings_flow
                .keymap
                .gesture_active(MouseGesture::ClippingPreview, i.modifiers)
        });
        let exposure_dragging = clip_gesture && exposure_resp.is_pointer_button_down_on();
        self.preview_state.clip_mut().set_alt(
            (clip_gesture && whites_resp.is_pointer_button_down_on()) || exposure_dragging,
            (clip_gesture && blacks_resp.is_pointer_button_down_on()) || exposure_dragging,
        );
        if !crate::v2::enabled(ui.ctx()) {
            ui.separator();
        }
        edited
    }
    pub(crate) fn color_controls(&mut self, ui: &mut egui::Ui, fine: bool) -> bool {
        let w = self.develop.working_mut();
        let d = DevelopSettings::default();
        let mut edited = false;
        // Vibrance/Saturation span −100..+100 — −100 fully desaturates (the
        // standard Lightroom/Capture One convention), not a 0 floor.
        edited |= crate::ui_process::photo_vibrance(ui, w);
        edited |= slider(
            ui,
            "Vibrance",
            &mut w.vibrance,
            Adjustment::Vibrance.range(),
            d.vibrance,
            fine,
        );
        edited |= slider(
            ui,
            "Saturation",
            &mut w.saturation,
            Adjustment::Saturation.range(),
            d.saturation,
            fine,
        );
        edited |= crate::ui_process::adaptive_dehaze(ui, w);
        edited |= slider(
            ui,
            "Dehaze",
            &mut w.dehaze,
            Adjustment::Dehaze.range(),
            d.dehaze,
            fine,
        );

        edited
    }
}
