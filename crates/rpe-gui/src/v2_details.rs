//! What the camera recorded about a photo, for the editor's Info panel and the
//! gallery's Properties. Anything the file doesn't say is left out.
use crate::*;
use egui::Ui;
use rpe_core::metadata::{GpsCoord, ImageMetadata, Orientation};

#[path = "v2_details_map.rs"]
mod map;

/// Room for the longest row name.
const NAMES: f32 = 104.;

pub(crate) fn show(app: &mut RpeApp, ui: &mut Ui, id: AssetId) {
    let Some(asset) = app.asset(id) else {
        return;
    };
    let rows = rows(&asset.metadata);
    let place = place(&asset.metadata);
    if rows.is_empty() && place.is_none() {
        crate::v2::note(ui, "This file has no photo details.");
        return;
    }
    for (name, value) in rows {
        row(ui, name, &value);
    }
    let Some(at) = place else {
        return;
    };
    let text = coordinates(at);
    row(ui, "Location", &text);
    ui.add_space(4.);
    map::show(ui, at, &text);
    let open = ui
        .button("Open in OpenStreetMap")
        .on_hover_text("Opens your browser and sends this location to openstreetmap.org.");
    if open.clicked() {
        if let Err(e) = platform::open_url(&link(at)) {
            app.status = e;
        }
    }
}

fn row(ui: &mut Ui, name: &str, value: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().interact_size.y = 22.;
        let name = ui
            .allocate_ui_with_layout(
                egui::vec2(NAMES, 22.),
                egui::Layout::left_to_right(egui::Align::Min),
                |ui| {
                    ui.set_min_width(NAMES);
                    ui.weak(name)
                },
            )
            .inner;
        ui.add(egui::Label::new(value).wrap()).labelled_by(name.id);
    });
}

fn rows(m: &ImageMetadata) -> Vec<(&'static str, String)> {
    let positive = |v: Option<f64>| v.filter(|v| v.is_finite() && *v > 0.);
    let (width, height) = size(m);
    let known = width > 0 && height > 0;
    [
        ("Camera", camera(m)),
        ("Lens", m.lens.as_deref().and_then(text)),
        ("Shutter", positive(m.shutter_speed).map(shutter)),
        (
            "Aperture",
            positive(m.aperture).map(|v| format!("f/{}", short(v))),
        ),
        ("ISO", m.iso.filter(|v| *v > 0).map(|v| v.to_string())),
        (
            "Focal length",
            positive(m.focal_length).map(|v| format!("{} mm", short(v))),
        ),
        ("Captured", m.captured_at.as_deref().and_then(captured)),
        (
            "Dimensions",
            known.then(|| {
                let mp = f64::from(width) * f64::from(height) / 1e6;
                format!("{width} × {height} ({mp:.1} MP)")
            }),
        ),
        (
            "Orientation",
            known.then(|| orientation(m.orientation, width, height)),
        ),
        ("Artist", m.artist.as_deref().and_then(text)),
        ("Copyright", m.copyright.as_deref().and_then(text)),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name, value?)))
    .collect()
}

/// Cameras pad unused text fields with spaces or NULs.
fn text(raw: &str) -> Option<String> {
    let text = raw.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    (!text.is_empty()).then(|| text.to_owned())
}

/// Many cameras repeat the maker in the model, as in "Canon" and "Canon EOS R5".
fn camera(m: &ImageMetadata) -> Option<String> {
    let (Some(make), Some(model)) = (text(&m.make), text(&m.model)) else {
        return text(&m.model).or_else(|| text(&m.make));
    };
    let brand = make.split_whitespace().next().unwrap_or_default();
    let repeated = model
        .split_whitespace()
        .next()
        .is_some_and(|first| first.eq_ignore_ascii_case(brand));
    Some(if repeated {
        model
    } else {
        format!("{make} {model}")
    })
}

/// At most one decimal, and none when it would be zero.
fn short(v: f64) -> String {
    let text = format!("{v:.1}");
    text.strip_suffix(".0").map(str::to_owned).unwrap_or(text)
}

/// Cameras name the slow fractions in tenths: 0.4 s, not 1/3 s.
fn shutter(seconds: f64) -> String {
    if seconds >= 0.29 {
        format!("{} s", short(seconds))
    } else {
        format!("1/{:.0} s", 1. / seconds)
    }
}

/// The camera's own clock, with no time zone. A clock that was never set
/// writes zeros, which is no date at all.
fn captured(raw: &str) -> Option<String> {
    let raw = text(raw)?;
    if raw.starts_with("0000") {
        return None;
    }
    Some(
        chrono::NaiveDateTime::parse_from_str(&raw, "%Y-%m-%dT%H:%M:%S")
            .map(|t| t.format("%-d %b %Y, %H:%M:%S").to_string())
            .unwrap_or(raw),
    )
}

/// The photo as the camera framed it, turned the way it is shown.
fn size(m: &ImageMetadata) -> (u32, u32) {
    let (w, h) = m
        .crop_area
        .or(m.active_area)
        .map_or((m.width, m.height), |[_, _, w, h]| (w, h));
    if m.orientation.swaps_dimensions() {
        (h, w)
    } else {
        (w, h)
    }
}

fn orientation(o: Orientation, width: u32, height: u32) -> String {
    let shape = match width.cmp(&height) {
        std::cmp::Ordering::Greater => "Landscape",
        std::cmp::Ordering::Less => "Portrait",
        std::cmp::Ordering::Equal => "Square",
    };
    let turn = match o {
        Orientation::Normal => return shape.to_owned(),
        Orientation::MirrorHorizontal => "mirrored",
        Orientation::Rotate180 => "rotated 180°",
        Orientation::MirrorVertical => "flipped",
        Orientation::MirrorHorizontalRotate270 => "mirrored, rotated 270°",
        Orientation::Rotate90 => "rotated 90°",
        Orientation::MirrorHorizontalRotate90 => "mirrored, rotated 90°",
        Orientation::Rotate270 => "rotated 270°",
    };
    format!("{shape} ({turn})")
}

/// A position the camera could have been at. Receivers without a fix write
/// nonsense or exactly 0, 0, a spot in the open Atlantic.
fn place(m: &ImageMetadata) -> Option<GpsCoord> {
    m.gps.filter(|g| {
        (-90. ..=90.).contains(&g.latitude)
            && (-180. ..=180.).contains(&g.longitude)
            && (g.latitude, g.longitude) != (0., 0.)
    })
}

fn coordinates(at: GpsCoord) -> String {
    let ns = if at.latitude < 0. { "S" } else { "N" };
    let ew = if at.longitude < 0. { "W" } else { "E" };
    format!(
        "{:.5}° {ns}, {:.5}° {ew}",
        at.latitude.abs(),
        at.longitude.abs()
    )
}

fn link(at: GpsCoord) -> String {
    let (lat, lon) = (at.latitude, at.longitude);
    format!("https://www.openstreetmap.org/?mlat={lat:.5}&mlon={lon:.5}#map=13/{lat:.5}/{lon:.5}")
}

#[cfg(test)]
#[path = "v2_details_tests.rs"]
mod tests;
