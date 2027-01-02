//! Shared presentation of recorded camera metadata for photo information panels.
use crate::metadata::{GpsCoord, ImageMetadata, Orientation};

pub fn rows(m: &ImageMetadata) -> Vec<(&'static str, String)> {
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
pub fn place(m: &ImageMetadata) -> Option<GpsCoord> {
    m.gps.filter(|g| {
        (-90. ..=90.).contains(&g.latitude)
            && (-180. ..=180.).contains(&g.longitude)
            && (g.latitude, g.longitude) != (0., 0.)
    })
}

pub fn coordinates(at: GpsCoord) -> String {
    let ns = if at.latitude < 0. { "S" } else { "N" };
    let ew = if at.longitude < 0. { "W" } else { "E" };
    format!(
        "{:.5}° {ns}, {:.5}° {ew}",
        at.latitude.abs(),
        at.longitude.abs()
    )
}

/// Human-readable file size for photo and import displays.
pub fn fmt_bytes(b: u64) -> String {
    const MB: f64 = 1_000_000.0;
    let b = b as f64;
    if b >= 1000.0 * MB {
        format!("{:.2} GB", b / (1000.0 * MB))
    } else {
        format!("{:.1} MB", b / MB)
    }
}
