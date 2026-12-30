//! The editor keeps rendering B through the working preview, and A through
//! its existing independent Before lane. Neither side changes the document.
use super::*;

pub(crate) struct Reference {
    pub(crate) id: DevelopVersionId,
    pub(crate) settings: DevelopSettings,
    pub(crate) labels: [String; 2],
}

impl Reference {
    pub(crate) fn original(id: DevelopVersionId, working: &DevelopSettings) -> Self {
        Self::version(
            id,
            before_compare_settings(working),
            ["Before".into(), "After".into()],
            working,
            Split,
        )
    }

    pub(crate) fn version(
        id: DevelopVersionId,
        mut settings: DevelopSettings,
        mut labels: [String; 2],
        working: &DevelopSettings,
        shell: ComparisonShell,
    ) -> Self {
        super::align(&mut settings, &mut labels[0], working, shell);
        Self {
            id,
            settings,
            labels,
        }
    }
}

pub(crate) fn align(
    settings: &mut DevelopSettings,
    label: &mut String,
    working: &DevelopSettings,
    shell: ComparisonShell,
) {
    if shell != Split
        && (settings.crop != working.crop || settings.orientation != working.orientation)
    {
        settings.crop = working.crop;
        settings.orientation = working.orientation;
        label.push_str(" · Current crop and rotation");
    }
}

pub(crate) fn editor(
    app: &mut RpeApp,
    ui: &mut Ui,
    id: AssetId,
    version: DevelopVersionId,
    reference: Reference,
) {
    let Some(asset) = app.asset(id) else {
        return;
    };
    let path = asset.path.clone();
    let mut compare = app.comparison();
    let sides = [0, 1].map(|index| {
        let (preview, version, settings) = if index == 0 {
            (
                app.preview_state.before_preview(),
                reference.id,
                &reference.settings,
            )
        } else {
            (app.preview_state.preview(), version, app.develop.working())
        };
        let texture = native::comparison_texture(preview).cloned();
        let full = preview
            .full_size_for(id, version, &path)
            .filter(|_| texture.is_some())
            .unwrap_or_else(|| {
                let (w, h) = rpe_core::crop::oriented_size(&asset.metadata, settings.orientation);
                let bounds = egui::vec2(w as f32, h as f32);
                settings
                    .crop
                    .map_or(bounds, |crop| bounds * egui::vec2(crop.width, crop.height))
            });
        Side {
            label: reference.labels[index].clone(),
            texture,
            full,
            error: preview.error().map(str::to_owned),
        }
    });
    let view = canvas::show(
        ui,
        &sides,
        &mut compare,
        app.preview_state.zoom_mut(),
        &app.settings_flow.keymap,
        canvas::Interaction::Editor,
        app.settings_flow.settings.scroll_reverse.moving,
    );
    *app.preview_state.before_after_mut() = compare;
    if let Some((rect, clip)) = view.edited {
        if app.preview_state.clip().any_visible()
            && !native::showing_sharpening_mask(app.preview_state.preview())
        {
            let generation = app.preview_state.preview().shown_generation();
            let (pixels, overlay) = app.preview_state.clip_split(id, version, &path);
            if let Some((w, h, rgba)) = pixels {
                ui.scope(|ui| {
                    ui.set_clip_rect(clip.intersect(ui.clip_rect()));
                    let ctx = ui.ctx().clone();
                    overlay.draw(
                        ui,
                        &ctx,
                        rect,
                        w,
                        h,
                        rgba,
                        generation,
                        app.settings_flow.settings.clip_overlay_flash,
                    );
                });
            }
        }
    }
}
