//! Crop edits are absolute in Develop's full, oriented frame. Masks added
//! alongside them use the resulting cropped frame.

use anyhow::{ensure, Context, Result};
use rpe_core::crop::{
    fit_angle, fit_ratio, fits_rotated, oriented_size, AspectRatio, MAX_STRAIGHTEN, MIN_CROP,
};
use rpe_core::{Crop, DevelopSettings, ImageMetadata};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CropEdit {
    rect: Option<Rect>,
    angle: Option<f32>,
    aspect: Option<String>,
    #[serde(default)]
    reset: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

fn ratios() -> impl Iterator<Item = (String, AspectRatio)> {
    AspectRatio::PRESETS
        .into_iter()
        .flat_map(|ratio| {
            std::iter::once(ratio).chain(ratio.is_flippable().then(|| ratio.flipped()))
        })
        .map(|ratio| (ratio.label().to_lowercase(), ratio))
}

pub(super) fn schema() -> Value {
    let min = crate::sliders::number(MIN_CROP);
    let max = crate::sliders::number(1.0 - MIN_CROP);
    let origin = json!({"type":"number","minimum":0,"maximum":max});
    let extent = json!({"type":"number","minimum":min,"maximum":1});
    let presets: Vec<_> = ratios().map(|(name, _)| name).collect();
    json!({
        "type":"object", "additionalProperties":false, "minProperties":1,
        "description":"Crop and straighten. Start from the current crop unless reset. Set rect, then fit aspect about its center, then shrink or shift as needed to keep rotated corners inside. New mask positions use the resulting crop. For a full-frame preview plan a reset and call view_photos with plan_id.",
        "properties":{
            "reset":{"type":"boolean","description":"Start from the full frame with angle zero. Keeps camera and user orientation."},
            "rect":{
                "type":"object","additionalProperties":false,"required":["x","y","width","height"],
                "description":"Replace the rectangle. Fractions of the full oriented photo before straightening or cropping, even for an already cropped photo. Top left is (0,0), x increases right, y down. Keep the rectangle inside the frame.",
                "properties":{"x":origin,"y":origin,"width":extent,"height":extent}
            },
            "aspect":{"type":"string","enum":presets,"description":"Width to height in pixels. Omit for free form."},
            "angle":{"type":"number","minimum":-MAX_STRAIGHTEN,"maximum":MAX_STRAIGHTEN,"description":"Absolute straighten angle in degrees, positive clockwise. Omit to keep the existing angle."}
        }
    })
}

impl CropEdit {
    pub(super) fn apply(&self, meta: &ImageMetadata, settings: &mut DevelopSettings) -> Result<()> {
        ensure!(
            self.reset || self.rect.is_some() || self.angle.is_some() || self.aspect.is_some(),
            "Give a crop rectangle, aspect, angle or reset"
        );
        let mut crop = if self.reset {
            Crop::default()
        } else {
            settings.crop.unwrap_or_default()
        };
        if let Some(&Rect {
            x,
            y,
            width,
            height,
        }) = self.rect.as_ref()
        {
            ensure!(
                x >= 0.0
                    && y >= 0.0
                    && width >= MIN_CROP
                    && height >= MIN_CROP
                    && x + width <= 1.0
                    && y + height <= 1.0,
                "Keep the crop inside the full photo and at least 5% wide and high"
            );
            crop = Crop {
                x,
                y,
                width,
                height,
                ..crop
            };
        }
        if let Some(angle) = self.angle {
            ensure!(
                angle.abs() <= MAX_STRAIGHTEN,
                "Use a straighten angle between -{MAX_STRAIGHTEN} and {MAX_STRAIGHTEN} degrees"
            );
            crop.angle = angle;
        }
        let (w, h) = oriented_size(meta, settings.orientation);
        ensure!(w > 0 && h > 0, "The photo dimensions are missing");
        let aspect = w as f32 / h as f32;
        if let Some(name) = &self.aspect {
            let (_, ratio) = ratios()
                .find(|(label, _)| label == name)
                .context("Use a Develop crop aspect such as original, 1:1 or 4:5")?;
            let k = ratio.normalized(aspect);
            crop = fit_ratio(crop, k);
            ensure!(
                (crop.width / crop.height / k - 1.0).abs() < 1e-5,
                "Choose a larger rectangle for this aspect ratio"
            );
        }
        if crop.angle != 0.0 {
            crop = fit_angle(crop, crop.angle, aspect);
        }
        ensure!(
            fits_rotated(&crop, aspect) && crop.width.min(crop.height) >= MIN_CROP - f32::EPSILON,
            "Choose a larger rectangle or a smaller straighten angle"
        );
        settings.crop = (!crop.is_full_frame()).then_some(crop);
        Ok(())
    }
}

#[cfg(test)]
#[path = "crop_tests.rs"]
mod tests;
