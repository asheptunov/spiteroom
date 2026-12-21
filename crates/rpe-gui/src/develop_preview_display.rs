//! Select accepted preview pixels and position their native refinements.
use super::*;

/// The as-shot neutral belongs to the source. Keep it with the accepted
/// whole view through edits and pans.
pub(crate) fn short_gains_for(
    preview: &LivePreview,
    id: AssetId,
    version: DevelopVersionId,
    path: &Path,
    profile: rpe_core::Profile,
) -> Option<[f32; 3]> {
    let (bound, gains) = preview.native.short_white?;
    (profile == bound && shows_source(preview, id, version, path)).then_some(gains)
}

pub(crate) fn owns_texture(preview: &LivePreview, texture: egui::TextureId) -> bool {
    preview.texture.as_ref().is_some_and(|t| t.id() == texture)
}

/// The Before lane also serves per-mask previews. Its last texture may
/// belong to a different crop, orientation or omitted mask on this photo.
/// Keep displaying After until the new recipe delivers at least a proxy.
pub(crate) fn comparison_texture(preview: &LivePreview) -> Option<&TextureHandle> {
    (preview.native.rendered_generation == Some(preview.generation))
        .then_some(preview.texture.as_ref())
        .flatten()
}

/// While a photo render is in flight the visible texture can still be the
/// sharpening mask, even after the user has released the slider.
pub(crate) fn showing_sharpening_mask(preview: &LivePreview) -> bool {
    preview.native.sharpening_mask
}

/// Map both the picker and the painter through the exact same image rect.
/// Verify the base texture too, so an embedded JPEG cannot inherit a patch.
pub(crate) fn patch_for(
    preview: &LivePreview,
    base: egui::TextureId,
    photo: egui::Rect,
) -> Option<(&Patch, egui::Rect)> {
    if !owns_texture(preview, base) || preview.shown.is_none() {
        return None;
    }
    let patch = preview.native.patch.as_ref()?;
    let scale = photo.size() / preview.native.geometry?.0;
    let (x, y, w, h) = patch.window;
    Some((
        patch,
        egui::Rect::from_min_size(
            photo.min + scale * egui::vec2(x as f32, y as f32),
            scale * egui::vec2(w as f32, h as f32),
        ),
    ))
}

pub(crate) fn paint(
    ui: &egui::Ui,
    preview: &LivePreview,
    base: egui::TextureId,
    photo: egui::Rect,
) -> Option<CoveragePatch> {
    let (patch, rect) = patch_for(preview, base, photo)?;
    egui::Image::new(&patch.texture).paint_at(ui, rect);
    let (index, texture) = patch.coverage.as_ref()?;
    Some(CoveragePatch {
        index: *index,
        texture: texture.clone(),
        rect,
    })
}

/// Only a patch actually painted over this photo may refine its tint.
pub(crate) struct CoveragePatch {
    pub(crate) index: usize,
    texture: TextureHandle,
    rect: egui::Rect,
}

impl CoveragePatch {
    pub(crate) fn paint(
        &self,
        ui: &mut egui::Ui,
        base: &egui::Image<'_>,
        photo: egui::Rect,
        tint: egui::Color32,
    ) {
        let clip = ui.clip_rect().intersect(photo);
        let inner = clip.intersect(self.rect);
        if !inner.is_positive() {
            base.paint_at(ui, photo);
            return;
        }
        // Paint each pixel once. Repainting the photo here would also
        // apply the guide opacity to the underlying image.
        for rect in outside(clip, inner) {
            if rect.is_positive() {
                ui.scope(|ui| {
                    ui.set_clip_rect(rect);
                    base.paint_at(ui, photo);
                });
            }
        }
        egui::Image::new(&self.texture)
            .tint(tint)
            .paint_at(ui, self.rect);
    }
}

fn outside(area: egui::Rect, cut: egui::Rect) -> [egui::Rect; 4] {
    let rect = |l, t, r, b| egui::Rect::from_min_max(egui::pos2(l, t), egui::pos2(r, b));
    [
        rect(area.left(), area.top(), area.right(), cut.top()),
        rect(area.left(), cut.bottom(), area.right(), area.bottom()),
        rect(area.left(), cut.top(), cut.left(), cut.bottom()),
        rect(cut.right(), cut.top(), area.right(), cut.bottom()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{emath::GuiRounding, pos2, Rect};

    #[test]
    fn fractional_scaling_leaves_no_uncovered_or_twice_tinted_pixels() {
        let area = Rect::from_min_max(pos2(11.4, 23.4), pos2(638.8, 483.9));
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for offset in [-160.5, 0., 280.5, 436.1] {
                let patch = Rect::from_min_max(pos2(offset, 86.7), pos2(offset + 290.75, 347.25));
                let inner = area.intersect(patch);
                let mut regions = outside(area, inner).to_vec();
                regions.push(inner);
                let pixels = |r: Rect| r.round_to_pixels(scale);
                let regions = regions.into_iter().map(pixels).collect::<Vec<_>>();
                let mut sum = 0.;
                for (i, r) in regions.iter().enumerate() {
                    assert!(pixels(area).contains_rect(*r));
                    assert!(regions[..i].iter().all(|s| !r.intersect(*s).is_positive()));
                    sum += r.area();
                }
                assert!((sum - pixels(area).area()).abs() * scale * scale < 0.5);
            }
        }
    }
}
