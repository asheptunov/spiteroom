//! Render pipeline — currently a **shell**. The real pixel math (demosaic,
//! color transforms, tone mapping) lands once there's a display to validate it
//! against. For now the pipeline:
//!   * declares its ordered stages and which are implemented vs. planned, so the
//!     architecture and extension points are explicit and testable, and
//!   * computes a real histogram from the decoded sensor data — genuinely
//!     useful output that needs no GUI.
//!
//! The [`Renderer`] trait is the seam a GPU/CPU backend will plug into later.

use serde::{Deserialize, Serialize};

use crate::develop::DevelopSettings;
use crate::error::Result;
use crate::raw::DecodedRaw;

/// Ordered stages of the develop pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenderStage {
    Decode,
    LevelsNormalize,
    WhiteBalance,
    Demosaic,
    ColorSpaceTransform,
    ToneAndContrast,
    ColorAdjustments,
    CropAndGeometry,
    Output,
}

impl RenderStage {
    /// The canonical pipeline order.
    pub fn pipeline() -> &'static [RenderStage] {
        use RenderStage::*;
        &[
            Decode,
            LevelsNormalize,
            WhiteBalance,
            Demosaic,
            ColorSpaceTransform,
            ToneAndContrast,
            ColorAdjustments,
            CropAndGeometry,
            Output,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StageStatus {
    /// Produces real output today.
    Implemented,
    /// Defined as an extension point; not yet doing pixel work.
    Planned,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderStep {
    pub stage: RenderStage,
    pub status: StageStatus,
    /// What this stage does / will do, optionally reflecting current settings.
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderPlan {
    pub steps: Vec<RenderStep>,
}

/// A simple luminance histogram over the raw mosaic samples, normalized against
/// the sensor's white level.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Histogram {
    pub bins: Vec<u32>,
    pub total_samples: u64,
}

impl Histogram {
    /// Build from raw samples, mapping [0, white_level] into `bin_count` buckets.
    pub fn from_samples(samples: &[u16], white_level: u32, bin_count: usize) -> Histogram {
        let bin_count = bin_count.max(1);
        let mut bins = vec![0u32; bin_count];
        let scale = white_level.max(1) as f64;
        for &s in samples {
            let mut idx = ((s as f64 / scale) * bin_count as f64) as usize;
            if idx >= bin_count {
                idx = bin_count - 1;
            }
            bins[idx] += 1;
        }
        Histogram {
            bins,
            total_samples: samples.len() as u64,
        }
    }

    /// Index of the most populated bin (the dominant tone).
    pub fn peak_bin(&self) -> usize {
        self.bins
            .iter()
            .enumerate()
            .max_by_key(|(_, &c)| c)
            .map(|(i, _)| i)
            .unwrap_or(0)
    }
}

/// Output of a (shell) render: the plan that was/would be executed plus the
/// histogram of the source data and the target dimensions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderOutput {
    pub plan: RenderPlan,
    pub histogram: Histogram,
    pub width: usize,
    pub height: usize,
}

/// The backend seam. A real CPU/GPU renderer will implement this.
pub trait Renderer {
    fn render(&self, raw: &DecodedRaw, settings: &DevelopSettings) -> Result<RenderOutput>;
}

/// Shell renderer: builds the stage plan and a real histogram, but does not yet
/// perform demosaic/color/tone pixel work.
pub struct StubRenderer {
    pub histogram_bins: usize,
}

impl Default for StubRenderer {
    fn default() -> Self {
        StubRenderer {
            histogram_bins: 256,
        }
    }
}

impl Renderer for StubRenderer {
    fn render(&self, raw: &DecodedRaw, settings: &DevelopSettings) -> Result<RenderOutput> {
        let histogram =
            Histogram::from_samples(&raw.samples, raw.metadata.white_level, self.histogram_bins);
        Ok(RenderOutput {
            plan: build_plan(settings),
            histogram,
            width: raw.width,
            height: raw.height,
        })
    }
}

/// Describe the pipeline given current settings — which stages run, which are
/// stubs, and what each would do with these adjustments.
fn build_plan(settings: &DevelopSettings) -> RenderPlan {
    use RenderStage::*;
    use StageStatus::*;

    let wb_note = match settings.white_balance {
        crate::develop::WhiteBalance::AsShot => "as-shot multipliers".to_string(),
        crate::develop::WhiteBalance::Custom { temperature, tint } => {
            format!("custom {temperature:.0}K tint {tint:+.0}")
        }
    };

    let steps = vec![
        RenderStep {
            stage: Decode,
            status: Implemented,
            note: "decode CFA mosaic from RAW".to_string(),
        },
        RenderStep {
            stage: LevelsNormalize,
            status: Implemented,
            note: "subtract black, scale to white level".to_string(),
        },
        RenderStep {
            stage: WhiteBalance,
            status: Planned,
            note: wb_note,
        },
        RenderStep {
            stage: Demosaic,
            status: Planned,
            note: "interpolate full-color RGB from mosaic".to_string(),
        },
        RenderStep {
            stage: ColorSpaceTransform,
            status: Planned,
            note: "camera native -> working color space".to_string(),
        },
        RenderStep {
            stage: ToneAndContrast,
            status: Planned,
            note: format!(
                "exposure {:+.2}EV, contrast {:+.0}, hi {:+.0}/sh {:+.0}/wh {:+.0}/bl {:+.0}",
                settings.exposure,
                settings.contrast,
                settings.highlights,
                settings.shadows,
                settings.whites,
                settings.blacks
            ),
        },
        RenderStep {
            stage: ColorAdjustments,
            status: Planned,
            note: format!(
                "vibrance {:+.0}, saturation {:+.0}",
                settings.vibrance, settings.saturation
            ),
        },
        RenderStep {
            stage: CropAndGeometry,
            status: Planned,
            note: match &settings.crop {
                Some(c) if !c.is_full_frame() => {
                    format!("crop {:.2}x{:.2} @ {:+.1}°", c.width, c.height, c.angle)
                }
                _ => "full frame".to_string(),
            },
        },
        RenderStep {
            stage: Output,
            status: Planned,
            note: "encode to display/export buffer".to_string(),
        },
    ];

    RenderPlan { steps }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn histogram_buckets_correctly() {
        // white_level 100, 8 bins => bin width 12.5.
        let samples = [0u16, 50, 99, 100, 200];
        let h = Histogram::from_samples(&samples, 100, 8);
        assert_eq!(h.total_samples, 5);
        assert_eq!(h.bins[0], 1); // 0
        assert_eq!(h.bins[4], 1); // 50 -> bin 4
                                  // 99, 100, 200 all clamp into the top bin (7).
        assert_eq!(h.bins[7], 3);
    }

    #[test]
    fn plan_marks_implemented_and_planned() {
        let plan = build_plan(&DevelopSettings::default());
        let implemented = plan
            .steps
            .iter()
            .filter(|s| s.status == StageStatus::Implemented)
            .count();
        assert_eq!(implemented, 2); // decode + levels normalize
        assert_eq!(plan.steps.len(), RenderStage::pipeline().len());
    }

    #[test]
    fn stub_renderer_produces_output_and_histogram() {
        use crate::metadata::{ImageMetadata, Orientation};
        use crate::raw::DecodedRaw;

        let metadata = ImageMetadata {
            make: "x".into(),
            model: "y".into(),
            lens: None,
            iso: None,
            shutter_speed: None,
            aperture: None,
            focal_length: None,
            captured_at: None,
            orientation: Orientation::Normal,
            width: 2,
            height: 2,
            cfa_pattern: "RGGB".into(),
            bits_per_sample: 16,
            white_level: 100,
            black_levels: vec![0.0],
            wb_coeffs: [1.0; 4],
            gps: None,
            copyright: None,
            artist: None,
        };
        let raw = DecodedRaw {
            metadata,
            width: 2,
            height: 2,
            samples: vec![0, 0, 0, 50], // unambiguous peak in bin 0
        };

        let out = StubRenderer::default()
            .render(&raw, &DevelopSettings::default())
            .unwrap();
        assert_eq!((out.width, out.height), (2, 2));
        assert_eq!(out.histogram.total_samples, 4);
        assert_eq!(out.histogram.bins.len(), 256);
        assert_eq!(out.histogram.peak_bin(), 0);
        assert_eq!(out.plan.steps.len(), RenderStage::pipeline().len());
    }
}
