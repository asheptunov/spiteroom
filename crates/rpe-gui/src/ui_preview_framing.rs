//! A gallery crop keeps one full frame alive while the renderer switches between
//! the cropped and uncropped recipes. No CPU pixel copies or synchronous renders.
use super::*;
use egui::{Context, Id, Rect, TextureHandle, Ui, Vec2};

#[derive(Clone)]
struct Frame {
    asset: Id,
    tex: TextureHandle,
    img: Rect,
    crop: Crop,
    offset: Vec2,
    entering: Option<f64>,
    leaving: Option<f64>,
}

fn key() -> Id {
    Id::new("gallery framing")
}

pub(crate) fn move_image(ctx: &Context, before: Crop, after: Crop) {
    let delta = egui::vec2(before.x - after.x, before.y - after.y);
    ctx.data_mut(|d| {
        if let Some(mut f) = d.get_temp::<Frame>(key()) {
            f.offset += delta;
            d.insert_temp(key(), f);
        }
    });
}

fn map_rect(full: Rect, source: Rect, target: Rect) -> Rect {
    let scale = target.size() / source.size();
    Rect::from_min_size(
        target.min + (full.min - source.min) * scale,
        full.size() * scale,
    )
}

fn ease(elapsed: f64) -> f32 {
    let t = (elapsed as f32 / 0.40).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn draw(ui: &mut Ui, frame: &Frame, crop: Crop, visible: Rect, margin: f32) {
    let rect = map_rect(frame.img, crop::crop_screen_rect(frame.img, &crop), visible);
    let image = egui::Image::new(SizedTexture::new(frame.tex.id(), rect.size())).rotate(
        crop.angle.to_radians(),
        egui::vec2(crop.x + crop.width / 2., crop.y + crop.height / 2.),
    );
    if margin > 0. {
        image
            .clone()
            .tint(egui::Color32::from_rgba_unmultiplied(
                155,
                155,
                155,
                (255. * margin) as u8,
            ))
            .paint_at(ui, rect);
    }
    ui.scope(|ui| {
        ui.set_clip_rect(visible.intersect(ui.clip_rect()));
        image.paint_at(ui, rect);
    });
}

/// Returns a translated full-frame rect when the crop tool owns the canvas.
/// A completed transition returns None so normal preview painting resumes.
pub(super) fn paint(
    app: &RpeApp,
    ui: &mut Ui,
    inner: Rect,
    rect: Rect,
    tex: &TextureHandle,
) -> Option<Rect> {
    let ctx = ui.ctx().clone();
    let asset = Id::new((app.develop.working_id, app.develop.working_version));
    let old = ctx.data_mut(|d| {
        let old = d.get_temp::<Frame>(key())?;
        if old.asset == asset {
            Some(old)
        } else {
            d.remove::<Frame>(key());
            None
        }
    });
    let now = ctx.input(|i| i.time);
    let mut frame;
    if let Some(edit) = app.crop_edit() {
        let last = ctx.data(|d| d.get_temp::<(Id, egui::TextureId)>(key().with("last")));
        let entering = old.as_ref().is_none_or(|f| f.leaving.is_some()) && edit.entered.is_some();
        if entering && last == Some((asset, tex.id())) && app.preview_state.preview().is_rendering()
        {
            // Showing the cropped texture as a full frame would double-crop it.
            egui::Image::new(SizedTexture::new(tex.id(), rect.size())).paint_at(ui, rect);
            return Some(Rect::NOTHING);
        }
        let offset = old
            .as_ref()
            .filter(|f| f.leaving.is_none() && !edit.crop.is_full_frame())
            .map_or(Vec2::ZERO, |f| f.offset);
        frame = Frame {
            asset,
            tex: tex.clone(),
            img: rect.translate(offset * rect.size()),
            crop: edit.crop,
            offset,
            entering: if entering {
                Some(now)
            } else {
                old.and_then(|f| f.entering)
            },
            leaving: None,
        };
    } else {
        ctx.data_mut(|d| d.insert_temp(key().with("last"), (asset, tex.id())));
        let mut f = old?;
        f.entering = None;
        f.leaving.get_or_insert(now);
        frame = f;
    }
    let mut result = frame.img;
    let mut crop = frame.crop;
    let mut visible = crop::crop_screen_rect(frame.img, &crop);
    let mut margin = 1.;
    if let Some(start) = frame.leaving {
        let t = ease(now - start);
        let target = app.develop.working().crop.unwrap_or_default();
        if t >= 1. && (frame.tex.id() != tex.id() || !app.preview_state.preview().is_rendering()) {
            ctx.data_mut(|d| d.remove::<Frame>(key()));
            return None;
        }
        if t < 1. {
            ctx.request_repaint();
        }
        crop.angle = egui::lerp(crop.angle..=target.angle, t);
        let end = crop::crop_screen_rect(frame.img, &target);
        let goal = if frame.tex.id() != tex.id() {
            rect
        } else {
            zoom::fit_rect(inner, end.size())
        };
        visible = lerp_rect(visible, goal, t);
        crop.x = egui::lerp(crop.x..=target.x, t);
        crop.y = egui::lerp(crop.y..=target.y, t);
        crop.width = egui::lerp(crop.width..=target.width, t);
        crop.height = egui::lerp(crop.height..=target.height, t);
        margin = 1. - t;
        result = Rect::NOTHING;
    } else if let Some(start) = frame.entering {
        let t = ease(now - start);
        if t < 1. {
            visible = lerp_rect(zoom::fit_rect(inner, visible.size()), visible, t);
            result = Rect::NOTHING;
            margin = t;
            ctx.request_repaint();
        } else {
            frame.entering = None;
        }
    }
    draw(ui, &frame, crop, visible, margin);
    ctx.data_mut(|d| d.insert_temp(key(), frame));
    Some(result)
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::from_min_max(a.min.lerp(b.min, t), a.max.lerp(b.max, t))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_area_settles_at_gallery_center() {
        let full = Rect::from_min_size(egui::pos2(42., 19.), egui::vec2(700., 500.));
        let crop = Crop {
            x: 0.4,
            y: 0.2,
            width: 0.5,
            height: 0.5,
            angle: 7.,
        };
        let source = crop::crop_screen_rect(full, &crop);
        let mapped = map_rect(full, source, full);
        let final_rect = crop::crop_screen_rect(mapped, &crop);
        assert!(
            final_rect.min.distance(full.min) < 0.001 && final_rect.max.distance(full.max) < 0.001
        );
        assert_eq!((ease(0.), ease(0.2), ease(0.4)), (0., 0.5, 1.));
    }
}
