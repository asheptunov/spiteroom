//! A small optical backdrop, sampled once per displayed preview. Never read GPU pixels back.
use super::*;
use egui::{Color32, Shape, TextureHandle, TextureId};
#[derive(Clone)]
struct Frost {
    key: (TextureId, u64, Rect, Rect),
    texture: TextureHandle,
    optics: Optics,
}
#[derive(Clone, Copy, Default, PartialEq)]
struct Optics {
    light: bool,
    crop: Option<(Rect, f32)>,
    guides: Option<(Pos2, Pos2)>,
}

impl Optics {
    fn for_photo(app: &crate::RpeApp, ctx: &Context, image: Rect) -> Self {
        let crop = app
            .crop_edit()
            .map(|e| (crate::crop::crop_screen_rect(image, &e.crop), e.crop.angle));
        let guides = app.active_mask_component().and_then(|(mi, ci)| {
            let crate::MaskGeometry::Linear { start, end } =
                &app.develop.working().masks[mi].components[ci].geometry
            else {
                return None;
            };
            let screen = |p| {
                let [x, y] = app.to_display_uv(p, image.size());
                image.lerp_inside(vec2(x, y))
            };
            (!crate::v2_develop::slider_active(ctx)).then(|| (screen(*start), screen(*end)))
        });
        Self {
            light: crate::v2::light(ctx),
            crop,
            guides,
        }
    }
    fn matte(self) -> Color32 {
        // At this blur radius the fine measuring wires diffuse into the matte.
        match (self.light, self.crop.is_some()) {
            (true, true) => Color32::from_gray(224),
            (true, false) => Color32::from_gray(225),
            (false, true) => Color32::from_rgb(34, 34, 36),
            (false, false) => Color32::from_rgb(33, 33, 35),
        }
    }
}

fn id() -> Id {
    Id::new("frosted photo")
}
pub(crate) fn option(ui: &mut Ui) {
    let mut on = enabled(ui.ctx());
    if crate::v2::toggle(ui, &mut on, "Blur behind glass").changed() {
        set_enabled(ui.ctx(), on);
    }
}
pub(crate) fn set_enabled(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(id().with("enabled"), on));
}
pub(crate) fn enabled(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(id().with("enabled")).unwrap_or(true))
}
pub(crate) fn prepare(app: &crate::RpeApp, ctx: &Context, photo: bool) {
    if !photo {
        gallery(app, ctx);
        return;
    }
    ctx.data_mut(|d| d.remove::<Tiles>(id()));
    let ready = enabled(ctx)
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
    let optics = Optics::for_photo(app, ctx, image);
    if ctx.data(|d| {
        d.get_temp::<Frost>(id())
            .is_some_and(|f| f.key == key && f.optics == optics)
    }) {
        return;
    }
    if let Some((w, h, pixels)) = preview.rgba_for(asset.id, version, &asset.path) {
        let map = sample(screen, image, w, h, pixels, optics);
        let texture = ctx.load_texture("Frost", map, egui::TextureOptions::LINEAR);
        ctx.data_mut(|d| {
            d.insert_temp(
                id(),
                Frost {
                    key,
                    texture,
                    optics,
                },
            )
        });
    }
}

fn sample(
    screen: Rect,
    image: Rect,
    w: usize,
    h: usize,
    pixels: &[u8],
    optics: Optics,
) -> egui::ColorImage {
    let (nx, ny) = (96, 64);
    let matte = optics.matte();
    let mut map = egui::ColorImage::filled([nx, ny], matte);
    let background = matte.to_array();
    let inverse = optics
        .crop
        .map(|(r, angle)| (r, egui::emath::Rot2::from_angle(-angle.to_radians())));
    let guides = optics
        .guides
        .map(|(a, b)| (a.lerp(b, 0.5), (b - a).normalized(), a.distance(b) * 0.5));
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
                let point = p + offset;
                let q = inverse.map_or(point, |(crop, rotation)| {
                    crop.center() + rotation * (point - crop.center())
                });
                let value = if image.contains(q) {
                    let at = texel * q;
                    let i = ((at.y as usize).min(h - 1) * w + (at.x as usize).min(w - 1)) * 4;
                    &pixels[i..i + 3]
                } else {
                    &background[..3]
                };
                for i in 0..3 {
                    let v = u16::from(value[i]);
                    sum[i] += if image.contains(q)
                        && inverse.is_some_and(|(crop, _)| !crop.contains(point))
                    {
                        v * 155 / 255
                    } else {
                        v
                    };
                }
            }
            // Integrate thin guides analytically rather than sampling a
            // one-pixel stroke that would shimmer as a handle moves.
            let glow = guides.map_or(0., |(center, axis, half)| {
                let along = (p - center).dot(axis).abs();
                let distance = along.min((along - half).abs());
                (1. - distance / 22.).max(0.) * if image.contains(p) { 0.025 } else { 0.012 }
            });
            let channel = |v: u16| egui::lerp((v / 4) as f32..=255., glow) as u8;
            map[(x, y)] = Color32::from_rgb(channel(sum[0]), channel(sum[1]), channel(sum[2]));
        }
    }
    map
}

pub(crate) fn backdrop(ctx: &Context, rect: Rect, radius: u8, alpha: f32) -> Option<Shape> {
    if !enabled(ctx) {
        return None;
    }
    let frost = ctx.data(|d| d.get_temp::<Frost>(id()))?;
    if !rect.intersects(frost.key.3) {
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
    let optics = Optics {
        light: crate::v2::light(ctx),
        ..Default::default()
    };
    if ctx.data(|d| {
        d.get_temp::<Frost>(id())
            .is_some_and(|f| f.key == key && f.optics == optics)
    }) {
        return;
    }
    let mut map = egui::ColorImage::filled([96, 64], optics.matte());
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
    ctx.data_mut(|d| {
        d.insert_temp(
            id(),
            Frost {
                key,
                texture,
                optics,
            },
        )
    });
}

#[test]
fn backdrop_is_bounded_and_preserves_matte() {
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1440., 960.));
    let map = sample(
        screen,
        screen.shrink(120.),
        1,
        1,
        &[225, 130, 2, 255],
        Optics::default(),
    );
    assert_eq!(map.size, [96, 64]);
    assert_eq!(map[(0, 0)], Color32::from_rgb(33, 33, 35));
    assert_eq!(map[(48, 32)], Color32::from_rgb(225, 130, 2));
}

#[test]
fn matte_diffuses_guides_and_rotation_preserves_the_image_center() {
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(960., 640.));
    let image = screen.shrink(120.);
    let paint = |optics| sample(screen, image, 1, 1, &[212, 101, 29, 255], optics);
    let guides = paint(Optics {
        guides: Some((pos2(100., 105.), pos2(100., 205.))),
        ..Default::default()
    });
    assert!(guides[(0, 10)].r() > guides[(0, 6)].r());
    let crop = paint(Optics {
        light: true,
        crop: Some((image, 90.)),
        ..Default::default()
    });
    assert_eq!(crop[(48, 32)], Color32::from_rgb(212, 101, 29));
    assert_eq!(crop[(15, 32)], Color32::from_gray(224));
}
