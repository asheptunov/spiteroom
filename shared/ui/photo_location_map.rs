//! A bundled map with a pin. It never uses the network: online tiles would
//! tell a tile server where each photo was taken (#690).
use super::egui::{self, pos2, vec2, Color32, Pos2, Rect, Sense, Shape, Stroke, TextureHandle, Ui};
use rpe_core::metadata::GpsCoord;

/// Drawn by `assets/map/generate.py` from Natural Earth (public domain).
const WORLD: &[u8] = include_bytes!("../../assets/map/world.png");
/// How much of the world shows, in degrees. Enough to recognize the region.
const SPAN: [f32; 2] = [90., 45.];

pub(super) fn show(ui: &mut Ui, at: GpsCoord, label: &str, light: bool) {
    let width = ui.available_width().min(440.);
    let (rect, r) = ui.allocate_exact_size(vec2(width, width * SPAN[1] / SPAN[0]), Sense::hover());
    r.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Image, true, format!("Map: {label}"))
    });
    if !ui.is_rect_visible(rect) {
        return;
    }
    let (sea, land, ink) = if light {
        (
            Color32::from_rgb(196, 212, 224),
            Color32::from_rgb(120, 128, 120),
            Color32::WHITE,
        )
    } else {
        (
            Color32::from_rgb(28, 36, 46),
            Color32::from_rgb(150, 160, 156),
            Color32::BLACK,
        )
    };
    let (uv, pin) = view(at);
    let texture = world(ui.ctx());
    let p = ui.painter();
    p.rect_filled(rect, 10, sea);
    p.add(egui::epaint::RectShape::filled(rect, 10, land).with_texture(texture.id(), uv));
    let tip = rect.lerp_inside(pin.to_vec2());
    p.add(marker(tip, Color32::from_rgb(235, 87, 80), ink));
}

/// Browser destination, used only by the explicit external navigation action.
pub(super) fn openstreetmap_url(at: GpsCoord) -> String {
    let (lat, lon) = (at.latitude, at.longitude);
    format!("https://www.openstreetmap.org/?mlat={lat:.5}&mlon={lon:.5}#map=13/{lat:.5}/{lon:.5}")
}

/// The part of the map to show, centered on the photo, and where in it the
/// pin goes. Longitude wraps. Latitude stops at the poles, so there the pin
/// moves off center instead.
fn view(at: GpsCoord) -> (Rect, Pos2) {
    let x = (at.longitude as f32 + 180.) / 360.;
    let y = (90. - at.latitude as f32) / 180.;
    let size = vec2(SPAN[0] / 360., SPAN[1] / 180.);
    let middle = y.clamp(size.y * 0.5, 1. - size.y * 0.5);
    let uv = Rect::from_center_size(pos2(x, middle), size);
    (uv, pos2(0.5, (y - uv.top()) / size.y))
}

fn marker(tip: Pos2, fill: Color32, rim: Color32) -> Shape {
    let head = tip - vec2(0., 15.);
    // From one side of the point, around the head, to the other side.
    let mut outline = vec![tip];
    outline.extend((0..=24).map(|i| {
        let turn = egui::remap(i as f32, 0. ..=24., 0.8..=5.483);
        head + vec2(-turn.sin(), turn.cos()) * 7.5
    }));
    Shape::Vec(vec![
        Shape::convex_polygon(outline, fill, Stroke::new(1.2, rim)),
        Shape::circle_filled(head, 2.6, rim),
    ])
}

/// Loaded with the first located photo and kept, since the pixels never change.
fn world(ctx: &egui::Context) -> TextureHandle {
    let key = egui::Id::new("location map");
    if let Some(texture) = ctx.data(|d| d.get_temp::<TextureHandle>(key)) {
        return texture;
    }
    let gray = image::load_from_memory(WORLD)
        .expect("the bundled map must decode")
        .to_luma8();
    let pixels = gray.pixels().map(|p| Color32::from_white_alpha(p.0[0]));
    let size = [gray.width() as usize, gray.height() as usize];
    let texture = ctx.load_texture(
        "location map",
        egui::ColorImage::new(size, pixels.collect()),
        egui::TextureOptions {
            wrap_mode: egui::TextureWrapMode::Repeat,
            ..egui::TextureOptions::LINEAR
        },
    );
    ctx.data_mut(|d| d.insert_temp(key, texture.clone()));
    texture
}

#[test]
fn the_view_centers_the_photo_and_stops_at_the_poles() {
    let at = |latitude, longitude| {
        view(GpsCoord {
            latitude,
            longitude,
        })
    };
    let (uv, pin) = at(0., 0.);
    assert_eq!(uv.center(), pos2(0.5, 0.5));
    assert_eq!(pin, pos2(0.5, 0.5));
    let (uv, pin) = at(-89., 10.);
    assert!(uv.bottom() <= 1.0001 && (0.9..=1.).contains(&pin.y));
    // Fiji sits on the date line: the map continues past its own edge.
    assert!(at(-17.7, 179.).0.right() > 1.);
}

#[test]
fn the_bundled_map_puts_land_and_sea_where_they_belong() {
    let map = image::load_from_memory(WORLD).unwrap().to_luma8();
    let sample = |latitude: f64, longitude: f64| {
        let x = (longitude + 180.) / 360. * f64::from(map.width());
        let y = (90. - latitude) / 180. * f64::from(map.height());
        map.get_pixel(x as u32, y as u32).0[0]
    };
    for (lat, lon) in [(47., 8.5), (-25., 134.), (40., -100.), (-15., -55.)] {
        assert!(sample(lat, lon) > 100, "{lat}, {lon} should be land");
    }
    for (lat, lon) in [(30., -40.), (0., -150.), (-30., 80.)] {
        assert_eq!(sample(lat, lon), 0, "{lat}, {lon} should be sea");
    }
}
