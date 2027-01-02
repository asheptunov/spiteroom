//! Short-lived preview intent belongs to the current mask session. No change
//! to the document, undo stack or selected layer is needed for a hover or peek.
use super::*;
use egui::{Color32, Context, Rect, TextureHandle, Ui};

#[derive(Default)]
pub(crate) struct MaskReview {
    pub(crate) hover: Option<usize>,
    pub(crate) rename_child: Option<usize>,
    pub(crate) pass: u64,
    pub(crate) rename: Option<(usize, String)>,
    pub(crate) rotation: Option<f32>,
    pub(crate) linear_grab_offset: Option<egui::Vec2>,
    pub(crate) radial_rotation: Option<RadialRotation>,
    radial_guide: Option<RadialGuide>,
    proxy: Option<(usize, TextureHandle)>,
    thumbnails: std::collections::HashMap<(usize, Option<usize>), TextureHandle>,
}
struct RadialGuide {
    component: (usize, usize),
    geometry: MaskGeometry,
    tip: [f32; 2],
}

impl MaskReview {
    pub(crate) fn radial_tip(
        &self,
        component: (usize, usize),
        geometry: &MaskGeometry,
    ) -> Option<[f32; 2]> {
        let guide = self.radial_guide.as_ref()?;
        (guide.component == component && &guide.geometry == geometry).then_some(guide.tip)
    }

    pub(crate) fn remember_radial_tip(
        &mut self,
        component: (usize, usize),
        geometry: MaskGeometry,
        tip: [f32; 2],
    ) {
        self.radial_guide = Some(RadialGuide {
            component,
            geometry,
            tip,
        });
    }

    pub(crate) fn invalidate(&mut self) {
        self.rename = None;
        self.proxy = None;
        self.thumbnails.clear();
    }
}

pub(crate) fn prepare(app: &mut RpeApp, ctx: &Context) {
    if !ctx.input(|i| i.pointer.primary_down())
        || ctx
            .data(|d| d.get_temp::<u64>(egui::Id::new("mask eye frame")))
            .is_none_or(|pass| pass + 1 < ctx.cumulative_pass_nr())
    {
        app.preview_state.mask_peek = None;
    }
    let Some(edit) = app.mask_edit_mut() else {
        return;
    };
    let review = &mut edit.review;
    if review.pass + 1 < ctx.cumulative_pass_nr() {
        review.hover = None;
    }
}

pub(crate) fn display_index(edit: &MaskEdit) -> Option<usize> {
    if edit.show_overlay {
        edit.review.hover.or(edit.active)
    } else {
        None
    }
}

/// Cache a small geometry preview while the existing worker computes full
/// pixel-aware coverage. Range and Auto Mask gates need the worker's pixels.
fn coverage(
    mask: &Mask,
    size: egui::Vec2,
    edit: &DevelopSettings,
    limit: f32,
) -> RenderedMaskCoverage {
    let scale = limit / size.max_elem().max(1.);
    let width = (size.x * scale).round().max(1.) as usize;
    let height = (size.y * scale).round().max(1.) as usize;
    let (w, h) = oriented_from_view(size, edit.crop.unwrap_or_default());
    let mut coverage = rpe_core::coverage_for_edit(
        mask,
        width,
        height,
        (w.round() as usize, h.round() as usize),
        edit,
    );
    for value in &mut coverage {
        *value *= mask.opacity;
    }
    RenderedMaskCoverage {
        width,
        height,
        coverage,
    }
}

pub(crate) fn paint_placement_coverage(app: &RpeApp, ui: &Ui, image: Rect, geometry: MaskGeometry) {
    let mask = Mask::from_geometry(geometry);
    let proxy = coverage(&mask, image.size(), app.develop.working(), 192.);
    let tex = crate::textures::overlay(ui.ctx(), "mask-placement", mask_overlay_image(&proxy));
    egui::Image::new(SizedTexture::new(tex.id(), image.size()))
        .tint(crate::v2::lenses::coverage_tint(ui.ctx()))
        .paint_at(ui, image);
}

pub(crate) fn paint_proxy(app: &mut RpeApp, ui: &mut Ui, idx: usize, image: Rect) {
    let Some(edit) = app.mask_edit() else { return };
    let Some(mask) = app.develop.working().masks.get(idx) else {
        return;
    };
    let approximate = mask.coverage_needs_pixels();
    let tex = match &edit.review.proxy {
        Some((i, t)) if *i == idx => t.clone(),
        _ => {
            let working = app.develop.working();
            let proxy = coverage(mask, image.size(), working, 192.);
            let tex =
                crate::textures::overlay(ui.ctx(), "mask-gesture", mask_overlay_image(&proxy));
            if let Some(edit) = app.mask_edit_mut() {
                edit.review.proxy = Some((idx, tex.clone()));
            }
            tex
        }
    };
    egui::Image::new(SizedTexture::new(tex.id(), image.size()))
        .tint(crate::v2::lenses::coverage_tint(ui.ctx()))
        .paint_at(ui, image);
    if approximate {
        let visible = image.intersect(ui.clip_rect()).shrink(6.);
        if !visible.is_positive() {
            return;
        }
        let size = egui::vec2(156., 20.).min(visible.size());
        let badge =
            Rect::from_center_size(visible.center_bottom() - egui::vec2(0., size.y * 0.5), size);
        ui.painter()
            .rect_filled(badge, 4., ui.visuals().extreme_bg_color);
        let mut label_ui = ui.new_child(egui::UiBuilder::new().max_rect(badge));
        label_ui.set_clip_rect(badge);
        label_ui.put(
            badge,
            egui::Label::new(egui::RichText::new("Approximate mask coverage").small())
                .selectable(false)
                .truncate()
                .halign(egui::Align::Center),
        );
    }
}

pub(super) fn thumbnail(app: &mut RpeApp, ui: &Ui, idx: usize, rect: Rect) {
    thumbnail_for(app, ui, idx, None, rect)
}

pub(super) fn thumbnail_for(
    app: &mut RpeApp,
    ui: &Ui,
    idx: usize,
    component: Option<usize>,
    rect: Rect,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let key = ui.id().with(("inactive mask", idx, component));
    let generation = key.with((
        app.develop.working_id,
        app.develop.working_version,
        app.preview_state.preview().shown_generation(),
    ));
    let cached = match app.mask_edit() {
        Some(edit) => edit.review.thumbnails.get(&(idx, component)).cloned(),
        None => ui.ctx().data(|d| {
            d.get_temp::<(egui::Id, TextureHandle)>(key)
                .and_then(|(id, tex)| (id == generation).then_some(tex))
        }),
    };
    let tex = match cached {
        Some(t) => t,
        None => {
            let working = app.develop.working();
            let size = crate::ui_preview::photo_rect(ui.ctx()).map_or(rect.size(), |r| r.size());
            let mask = &working.masks[idx];
            let solo = component.map(|c| {
                let mut solo = Mask::from_geometry(empty_brush_geometry());
                solo.components[0] = mask.components[c].clone();
                solo
            });
            let image = coverage(solo.as_ref().unwrap_or(mask), size, working, 68.);
            let pixels = image
                .coverage
                .into_iter()
                .map(|v| Color32::from_gray((v * 255.) as u8))
                .collect();
            let tex = crate::textures::overlay(
                ui.ctx(),
                "mask-thumbnail",
                egui::ColorImage::new([image.width, image.height], pixels),
            );
            if let Some(edit) = app.mask_edit_mut() {
                let cache = &mut edit.review.thumbnails;
                cache.insert((idx, component), tex.clone());
            } else {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(key, (generation, tex.clone())));
            }
            tex
        }
    };
    let size = tex.size_vec2();
    let fit = Rect::from_center_size(
        rect.center(),
        size * (rect.width() / size.x).min(rect.height() / size.y),
    );
    egui::Image::new(SizedTexture::new(tex.id(), fit.size()))
        .corner_radius(3)
        .paint_at(ui, fit);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_proxy_tracks_the_edit_version() {
        use rpe_core::{ProcessVersion, V2Minor};
        let mut mask = Mask::from_geometry(MaskGeometry::Linear {
            start: [0., 0.5],
            end: [1., 0.5],
        });
        mask.opacity = 0.5;
        let mut edit = DevelopSettings {
            process_version: ProcessVersion::V2,
            v2_minor: V2Minor::V2_1,
            ..Default::default()
        };
        // First pixel center lies one quarter of the way across the gradient.
        let sample =
            |edit: &DevelopSettings| coverage(&mask, egui::vec2(2., 2.), edit, 2.).coverage[0];
        assert_eq!(sample(&edit), 0.125);
        edit.v2_minor = V2Minor::V2_2;
        assert_eq!(sample(&edit), 0.078125);
    }

    #[test]
    fn unfinished_brush_keeps_previous_paint_while_extending() {
        let (mut app, _) = crate::smoke_helpers::app_in_develop();
        app.enter_mask_mode();
        let rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500., 500.));
        app.brush_begin(rect, rect.center());
        let sample = |app: &RpeApp| {
            coverage(
                &app.develop.working().masks[0],
                rect.size(),
                app.develop.working(),
                192.,
            )
        };
        let first = sample(&app);
        let start = 96 * 192 + 96;
        assert!(first.coverage[start] > 0.);
        app.brush_extend(rect, rect.center() + egui::vec2(125., 0.));
        let extended = sample(&app);
        assert!(extended.coverage[start] > 0.);
        assert!(extended.coverage[start + 48] > 0.);
    }

    #[test]
    fn only_pixel_dependent_proxy_announces_approximate_coverage() {
        use egui_kittest::{kittest::Queryable, Harness};
        for auto_mask in [false, true] {
            let (mut app, _) = crate::smoke_helpers::app_in_develop();
            app.enter_mask_mode();
            app.add_geometry_mask(default_radial_geometry());
            app.add_component(empty_brush_geometry(), CombineOp::Add);
            app.mask_edit_mut().unwrap().brush.auto_mask = auto_mask;
            let image = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 220.));
            app.brush_begin(image, image.center());
            let mut h = Harness::new_ui_state(move |ui, app| paint_proxy(app, ui, 0, image), app);
            h.run();
            assert_eq!(
                h.query_by_label("Approximate mask coverage").is_some(),
                auto_mask,
            );
        }
    }
}
