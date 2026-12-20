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
    entering: Option<(f64, Rect)>,
    leaving: Option<f64>,
}

pub(super) fn motion_offset(ctx: &Context, inner: Rect, enabled: bool) -> Vec2 {
    if enabled && v2::motion(ctx) {
        let amount = v2::lenses::options(ctx).image_motion as f32 * 0.12;
        let delta = ctx
            .pointer_hover_pos()
            .map_or(egui::Vec2::ZERO, |p| (p - inner.center()) / inner.size());
        let animate = |key, v| ctx.animate_value_with_time(egui::Id::new(key), v, 0.16);
        egui::vec2(
            animate("depth x", delta.x * amount),
            animate("depth y", delta.y * amount),
        )
    } else {
        egui::Vec2::ZERO
    }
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
    let t = (elapsed as f32 / 0.23).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Keep the entire selected rectangle visible, even for a rotated image.
/// The additional dimmed region shrinks in from the outer edges.
fn wipe(visible: Rect, surface: Rect, fraction: f32) -> Rect {
    lerp_rect(visible, surface.union(visible), fraction)
}

pub(super) fn shadow(ui: &Ui, rect: Rect) {
    if !rect.is_positive() || rect.contains_rect(ui.clip_rect()) {
        return;
    }
    let dark = !crate::v2::light(ui.ctx());
    for (y, blur, alpha) in [
        (2, 6, if dark { 48 } else { 32 }),
        (6, 22, if dark { 76 } else { 43 }),
    ] {
        let shadow = egui::epaint::Shadow {
            offset: [0, y],
            blur,
            spread: 0,
            color: egui::Color32::from_black_alpha(alpha),
        };
        ui.painter().add(shadow.as_shape(rect, 0));
    }
}

// Render a one-device-pixel coverage ramp around the rotated print and
// progressively wider rings for its contact shadow. Keep sampling inside UV.
fn edge(ui: &Ui, rect: Rect, angle: f32, pivot: egui::Pos2, texture: Option<egui::TextureId>) {
    use egui::{epaint::Vertex, Color32, Mesh};
    let mut mesh = Mesh::default();
    let px = 1. / ui.ctx().pixels_per_point();
    let steps: &[(f32, u8)] = if let Some(tex) = texture {
        mesh.texture_id = tex;
        &[(0., 155), (px, 0)]
    } else {
        &[(0., 82), (3., 58), (9., 22), (18., 0)]
    };
    let rot = egui::emath::Rot2::from_angle(angle);
    for (i, &(dist, alpha)) in steps.iter().enumerate() {
        let r = rect.expand(dist);
        let corners = [
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
        ];
        for (j, p) in corners.iter().enumerate() {
            let mut pos = pivot + rot * (*p - pivot);
            let (uv, color) = if texture.is_some() {
                (
                    egui::pos2(
                        if j == 0 || j == 3 { 0. } else { 1. },
                        if j < 2 { 0. } else { 1. },
                    ),
                    if alpha == 0 {
                        Color32::TRANSPARENT
                    } else {
                        Color32::from_gray(alpha)
                    },
                )
            } else {
                pos.y += 3.;
                (egui::epaint::WHITE_UV, Color32::from_black_alpha(alpha))
            };
            mesh.vertices.push(Vertex { pos, uv, color });
            if i > 0 {
                let a = (i * 4 + j) as u32;
                let b = (i * 4 + (j + 1) % 4) as u32;
                mesh.indices
                    .extend_from_slice(&[a - 4, b - 4, a, a, b - 4, b]);
            }
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

fn draw(ui: &mut Ui, frame: &Frame, crop: Crop, visible: Rect, margin: f32) {
    let rect = map_rect(frame.img, crop::crop_screen_rect(frame.img, &crop), visible);
    let image = egui::Image::new(SizedTexture::new(frame.tex.id(), rect.size())).rotate(
        crop.angle.to_radians(),
        egui::vec2(crop.x + crop.width / 2., crop.y + crop.height / 2.),
    );
    if margin >= 1. {
        edge(ui, rect, crop.angle.to_radians(), visible.center(), None);
    } else {
        shadow(ui, visible);
    }
    if margin > 0. {
        ui.scope(|ui| {
            let clip = ui.clip_rect();
            // Wipe the exterior using the screen-space footprint so that the
            // zoom cannot pull the disappearing sides back into view.
            let footprint = if crop.angle == 0. {
                frame.img.intersect(clip)
            } else {
                clip
            };
            ui.set_clip_rect(wipe(visible, footprint, margin).intersect(clip));
            if crop.angle != 0. {
                edge(
                    ui,
                    rect,
                    crop.angle.to_radians(),
                    visible.center(),
                    Some(frame.tex.id()),
                );
            }
            image
                .clone()
                .tint(egui::Color32::from_gray(155))
                .paint_at(ui, rect);
        });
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
    let shown = app
        .preview_state
        .preview()
        .shown_crop_for(tex.id())
        .unwrap_or_default();
    let animate = crate::v2::motion(&ctx);
    if let Some(edit) = app.crop_edit() {
        let last = ctx.data(|d| d.get_temp::<(Id, Rect)>(key().with("last")));
        let entering = animate
            && old.as_ref().is_none_or(|f| f.leaving.is_some())
            && edit.entered.is_some_and(|crop| !crop.is_full_frame());
        if !shown.is_full_frame() {
            // A late refinement of the previous recipe has its own texture
            // identity. Wait for actual uncropped pixels before zooming out.
            shadow(ui, rect);
            egui::Image::new(SizedTexture::new(tex.id(), rect.size())).paint_at(ui, rect);
            ctx.data_mut(|d| d.insert_temp(key().with("last"), (asset, rect)));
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
                let start = last.filter(|(owner, _)| *owner == asset).map_or_else(
                    || zoom::fit_rect(inner, crop::crop_screen_rect(rect, &edit.crop).size()),
                    |(_, r)| r,
                );
                Some((now, start))
            } else {
                old.and_then(|f| f.entering)
            },
            leaving: None,
        };
    } else {
        ctx.data_mut(|d| d.insert_temp(key().with("last"), (asset, rect)));
        if old.is_none()
            && app
                .preview_state
                .preview()
                .shown_crop_for(tex.id())
                .is_none()
        {
            if let Some(crop) = app.develop.working().crop.filter(|c| !c.is_full_frame()) {
                let img = Rect::from_min_size(
                    rect.min,
                    rect.size() / egui::vec2(crop.width, crop.height),
                );
                let fallback = Frame {
                    asset,
                    tex: tex.clone(),
                    img,
                    crop,
                    offset: Vec2::ZERO,
                    entering: None,
                    leaving: None,
                };
                draw(ui, &fallback, crop, rect, 0.);
                return Some(Rect::NOTHING);
            }
        }
        let mut f = old?;
        if f.crop.is_full_frame()
            && app
                .develop
                .working()
                .crop
                .unwrap_or_default()
                .is_full_frame()
        {
            ctx.data_mut(|d| d.remove::<Frame>(key()));
            return None;
        }
        f.entering = None;
        f.leaving.get_or_insert(now);
        frame = f;
    }
    let mut result = frame.img;
    let mut crop = frame.crop;
    let mut visible = crop::crop_screen_rect(frame.img, &crop);
    let mut margin = 1.;
    if let Some(start) = frame.leaving {
        let t = if animate { ease(now - start) } else { 1. };
        let target = app.develop.working().crop.unwrap_or_default();
        if t >= 1. && (shown == target || !app.preview_state.preview().is_rendering()) {
            ctx.data_mut(|d| d.remove::<Frame>(key()));
            return None;
        }
        if t < 1. {
            ctx.request_repaint();
        }
        crop.angle = egui::lerp(crop.angle..=target.angle, t);
        let end = crop::crop_screen_rect(frame.img, &target);
        let goal = if shown == target {
            rect
        } else if app.preview_state.zoom().is_fit() {
            zoom::fit_rect(inner, end.size())
        } else {
            Rect::from_center_size(rect.center(), end.size())
        };
        visible = lerp_rect(visible, goal, t);
        crop.x = egui::lerp(crop.x..=target.x, t);
        crop.y = egui::lerp(crop.y..=target.y, t);
        crop.width = egui::lerp(crop.width..=target.width, t);
        crop.height = egui::lerp(crop.height..=target.height, t);
        margin = 1. - t;
        result = Rect::NOTHING;
    } else if let Some((start, initial)) = frame.entering {
        let t = if animate { ease(now - start) } else { 1. };
        if t < 1. {
            visible = lerp_rect(initial, visible, t);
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

/// A click outside Compare closes the popup. Egui may close it on the
/// press, while the canvas receives the matching release one frame later.
pub(super) fn popup_owns_gesture(ctx: &egui::Context) -> bool {
    let key = egui::Id::new("photo popup gesture");
    let open = egui::Popup::is_any_open(ctx) || ctx.any_popup_open();
    let (pressed, down, released) = ctx.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
        )
    });
    ctx.data_mut(|d| {
        if pressed {
            d.insert_temp(key, open);
        }
        let held = d.get_temp::<bool>(key).unwrap_or(false);
        if !down && !released {
            d.remove::<bool>(key);
        }
        open || held
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wipe_moves_all_four_sides_from_print_to_selection() {
        let print = Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(900., 600.));
        let selection = print.shrink(175.);
        assert_eq!(wipe(selection, print, 1.), print);
        assert_eq!(wipe(selection, print, 0.), selection);
        assert_eq!(wipe(selection, print, 0.5), print.shrink(87.5));
    }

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
        assert_eq!((ease(0.), ease(0.115), ease(0.23)), (0., 0.5, 1.));
    }
}
