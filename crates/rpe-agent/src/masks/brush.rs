//! A single vector stroke. Use another component to paint more or erase.
use anyhow::{ensure, Result};
use rpe_core::{BrushStroke, MaskGeometry, StrokePoint};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Brush {
    points: Vec<[f32; 2]>,
    radius: f32,
    #[serde(default = "super::half")]
    feather: f32,
    #[serde(default = "super::half")]
    flow: f32,
    #[serde(default = "full")]
    density: f32,
    #[serde(default)]
    auto_mask: bool,
}

fn full() -> f32 {
    100.0
}

const MAX_POINTS: usize = 1024;

pub(super) fn schema() -> Value {
    let percent =
        |default: u8| json!({"type": "number", "minimum": 0, "maximum": 100, "default": default});
    json!({
        "type": "object",
        "description": "One brush stroke. Use combine add for more strokes or subtract to erase.",
        "required": ["points", "radius"],
        "additionalProperties": false,
        "properties": {
            "points": {"type": "array", "minItems": 1, "maxItems": MAX_POINTS,
                "description": "A dab or a path of [x,y] points in the cropped picture",
                "items": {"type": "array", "minItems": 2, "maxItems": 2,
                    "items": {"type": "number", "minimum": 0, "maximum": 1}}},
            "radius": {"type": "number", "exclusiveMinimum": 0, "maximum": 1,
                "description": "Fraction of the cropped picture's longer side"},
            "feather": percent(50),
            "flow": percent(50),
            "density": percent(100),
            "auto_mask": {"type": "boolean", "description": "Limit paint to similar colors along the stroke"},
        }
    })
}

impl Brush {
    pub(super) fn shape(&self) -> Result<MaskGeometry> {
        ensure!(
            (1..=MAX_POINTS).contains(&self.points.len())
                && self
                    .points
                    .iter()
                    .flatten()
                    .all(|v| (0.0..=1.0).contains(v)),
            "Use 1 to {MAX_POINTS} brush points with coordinates from 0 to 1"
        );
        ensure!(
            self.radius > 0.0 && self.radius <= 1.0,
            "Use a positive brush radius up to 1"
        );
        ensure!(
            [self.feather, self.flow, self.density]
                .iter()
                .all(|v| (0.0..=100.0).contains(v)),
            "Brush feather, flow and density must be from 0 to 100"
        );
        let stroke = BrushStroke {
            points: self
                .points
                .iter()
                .map(|&pos| StrokePoint { pos, pressure: 1.0 })
                .collect(),
            size: self.radius,
            feather: self.feather / 100.0,
            flow: self.flow / 100.0,
            density: self.density / 100.0,
            auto_mask: self.auto_mask,
            erase: false,
        };
        Ok(MaskGeometry::Brush {
            strokes: vec![stroke],
        })
    }
}
