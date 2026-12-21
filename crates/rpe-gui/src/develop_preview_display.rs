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
    let (shown_id, shown_version, shown_path) = preview.shown.as_ref()?;
    let (bound, gains) = preview.native.short_white?;
    (*shown_id == id
        && *shown_version == version
        && shown_path == path
        && profile == rpe_core::Profile::Dcp(bound))
    .then_some(gains)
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
) {
    if let Some((patch, rect)) = patch_for(preview, base, photo) {
        egui::Image::new(&patch.texture).paint_at(ui, rect);
    }
}
