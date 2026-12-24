//! Reproduce V2 Develop edits from the CLI without implicitly upgrading a photo.
use anyhow::{bail, Result};
use clap::Args;
use rpe_core::{color::WorkingSpace, DevelopSettings, ProcessVersion, Profile};

#[derive(Args, Default, PartialEq)]
pub(super) struct Options {
    /// Linear RGB working space for the V2 Linear profile.
    #[arg(long, value_parser = working_space, value_name = "srgb|prophoto", conflicts_with = "dcp")]
    working_space: Option<WorkingSpace>,
    /// Use scene-dependent Highlights and Shadows in V2.
    #[arg(long)]
    adaptive_tone: Option<bool>,
    /// Reduce casts in clipped whites at any Highlights setting in Adaptive tone.
    #[arg(long)]
    reduce_highlight_casts: Option<bool>,
    /// Recover fine detail during V2 RAW reconstruction.
    #[arg(long)]
    recover_fine_detail: Option<bool>,
    /// Increase Vibrance more gently above zero with the V2 Camera profile.
    #[arg(long, conflicts_with = "dcp")]
    smooth_vibrance: Option<bool>,
    /// Vary Dehaze across the photo in V2.
    #[arg(long)]
    adaptive_dehaze: Option<bool>,
    /// Sharpen before rounding output pixels in V2.
    #[arg(long)]
    precision_sharpening: Option<bool>,
    /// Apply embedded DNG lens distortion, CA, and vignette opcodes in V2.
    #[arg(long)]
    dng_lens_correction: Option<bool>,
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

fn working_space(text: &str) -> Result<WorkingSpace, &'static str> {
    match text {
        "srgb" => Ok(WorkingSpace::LinearSrgb),
        "prophoto" => Ok(WorkingSpace::LinearProPhoto),
        _ => Err("Choose srgb or prophoto."),
    }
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
        if let Some(space) = self.working_space {
            if d.profile != Profile::Linear || !d.set_working_space(space) {
                bail!("Use --profile linear to choose a working space.");
            }
        }
        if let Some(enabled) = self.adaptive_tone {
            d.set_adaptive_tone(enabled);
        }
        if let Some(reduce) = self.reduce_highlight_casts {
            if !d.set_fixed_recovery(reduce) {
                if d.adaptive_tone {
                    bail!("This photo uses an older adjustment. Turn Adaptive tone off and back on before using --reduce-highlight-casts.");
                }
                bail!("Use --adaptive-tone true with --reduce-highlight-casts.");
            }
        }
        if let Some(enabled) = self.recover_fine_detail {
            d.set_edge_demosaic(enabled);
        }
        if let Some(enabled) = self.smooth_vibrance {
            if enabled && !rpe_core::develop::supports_smooth_vibrance(d) {
                bail!("Use --profile camera with --smooth-vibrance true.");
            }
            d.smooth_vibrance = enabled;
        }
        if let Some(enabled) = self.adaptive_dehaze {
            rpe_core::develop::set_spatial_dehaze(d, enabled);
        }
        d.float_sharpen = self.precision_sharpening.unwrap_or(d.float_sharpen);
        d.dng_lens_correction = self.dng_lens_correction.unwrap_or(d.dng_lens_correction);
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
    if d.profile == Profile::Linear {
        let space = if d.uses_wide_linear() {
            "ProPhoto RGB"
        } else {
            "sRGB"
        };
        println!("  Working space {space}");
    }
    for (name, enabled) in [
        ("Adaptive tone", d.adaptive_tone),
        (
            "Reduce highlight casts",
            rpe_core::develop::uses_fixed_recovery(d),
        ),
        ("Recover fine detail", d.edge_demosaic),
        (
            "Smooth Vibrance",
            d.smooth_vibrance && rpe_core::develop::supports_smooth_vibrance(d),
        ),
        ("Adaptive Dehaze", d.spatial_dehaze),
        ("Precision sharpening", d.float_sharpen),
    ] {
        if enabled {
            println!("  {name} on");
        }
    }
    if !d.dng_lens_correction {
        println!("  DNG lens correction off");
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
