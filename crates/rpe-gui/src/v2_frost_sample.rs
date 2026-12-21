//! A bounded sampler for a single image, Wipe or Split.
use super::*;

pub(super) fn sample(
    screen: Rect,
    image: Rect,
    w: usize,
    h: usize,
    pixels: &[u8],
    optics: Optics,
    previous: Option<(usize, usize, &[u8])>,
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
    // The two render lanes can be at different proxy resolutions.
    let before = optics
        .before
        .zip(previous)
        .and_then(|((_, _, rect, edge), (w, h, bytes))| {
            if w == 0 || h == 0 || bytes.len() < w * h * 4 {
                return None;
            }
            let uv = egui::emath::RectTransform::from_to(
                rect,
                Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32)),
            );
            Some(move |p: Pos2| {
                if p.x > edge || !rect.contains(p) {
                    return None;
                }
                let at = uv * p;
                let i = ((at.y as usize).min(h - 1) * w + (at.x as usize).min(w - 1)) * 4;
                Some(&bytes[i..i + 3])
            })
        });
    for y in 0..ny {
        for x in 0..nx {
            let p = uv * pos2(x as f32 + 0.5, y as f32 + 0.5);
            let mut sum = [0u16; 3];
            for offset in [vec2(-4., -4.), vec2(-4., 4.), vec2(4., -4.), vec2(4., 4.)] {
                let point = p + offset;
                let q = inverse.map_or(point, |(crop, rotation)| {
                    crop.center() + rotation * (point - crop.center())
                });
                let value = if let Some(pixel) = before.as_ref().and_then(|f| f(q)) {
                    pixel
                } else if image.contains(q) {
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
