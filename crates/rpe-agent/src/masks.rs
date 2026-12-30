//! Radial and linear masks an agent may add or adjust.
//!
//! Positions are fractions of the picture as cropped: 0,0 is the top left
//! corner and 1,1 the bottom right.

use std::collections::BTreeMap;

use anyhow::{anyhow, Result};
use rpe_core::{DevelopSettings, LocalAdjustments, Mask, MaskGeometry};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::sliders::number;

/// Name, lowest and highest value.
const SLIDERS: &[(&str, f32, f32)] = &[
    ("exposure", -5.0, 5.0),
    ("contrast", -100.0, 100.0),
    ("highlights", -100.0, 100.0),
    ("shadows", -100.0, 100.0),
    ("whites", -100.0, 100.0),
    ("blacks", -100.0, 100.0),
    ("saturation", -100.0, 100.0),
    ("warmth", -300.0, 300.0),
    ("tint", -300.0, 300.0),
    ("dehaze", -100.0, 100.0),
    ("sharpness", 0.0, 100.0),
];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaskEdit {
    /// A mask that already has this name is adjusted instead of added.
    name: String,
    radial: Option<Radial>,
    linear: Option<Linear>,
    outside: Option<bool>,
    #[serde(default)]
    sliders: BTreeMap<String, f32>,
    #[serde(default)]
    remove: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Radial {
    center: [f32; 2],
    size: [f32; 2],
    #[serde(default)]
    angle: f32,
    #[serde(default = "half")]
    feather: f32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Linear {
    from: [f32; 2],
    to: [f32; 2],
}

fn half() -> f32 {
    50.0
}

pub fn schema() -> Value {
    let point = |about: &str| json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2, "description": about});
    let sliders: serde_json::Map<_, _> = SLIDERS
        .iter()
        .map(|(name, low, high)| {
            let about = json!({"type": "number", "minimum": low, "maximum": high});
            (name.to_string(), about)
        })
        .collect();
    json!({
        "type": "array",
        "description": "Masks that change part of the picture. Positions are fractions of the picture as cropped: [0,0] is top left, [1,1] bottom right. Using the name of an existing mask adjusts it.",
        "items": {
            "type": "object",
            "required": ["name"],
            "additionalProperties": false,
            "properties": {
                "name": {"type": "string"},
                "radial": {
                    "type": "object",
                    "required": ["center", "size"],
                    "additionalProperties": false,
                    "properties": {
                        "center": point("Middle of the oval"),
                        "size": point("Full width and height"),
                        "angle": {"type": "number", "description": "Degrees counterclockwise"},
                        "feather": {"type": "number", "minimum": 0, "maximum": 100, "description": "Softness of the edge. Default 50"},
                    },
                },
                "linear": {
                    "type": "object",
                    "required": ["from", "to"],
                    "additionalProperties": false,
                    "properties": {
                        "from": point("Where the effect starts to fade in"),
                        "to": point("Where it reaches full strength, and stays full beyond"),
                    },
                },
                "outside": {"type": "boolean", "description": "Change everything except the shape"},
                "sliders": {"type": "object", "properties": sliders, "additionalProperties": false},
                "remove": {"type": "boolean", "description": "Remove the mask with this name"},
            },
        },
    })
}

/// Add or adjust masks. Fails without a partial result.
pub fn set(settings: &DevelopSettings, edits: &[MaskEdit]) -> Result<DevelopSettings> {
    let mut out = settings.clone();
    for edit in edits {
        let name = edit.name.trim();
        if name.is_empty() {
            return Err(anyhow!("A mask needs a name"));
        }
        let at = out.masks.iter().position(|m| {
            m.name
                .as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        });
        if edit.remove {
            let at = at.ok_or_else(|| anyhow!("There is no mask called \"{name}\""))?;
            out.masks.remove(at);
            continue;
        }
        let shape = edit.shape()?;
        let at = match (at, &shape) {
            (Some(at), _) => at,
            (None, Some(shape)) => {
                let mut mask = Mask::from_geometry(shape.clone());
                mask.name = Some(name.into());
                out.masks.push(mask);
                out.masks.len() - 1
            }
            (None, None) => {
                return Err(anyhow!(
                    "The new mask \"{name}\" needs a radial or linear shape"
                ))
            }
        };
        let anchor = out.crop.unwrap_or_default();
        let mask = &mut out.masks[at];
        if let Some(shape) = shape {
            mask.components = Mask::from_geometry(shape).components;
            mask.components[0].anchor = Some(anchor);
        }
        if let Some(outside) = edit.outside {
            mask.invert = outside;
        }
        for (slider, value) in &edit.sliders {
            let (_, low, high) = SLIDERS
                .iter()
                .find(|s| s.0 == slider)
                .ok_or_else(|| anyhow!("Masks have no slider called \"{slider}\""))?;
            if !(*low..=*high).contains(value) {
                return Err(anyhow!(
                    "{slider} must be from {low} to {high}, not {value}"
                ));
            }
            *field(&mut mask.adjustments, slider) = *value;
        }
    }
    Ok(out)
}

impl MaskEdit {
    fn shape(&self) -> Result<Option<MaskGeometry>> {
        let inside = |p: [f32; 2]| p.iter().all(|v| (-1.0..=2.0).contains(v));
        Ok(match (&self.radial, &self.linear) {
            (Some(_), Some(_)) => return Err(anyhow!("A mask is either radial or linear")),
            (Some(r), None) => {
                let sized = r.size.iter().all(|v| (0.01..=4.0).contains(v));
                if !inside(r.center) || !sized || !(0.0..=100.0).contains(&r.feather) {
                    return Err(anyhow!(
                        "That oval doesn't fit. Use fractions of the picture"
                    ));
                }
                Some(MaskGeometry::Radial {
                    center: r.center,
                    radius: [r.size[0] / 2.0, r.size[1] / 2.0],
                    feather: r.feather / 100.0,
                    angle: r.angle,
                })
            }
            (None, Some(l)) => {
                if !inside(l.from) || !inside(l.to) || l.from == l.to {
                    return Err(anyhow!(
                        "That line doesn't fit. Use fractions of the picture"
                    ));
                }
                Some(MaskGeometry::Linear {
                    start: l.from,
                    end: l.to,
                })
            }
            (None, None) => None,
        })
    }
}

fn field<'a>(a: &'a mut LocalAdjustments, slider: &str) -> &'a mut f32 {
    match slider {
        "exposure" => &mut a.exposure,
        "contrast" => &mut a.contrast,
        "highlights" => &mut a.highlights,
        "shadows" => &mut a.shadows,
        "whites" => &mut a.whites,
        "blacks" => &mut a.blacks,
        "saturation" => &mut a.saturation,
        "warmth" => &mut a.temp,
        "tint" => &mut a.tint,
        "dehaze" => &mut a.dehaze,
        _ => &mut a.sharpness,
    }
}

/// Every mask on a photo, including those the user made.
pub fn describe(settings: &DevelopSettings) -> Value {
    let rows = settings.masks.iter().map(|m| {
        let shapes = m.components.iter().map(|c| match &c.geometry {
            MaskGeometry::Radial {
                center,
                radius,
                feather,
                angle,
            } => json!({"radial": {
                "center": center.map(number),
                "size": radius.map(|r| number(r * 2.0)),
                "angle": number(*angle),
                "feather": number(feather * 100.0),
            }}),
            MaskGeometry::Linear { start, end } => {
                json!({"linear": {"from": start.map(number), "to": end.map(number)}})
            }
            _ => json!("made in the app"),
        });
        let mut adjustments = m.adjustments;
        let sliders: serde_json::Map<_, _> = SLIDERS
            .iter()
            .map(|(name, ..)| (name.to_string(), *field(&mut adjustments, name)))
            .filter(|(_, v)| *v != 0.0)
            .map(|(name, v)| (name, number(v)))
            .collect();
        json!({"name": m.name, "shapes": shapes.collect::<Vec<_>>(), "outside": m.invert, "sliders": sliders})
    });
    Value::Array(rows.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(value: Value) -> Vec<MaskEdit> {
        serde_json::from_value(json!([value])).unwrap()
    }

    #[test]
    fn a_mask_is_added_then_adjusted_by_name_then_removed() {
        let plain = DevelopSettings::default();
        let oval = json!({"name": "Bird", "outside": true, "sliders": {"exposure": -0.8},
            "radial": {"center": [0.4, 0.5], "size": [0.3, 0.6]}});
        let one = set(&plain, &edit(oval)).unwrap();
        assert_eq!(one.masks[0].adjustments.exposure, -0.8);
        assert!(one.masks[0].invert);
        let MaskGeometry::Radial { radius, .. } = one.masks[0].components[0].geometry else {
            panic!("not radial");
        };
        assert_eq!(radius, [0.15, 0.3]);

        let again = json!({"name": "bird", "sliders": {"highlights": -30}});
        let two = set(&one, &edit(again)).unwrap();
        assert_eq!(two.masks.len(), 1, "adjusted, not added again");
        assert_eq!(two.masks[0].adjustments.exposure, -0.8);
        assert_eq!(two.masks[0].adjustments.highlights, -30.0);
        assert_eq!(two.masks[0].components, one.masks[0].components);
        assert_eq!(describe(&two)[0]["sliders"]["highlights"], -30.0);
        // Saved and reloaded, it stays the same.
        let saved = DevelopSettings::from_json(&two.to_json().unwrap()).unwrap();
        assert_eq!(saved, two);

        let gone = set(&two, &edit(json!({"name": "Bird", "remove": true}))).unwrap();
        assert!(gone.masks.is_empty());
    }

    #[test]
    fn a_mask_that_makes_no_sense_is_refused() {
        let plain = DevelopSettings::default();
        for bad in [
            json!({"name": "New"}),
            json!({"name": "New", "remove": true}),
            json!({"name": "Pixels", "radial": {"center": [900, 400], "size": [0.1, 0.1]}}),
            json!({"name": "Point", "linear": {"from": [0.5, 0.5], "to": [0.5, 0.5]}}),
            json!({"name": "Odd", "linear": {"from": [0, 0], "to": [0, 1]}, "sliders": {"sparkle": 1}}),
        ] {
            assert!(set(&plain, &edit(bad.clone())).is_err(), "{bad}");
        }
    }
}
