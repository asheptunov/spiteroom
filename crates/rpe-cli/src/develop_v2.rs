//! Reproduce V2 Develop edits from the CLI without implicitly upgrading a photo.
use anyhow::{bail, Result};
use clap::Args;
use rpe_core::{DevelopSettings, ProcessVersion};

#[derive(Args, Default, PartialEq)]
pub(super) struct Options {
    /// Use scene-dependent Highlights and Shadows in V2.
    #[arg(long)]
    adaptive_tone: Option<bool>,
    /// Recover fine detail during V2 RAW reconstruction.
    #[arg(long)]
    recover_fine_detail: Option<bool>,
    /// Vary Dehaze across the photo in V2.
    #[arg(long)]
    adaptive_dehaze: Option<bool>,
    /// Sharpen before rounding output pixels in V2.
    #[arg(long)]
    precision_sharpening: Option<bool>,
    /// Luminance Detail for V2 manual noise reduction, 0-100.
    #[arg(long, value_parser = amount)]
    luma_detail: Option<f32>,
    /// Luminance Contrast for V2 manual noise reduction, 0-100.
    #[arg(long, value_parser = amount)]
    luma_contrast: Option<f32>,
    /// Color Detail for V2 manual noise reduction, 0-100.
    #[arg(long, value_parser = amount)]
    color_detail: Option<f32>,
    /// Color Smoothness for V2 manual noise reduction, 0-100.
    #[arg(long, value_parser = amount)]
    color_smoothness: Option<f32>,
}

fn amount(text: &str) -> Result<f32, &'static str> {
    text.parse::<f32>()
        .ok()
        .filter(|value| (0.0..=100.0).contains(value))
        .ok_or("Enter a value from 0 to 100.")
}

impl Options {
    pub(super) fn apply(self, d: &mut DevelopSettings) -> Result<()> {
        if self == Self::default() {
            return Ok(());
        }
        if d.process_version != ProcessVersion::V2 {
            bail!("Use --upgrade-v2 to enable these adjustments for this edit.");
        }
        if let Some(enabled) = self.adaptive_tone {
            d.set_adaptive_tone(enabled);
        }
        if let Some(enabled) = self.recover_fine_detail {
            d.set_edge_demosaic(enabled);
        }
        d.spatial_dehaze = self.adaptive_dehaze.unwrap_or(d.spatial_dehaze);
        d.float_sharpen = self.precision_sharpening.unwrap_or(d.float_sharpen);
        if let Some(value) = self.luma_detail {
            d.set_slider("luma_detail", value);
        }
        if let Some(value) = self.luma_contrast {
            d.set_slider("luma_contrast", value);
        }
        if let Some(value) = self.color_detail {
            d.set_slider("color_detail", value);
        }
        if let Some(value) = self.color_smoothness {
            d.set_slider("color_smoothness", value);
        }
        Ok(())
    }
}

pub(super) fn show(d: &DevelopSettings) {
    for (name, enabled) in [
        ("Adaptive tone", d.adaptive_tone),
        ("Recover fine detail", d.edge_demosaic),
        ("Adaptive Dehaze", d.spatial_dehaze),
        ("Precision sharpening", d.float_sharpen),
    ] {
        if enabled {
            println!("  {name} on");
        }
    }
    let defaults = DevelopSettings::default();
    if d.uses_local_tone() {
        println!("  Adaptive tone preserves local contrast");
    }
    for (name, value, default) in [
        ("Luminance Detail", d.luma_detail, defaults.luma_detail),
        (
            "Luminance Contrast",
            d.luma_contrast,
            defaults.luma_contrast,
        ),
        ("Color Detail", d.color_detail, defaults.color_detail),
        (
            "Color Smoothness",
            d.color_smoothness,
            defaults.color_smoothness,
        ),
    ] {
        if value != default {
            println!("  {name} {value}");
        }
    }
}
