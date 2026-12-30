//! Local masks an agent may add or adjust.
//!
//! Positions are fractions of the picture as cropped: 0,0 is the top left
//! corner and 1,1 the bottom right.

mod brush;

use std::collections::BTreeMap;

use anyhow::{anyhow, ensure, Result};
use rpe_core::{
    CombineOp, DevelopSettings, LocalAdjustments, Mask, MaskComponent, MaskGeometry, RasterSource,
};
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
    subject: Option<bool>,
    brush: Option<brush::Brush>,
    combine: Option<CombineOp>,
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
                "subject": {"type": "boolean", "enum": [true], "description": "Select the main subject with the model already installed in Spiteroom"},
                "brush": brush::schema(),
                "combine": {"type": "string", "enum": ["add", "subtract", "intersect"], "description": "Refine an existing named mask with one shape. Without combine a supplied shape replaces all shapes. Leave shapes out to keep them."},
                "outside": {"type": "boolean", "description": "Change everything except the shape"},
                "sliders": {"type": "object", "properties": sliders, "additionalProperties": false},
                "remove": {"type": "boolean", "description": "Remove the mask with this name"},
            },
        },
    })
}

/// Add or adjust masks. Fails without a partial result.
pub fn set(settings: &DevelopSettings, edits: &[MaskEdit]) -> Result<DevelopSettings> {
    set_with_subject(settings, edits, |_| {
        Err(anyhow!("Select Subject needs a photo"))
    })
}

pub(crate) fn set_with_subject(
    settings: &DevelopSettings,
    edits: &[MaskEdit],
    mut select: impl FnMut(&DevelopSettings) -> Result<MaskGeometry>,
) -> Result<DevelopSettings> {
    let mut out = settings.clone();
    for edit in edits {
        let name = edit.name.trim();
        if name.is_empty() {
            return Err(anyhow!("A mask needs a name"));
        }
        let mut matching = out.masks.iter().enumerate().filter(|(_, m)| {
            m.name
                .as_deref()
                .is_some_and(|n| n.trim().eq_ignore_ascii_case(name))
        });
        let at = matching.next().map(|(i, _)| i);
        ensure!(
            matching.next().is_none(),
            "More than one mask is called {name}. Give them different names first"
        );
        let shapes = [
            edit.subject.is_some(),
            edit.brush.is_some(),
            edit.radial.is_some(),
            edit.linear.is_some(),
        ]
        .into_iter()
        .filter(|&v| v)
        .count();
        ensure!(shapes <= 1, "Supply one mask shape at a time");
        if edit.remove {
            ensure!(
                shapes == 0
                    && edit.combine.is_none()
                    && edit.outside.is_none()
                    && edit.sliders.is_empty(),
                "Remove a mask separately from changing it"
            );
            let at = at.ok_or_else(|| anyhow!("There is no mask called \"{name}\""))?;
            out.masks.remove(at);
            continue;
        }
        if edit.combine.is_some() {
            ensure!(at.is_some(), "There is no mask called {name} to refine");
            ensure!(shapes == 1, "Supply a shape to combine with {name}");
        }
        let shape = match (edit.subject, &edit.brush) {
            (Some(false), _) => return Err(anyhow!("Use subject true to select the subject")),
            (Some(true), _) => Some(select(&out)?),
            (_, Some(brush)) => Some(brush.shape()?),
            _ => edit.shape()?,
        };
        let anchor = Some(out.crop.unwrap_or_default());
        let mask = match at {
            Some(at) => {
                let mask = &mut out.masks[at];
                if let Some(shape) = shape {
                    if edit.combine.is_none() {
                        mask.components.clear();
                    }
                    let mut component =
                        MaskComponent::with_op(shape, edit.combine.unwrap_or_default());
                    component.anchor = anchor;
                    mask.components.push(component);
                }
                mask
            }
            None => {
                let shape = shape.ok_or_else(|| {
                    anyhow!("The new mask {name} needs a subject, brush, radial or linear shape")
                })?;
                let mut mask = Mask::from_geometry(shape);
                mask.name = Some(name.into());
                mask.components[0].anchor = anchor;
                out.masks.push(mask);
                out.masks.last_mut().unwrap()
            }
        };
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

fn describe_shape(index: usize, c: &MaskComponent) -> Value {
    let mut shape = match &c.geometry {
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
        MaskGeometry::Raster {
            source: None | Some(RasterSource::Subject),
            ..
        } => json!({"subject":true}),
        MaskGeometry::Brush { strokes } => {
            json!({"brush": {"strokes":strokes.len(), "points":strokes.iter().map(|s| s.points.len()).sum::<usize>()}})
        }
        _ => json!("made in the app"),
    };
    if index > 0 && shape.is_object() {
        shape["combine"] = json!(c.op);
    }
    shape
}

/// Every mask on a photo, including those the user made.
pub fn describe(settings: &DevelopSettings) -> Value {
    let rows = settings.masks.iter().map(|m| {
        let shapes = m.components.iter().enumerate().map(|(i,c)| describe_shape(i,c));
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
    fn invalid_strokes_and_ambiguous_refinements_are_rejected() {
        let mut plain = DevelopSettings::default();
        for bad in [
            json!({"points": [], "radius": 0.1}),
            json!({"points": [[0.2, 0.3]], "radius": 0}),
            json!({"points": [[0.2, 0.3]], "radius": 1.1}),
            json!({"points": [[500, 300]], "radius": 0.1}),
            json!({"points": [[0.2, 0.3]], "radius": 0.1, "density": 101}),
        ] {
            assert!(
                set(&plain, &edit(json!({"name":"Brush", "brush":bad}))).is_err(),
                "{bad}"
            );
        }
        let dab = json!({"points":[[0.5,0.5]],"radius":0.1});
        let refine = edit(json!({"name":"Bird","brush":dab,"combine":"intersect"}));
        assert!(set(&plain, &refine).is_err());
        plain = set(&plain, &edit(json!({"name":"bird", "brush":dab}))).unwrap();
        assert!(set(&plain, &edit(json!({"name":"bird", "combine":"subtract"}))).is_err());
        assert!(set(
            &plain,
            &edit(json!({"name":"bird", "brush":dab, "subject":true}))
        )
        .is_err());
        assert_eq!(
            set(&plain, &refine).unwrap().masks[0].components[1].op,
            CombineOp::Intersect
        );
        plain.masks.push(plain.masks[0].clone());
        assert!(set(&plain, &refine).is_err());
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
