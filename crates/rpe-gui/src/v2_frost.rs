//! A small optical backdrop, sampled once per displayed preview. Never read GPU pixels back.
use super::*;
use egui::{Color32, Shape, TextureHandle, TextureId};
#[derive(Clone)]
struct Frost {
    key: (TextureId, u64, Rect, Rect),
    texture: TextureHandle,
}
fn id() -> Id {
    Id::new("frosted photo")
}
pub(crate) fn option(ui: &mut Ui) {
    let mut on = enabled(ui.ctx());
    if ui.checkbox(&mut on, "Blur behind glass").changed() {
        ui.data_mut(|d| d.insert_temp(id().with("enabled"), on));
    }
}
fn enabled(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(id().with("enabled")).unwrap_or(true))
}
pub(crate) fn prepare(app: &crate::RpeApp, ctx: &Context, photo: bool) {
    if !photo {
        gallery(app, ctx);
        return;
    }
    ctx.data_mut(|d| d.remove::<Tiles>(id()));
    let ready = enabled(ctx)
        && app.crop_edit().is_none()
        && app.comparison().display() == crate::DisplayImage::After
        && app.comparison().shell == crate::ComparisonShell::Single;
    let preview = app.preview_state.preview();
    let Some(asset) = app
        .session
        .active_id()
        .filter(|_| ready)
        .and_then(|a| app.asset(a))
    else {
        ctx.data_mut(|d| d.remove::<Frost>(id()));
        return;
    };
    let version = app.develop.working_version.unwrap_or(-1);
    let Some((tex, image)) = preview
        .texture_for(asset.id, version, &asset.path)
        .zip(crate::ui_preview::photo_rect(ctx))
    else {
        ctx.data_mut(|d| d.remove::<Frost>(id()));
        return;
    };
    let screen = ctx.content_rect();
    let key = (tex.id(), preview.shown_generation(), image, screen);
    if ctx.data(|d| d.get_temp::<Frost>(id()).is_some_and(|f| f.key == key)) {
        return;
    }
    if let Some((w, h, pixels)) = preview.rgba_for(asset.id, version, &asset.path) {
        let map = sample(screen, image, w, h, pixels);
        let texture = ctx.load_texture("Frost", map, egui::TextureOptions::LINEAR);
        ctx.data_mut(|d| d.insert_temp(id(), Frost { key, texture }));
    }
}

fn sample(screen: Rect, image: Rect, w: usize, h: usize, pixels: &[u8]) -> egui::ColorImage {
    let (nx, ny) = (96, 64);
    let mut map = egui::ColorImage::filled([nx, ny], Color32::from_rgb(33, 33, 35));
    if w == 0 || h == 0 || pixels.len() < w * h * 4 {
        return map;
    }
    let uv = egui::emath::RectTransform::from_to(
        Rect::from_min_size(Pos2::ZERO, vec2(nx as f32, ny as f32)),
        screen,
    );
    let texel = egui::emath::RectTransform::from_to(
        image,
        Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32)),
    );
    for y in 0..ny {
        for x in 0..nx {
            let p = uv * pos2(x as f32 + 0.5, y as f32 + 0.5);
            let mut sum = [0u16; 3];
            for offset in [vec2(-4., -4.), vec2(-4., 4.), vec2(4., -4.), vec2(4., 4.)] {
                let q = p + offset;
                let value = if image.contains(q) {
                    let at = texel * q;
                    let i = ((at.y as usize).min(h - 1) * w + (at.x as usize).min(w - 1)) * 4;
                    &pixels[i..i + 3]
                } else {
                    &[33, 33, 35][..]
                };
                for i in 0..3 {
                    sum[i] += u16::from(value[i]);
                }
            }
            map[(x, y)] =
                Color32::from_rgb((sum[0] / 4) as u8, (sum[1] / 4) as u8, (sum[2] / 4) as u8);
        }
    }
    map
}

pub(super) fn backdrop(ctx: &Context, rect: Rect, radius: u8, alpha: f32) -> Option<Shape> {
    let frost = ctx.data(|d| d.get_temp::<Frost>(id()))?;
    if !rect.intersects(frost.key.2) {
        return None;
    }
    let uv = egui::emath::RectTransform::from_to(
        frost.key.3,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
    );
    Some(
        egui::epaint::RectShape::filled(rect, radius, Color32::WHITE.gamma_multiply(alpha))
            .with_texture(
                frost.texture.id(),
                Rect::from_min_max(uv * rect.min, uv * rect.max),
            )
            .into(),
    )
}

// Store only 8×8 samples per resident thumbnail. The gallery backdrop is
// independent of catalog size and never touches a photo on disk.
pub(crate) type Tile = [Color32; 64];
pub(crate) fn tiny(w: usize, h: usize, rgba: &[u8]) -> Tile {
    std::array::from_fn(|n| {
        let x = (2 * (n % 8) + 1) * w / 16;
        let y = (2 * (n / 8) + 1) * h / 16;
        let i = (x + y * w) * 4;
        match rgba.get(i..i + 3) {
            Some(rgb) => Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
            None => Color32::TRANSPARENT,
        }
    })
}

#[derive(Default, Clone)]
struct Tiles(Vec<(TextureId, Rect)>);

pub(crate) fn tile(ui: &Ui, tex: TextureId, rect: Rect) {
    if rect.intersects(ui.clip_rect()) {
        ui.data_mut(|d| d.get_temp_mut_or_default::<Tiles>(id()).0.push((tex, rect)));
    }
}

pub(crate) fn outgoing(ctx: &Context) -> Vec<(TextureId, Rect)> {
    ctx.data_mut(|d| d.remove_temp::<Tiles>(id().with("visible")))
        .unwrap_or_default()
        .0
}

fn gallery(app: &crate::RpeApp, ctx: &Context) {
    let entries = ctx
        .data_mut(|d| d.remove_temp::<Tiles>(id()))
        .unwrap_or_default()
        .0;
    ctx.data_mut(|d| d.insert_temp(id().with("visible"), Tiles(entries.clone())));
    if entries.is_empty() || !enabled(ctx) {
        ctx.data_mut(|d| d.remove::<Frost>(id()));
        return;
    }
    let screen = ctx.content_rect();
    let signature = Id::new(
        entries
            .iter()
            .map(|(tex, r)| {
                (
                    *tex,
                    r.min.x.to_bits(),
                    r.min.y.to_bits(),
                    r.width().to_bits(),
                    r.height().to_bits(),
                )
            })
            .collect::<Vec<_>>(),
    );
    let key = (entries[0].0, signature.value(), screen, screen);
    if ctx.data(|d| d.get_temp::<Frost>(id()).is_some_and(|f| f.key == key)) {
        return;
    }
    let mut map = egui::ColorImage::filled([96, 64], Color32::from_rgb(33, 33, 35));
    let uv = egui::emath::RectTransform::from_to(
        screen,
        Rect::from_min_size(Pos2::ZERO, vec2(96., 64.)),
    );
    for (tex, rect) in entries {
        let Some(tile) = app.thumbs.samples.get(&tex) else {
            continue;
        };
        let r = uv.transform_rect(rect);
        for y in r.top().round() as usize..(r.bottom().round() as usize).min(64) {
            for x in r.left().round() as usize..(r.right().round() as usize).min(96) {
                let f = (pos2(x as f32 + 0.5, y as f32 + 0.5) - r.min) / r.size() * 8.;
                map[(x, y)] = tile[(f.y as usize).min(7) * 8 + (f.x as usize).min(7)];
            }
        }
    }
    let texture = ctx.load_texture("Gallery frost", map, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id(), Frost { key, texture }));
}

pub(crate) fn surface(ui: &Ui, rect: Rect, radius: u8) {
    if let Some(bg) = backdrop(ui.ctx(), rect, radius, 1.) {
        ui.painter().add(bg);
        ui.painter().rect_filled(
            rect,
            radius,
            Color32::from_rgba_unmultiplied(36, 36, 39, 218),
        );
    }
}

#[test]
fn backdrop_is_bounded_and_preserves_matte() {
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1440., 960.));
    let map = sample(screen, screen.shrink(120.), 1, 1, &[225, 130, 2, 255]);
    assert_eq!(map.size, [96, 64]);
    assert_eq!(map[(0, 0)], Color32::from_rgb(33, 33, 35));
    assert_eq!(map[(48, 32)], Color32::from_rgb(225, 130, 2));
}
