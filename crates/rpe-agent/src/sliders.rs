//! The Develop sliders an agent may set, with their limits.

use std::collections::BTreeMap;

use anyhow::{anyhow, Result};
use rpe_core::{DevelopSettings, WhiteBalance};
use serde_json::{json, Value};

/// Name, lowest and highest value, and what it does.
pub const SLIDERS: &[(&str, f32, f32, &str)] = &[
    ("exposure", -5.0, 5.0, "Overall brightness in stops"),
    (
        "contrast",
        -100.0,
        100.0,
        "Difference between light and dark",
    ),
    (
        "highlights",
        -100.0,
        100.0,
        "Bright areas. Negative recovers detail",
    ),
    (
        "shadows",
        -100.0,
        100.0,
        "Dark areas. Positive reveals detail",
    ),
    ("whites", -100.0, 100.0, "Brightest tones"),
    ("blacks", -100.0, 100.0, "Darkest tones"),
    (
        "vibrance",
        -100.0,
        100.0,
        "Color strength, mostly in muted colors",
    ),
    ("saturation", -100.0, 100.0, "Color strength everywhere"),
    ("dehaze", -100.0, 100.0, "Positive cuts haze"),
    (
        "temperature",
        2000.0,
        12000.0,
        "White balance in kelvin. Higher is warmer",
    ),
    (
        "tint",
        -150.0,
        150.0,
        "White balance. Negative is greener, positive is pinker",
    ),
    ("grade_shadows_hue", 0.0, 360.0, "Color added to shadows"),
    (
        "grade_shadows_sat",
        0.0,
        100.0,
        "Strength of the shadow color",
    ),
    ("grade_midtones_hue", 0.0, 360.0, "Color added to midtones"),
    (
        "grade_midtones_sat",
        0.0,
        100.0,
        "Strength of the midtone color",
    ),
    (
        "grade_highlights_hue",
        0.0,
        360.0,
        "Color added to highlights",
    ),
    (
        "grade_highlights_sat",
        0.0,
        100.0,
        "Strength of the highlight color",
    ),
    (
        "grade_balance",
        -100.0,
        100.0,
        "Positive favors the highlight color",
    ),
    (
        "grade_shadows_luma",
        -100.0,
        100.0,
        "Brightness of the shadow color",
    ),
    (
        "grade_midtones_luma",
        -100.0,
        100.0,
        "Brightness of the midtone color",
    ),
    (
        "grade_highlights_luma",
        -100.0,
        100.0,
        "Brightness of the highlight color",
    ),
    ("grade_global_hue", 0.0, 360.0, "Color added everywhere"),
    (
        "grade_global_sat",
        0.0,
        100.0,
        "Strength of the overall color",
    ),
    (
        "grade_blending",
        0.0,
        100.0,
        "Overlap between the shadow, midtone and highlight colors",
    ),
    ("sharpen_amount", 0.0, 150.0, "Sharpening strength"),
    (
        "sharpen_radius",
        0.5,
        3.0,
        "Width of sharpened edges in pixels",
    ),
    (
        "sharpen_detail",
        0.0,
        100.0,
        "Higher sharpens finer texture",
    ),
    (
        "sharpen_masking",
        0.0,
        100.0,
        "Higher limits sharpening to edges",
    ),
    ("luma_nr", 0.0, 100.0, "Grain reduction"),
    ("color_nr", 0.0, 100.0, "Color noise reduction"),
];

/// Set sliders by name. Fails without a partial result if any is unknown or out of range.
pub fn set(settings: &DevelopSettings, values: &BTreeMap<String, f32>) -> Result<DevelopSettings> {
    let mut out = settings.clone();
    for (name, value) in values {
        let (_, low, high, _) = SLIDERS
            .iter()
            .find(|s| s.0 == name)
            .ok_or_else(|| anyhow!("There is no slider called \"{name}\""))?;
        if !(*low..=*high).contains(value) {
            return Err(anyhow!("{name} must be from {low} to {high}, not {value}"));
        }
        out.set_slider(name, *value);
    }
    Ok(out)
}

/// Move sliders from where they are, stopping at their limits.
pub fn adjust(
    settings: &DevelopSettings,
    changes: &BTreeMap<String, f32>,
) -> Result<DevelopSettings> {
    let mut values = BTreeMap::new();
    for (name, by) in changes {
        let (_, low, high, _) = SLIDERS
            .iter()
            .find(|s| s.0 == name)
            .ok_or_else(|| anyhow!("There is no slider called \"{name}\""))?;
        if !by.is_finite() {
            return Err(anyhow!("{name} needs a number"));
        }
        let now = value(settings, name).ok_or_else(|| {
            anyhow!(
                "White balance is as shot, so {name} has no number to move from. Set it in sliders"
            )
        })?;
        values.insert(name.clone(), (now + by).clamp(*low, *high));
    }
    set(settings, &values)
}

fn value(settings: &DevelopSettings, name: &str) -> Option<f32> {
    let d = settings;
    let custom = match d.white_balance {
        WhiteBalance::AsShot => None,
        other => Some(other.custom_components()),
    };
    Some(match name {
        "exposure" => d.exposure,
        "contrast" => d.contrast,
        "highlights" => d.highlights,
        "shadows" => d.shadows,
        "whites" => d.whites,
        "blacks" => d.blacks,
        "vibrance" => d.vibrance,
        "saturation" => d.saturation,
        "dehaze" => d.dehaze,
        "temperature" => custom?.0,
        "tint" => custom?.1,
        "grade_shadows_hue" => d.color_grade.shadows.hue,
        "grade_shadows_sat" => d.color_grade.shadows.sat,
        "grade_midtones_hue" => d.color_grade.midtones.hue,
        "grade_midtones_sat" => d.color_grade.midtones.sat,
        "grade_highlights_hue" => d.color_grade.highlights.hue,
        "grade_highlights_sat" => d.color_grade.highlights.sat,
        "grade_shadows_luma" => d.color_grade.shadows.luma,
        "grade_midtones_luma" => d.color_grade.midtones.luma,
        "grade_highlights_luma" => d.color_grade.highlights.luma,
        "grade_global_hue" => d.color_grade.global.hue,
        "grade_global_sat" => d.color_grade.global.sat,
        "grade_blending" => d.color_grade.blending,
        "sharpen_radius" => d.sharpen.radius,
        "sharpen_detail" => d.sharpen.detail,
        "grade_balance" => d.color_grade.balance,
        "sharpen_amount" => d.sharpen.amount,
        "sharpen_masking" => d.sharpen.masking,
        "luma_nr" => d.luma_nr,
        "color_nr" => d.color_nr,
        _ => return None,
    })
}

/// Give one slider the value it has in another edit.
pub fn copy(from: &DevelopSettings, to: &mut DevelopSettings, name: &str) {
    match value(from, name) {
        Some(v) => drop(to.set_slider(name, v)),
        // White balance as the camera recorded it has no numbers.
        None => to.white_balance = from.white_balance,
    }
}

/// Sliders that differ between two edits, as `{name: [from, to]}`.
pub fn difference(from: &DevelopSettings, to: &DevelopSettings) -> Value {
    let mut out = serde_json::Map::new();
    for (name, ..) in SLIDERS {
        let (a, b) = (value(from, name), value(to, name));
        if a != b {
            let show = |v: Option<f32>| v.map_or(json!("as shot"), number);
            out.insert(name.to_string(), json!([show(a), show(b)]));
        }
    }
    Value::Object(out)
}

/// Two decimals are plenty for an agent, and shorter to read.
pub fn number(v: f32) -> Value {
    json!((v as f64 * 100.0).round() / 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_slider_can_be_set_and_read_back() {
        for (name, _, high, _) in SLIDERS {
            let set = set(
                &DevelopSettings::default(),
                &BTreeMap::from([(name.to_string(), *high)]),
            )
            .unwrap();
            assert_eq!(value(&set, name), Some(*high), "{name}");
        }
    }

    #[test]
    fn adjusting_moves_from_the_current_value_and_stops_at_the_limit() {
        let start = DevelopSettings {
            exposure: 0.5,
            contrast: 90.0,
            ..Default::default()
        };
        let by = |v: &[(&str, f32)]| v.iter().map(|(n, v)| (n.to_string(), *v)).collect();
        let out = adjust(&start, &by(&[("exposure", -0.25), ("contrast", 20.0)])).unwrap();
        assert_eq!((out.exposure, out.contrast), (0.25, 100.0));
        let error = adjust(&start, &by(&[("temperature", 300.0)])).unwrap_err();
        assert!(error.to_string().contains("as shot"));
    }

    #[test]
    fn a_bad_value_is_refused_with_its_limits() {
        let try_set = |name: &str, v: f32| {
            let values = BTreeMap::from([(name.to_string(), v)]);
            set(&DevelopSettings::default(), &values)
                .unwrap_err()
                .to_string()
        };
        assert!(try_set("exposure", 9.0).contains("from -5 to 5"));
        assert!(try_set("exposure", f32::NAN).contains("from -5 to 5"));
        assert!(try_set("sparkle", 1.0).contains("no slider"));
    }
}
