//! Parameter specifications shared by the desktop and tablet Develop controls.
use super::DevelopSettings;
use std::ops::RangeInclusive;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adjustment {
    Exposure,
    Contrast,
    Highlights,
    Shadows,
    Whites,
    Blacks,
    Temperature,
    Tint,
    Vibrance,
    Saturation,
    Dehaze,
    SharpenAmount,
    SharpenRadius,
    SharpenDetail,
    SharpenMasking,
    ColorNoise,
    ColorDetail,
    ColorSmoothness,
    LuminanceNoise,
    LuminanceDetail,
    LuminanceContrast,
}

impl Adjustment {
    pub const LIGHT: [Self; 6] = [
        Self::Exposure,
        Self::Contrast,
        Self::Highlights,
        Self::Shadows,
        Self::Whites,
        Self::Blacks,
    ];
    pub const COLOR: [Self; 5] = [
        Self::Temperature,
        Self::Tint,
        Self::Vibrance,
        Self::Saturation,
        Self::Dehaze,
    ];

    pub const SHARPEN: [Self; 4] = [
        Self::SharpenAmount,
        Self::SharpenRadius,
        Self::SharpenDetail,
        Self::SharpenMasking,
    ];
    pub const NOISE: [Self; 6] = [
        Self::ColorNoise,
        Self::ColorDetail,
        Self::ColorSmoothness,
        Self::LuminanceNoise,
        Self::LuminanceDetail,
        Self::LuminanceContrast,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Exposure => "Exposure",
            Self::Contrast => "Contrast",
            Self::Highlights => "Highlights",
            Self::Shadows => "Shadows",
            Self::Whites => "Whites",
            Self::Blacks => "Blacks",
            Self::Temperature => "Temp (K)",
            Self::Tint => "Tint",
            Self::Vibrance => "Vibrance",
            Self::Saturation => "Saturation",
            Self::Dehaze => "Dehaze",
            Self::SharpenAmount => "Amount",
            Self::SharpenRadius => "Radius",
            Self::SharpenDetail => "Detail",
            Self::SharpenMasking => "Masking",
            Self::ColorNoise => "Color",
            Self::ColorDetail => "Color Detail",
            Self::ColorSmoothness => "Color Smoothness",
            Self::LuminanceNoise => "Luminance",
            Self::LuminanceDetail => "Luminance Detail",
            Self::LuminanceContrast => "Luminance Contrast",
        }
    }

    pub fn range(self) -> RangeInclusive<f32> {
        match self {
            Self::Exposure => -5.0..=5.0,
            Self::Temperature => 2000.0..=50000.0,
            Self::Tint => -150.0..=150.0,
            Self::SharpenAmount => 0.0..=150.0,
            Self::SharpenRadius => 0.5..=3.0,
            Self::SharpenDetail => 0.0..=100.0,
            Self::SharpenMasking => 0.0..=100.0,
            Self::ColorNoise => 0.0..=100.0,
            Self::ColorDetail => 0.0..=100.0,
            Self::ColorSmoothness => 0.0..=100.0,
            Self::LuminanceNoise => 0.0..=100.0,
            Self::LuminanceDetail => 0.0..=100.0,
            Self::LuminanceContrast => 0.0..=100.0,
            _ => -100.0..=100.0,
        }
    }

    pub fn available(self, settings: &DevelopSettings) -> bool {
        match self {
            Self::ColorDetail | Self::ColorSmoothness => {
                settings.process_version == super::ProcessVersion::V2
            }
            Self::LuminanceDetail | Self::LuminanceContrast => {
                settings.process_version == super::ProcessVersion::V2
            }
            _ => true,
        }
    }

    pub fn enabled(self, settings: &DevelopSettings) -> bool {
        match self {
            Self::ColorDetail | Self::ColorSmoothness => settings.color_nr > 0.0,
            Self::LuminanceDetail | Self::LuminanceContrast => settings.luma_nr > 0.0,
            _ => true,
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Exposure => "Overall brightness in stops.",
            Self::Contrast => "Spread between midtone highlights and shadows.",
            Self::Highlights => "Recovers or darkens the brightest tones.",
            Self::Shadows => "Lifts or deepens the darkest tones.",
            Self::Whites => "Sets the white clipping point.",
            Self::Blacks => "Sets the black clipping point.",
            Self::Temperature => "White balance color temperature in Kelvin.",
            Self::Tint => "Green to magenta white balance shift.",
            Self::Vibrance => "Boosts muted colors while protecting skin tones.",
            Self::Saturation => "Boosts all colors' intensity equally.",
            Self::Dehaze => "Cuts atmospheric haze and adds local contrast.",
            Self::SharpenAmount => "Controls sharpening strength.",
            Self::SharpenRadius => "Sets the size of sharpened edge detail in pixels.",
            Self::SharpenDetail => "Controls sharpening of fine texture and edges.",
            Self::SharpenMasking => "Limits sharpening to edges, protecting flat areas.",
            Self::ColorNoise => "Reduces colored speckle. Best judged at 100% zoom.",
            Self::ColorDetail => {
                "Keeps fine color edges distinct. Higher values can leave more speckles."
            }
            Self::ColorSmoothness => "Smooths larger patches of uneven color.",
            Self::LuminanceNoise => "Smooths brightness grain. Best judged at 100% zoom.",
            Self::LuminanceDetail => "Keeps fine texture as you reduce noise.",
            Self::LuminanceContrast => "Preserves broader changes in brightness.",
        }
    }

    pub fn value(self, settings: &DevelopSettings, as_shot: (f32, f32)) -> f32 {
        let (temperature, tint) = match settings.white_balance {
            super::WhiteBalance::AsShot => as_shot,
            super::WhiteBalance::Custom { temperature, tint } => (temperature, tint),
        };
        match self {
            Self::Exposure => settings.exposure,
            Self::Contrast => settings.contrast,
            Self::Highlights => settings.highlights,
            Self::Shadows => settings.shadows,
            Self::Whites => settings.whites,
            Self::Blacks => settings.blacks,
            Self::Temperature => temperature,
            Self::Tint => tint,
            Self::Vibrance => settings.vibrance,
            Self::Saturation => settings.saturation,
            Self::Dehaze => settings.dehaze,
            Self::SharpenAmount => settings.sharpen.amount,
            Self::SharpenRadius => settings.sharpen.radius,
            Self::SharpenDetail => settings.sharpen.detail,
            Self::SharpenMasking => settings.sharpen.masking,
            Self::ColorNoise => settings.color_nr,
            Self::ColorDetail => settings.color_detail,
            Self::ColorSmoothness => settings.color_smoothness,
            Self::LuminanceNoise => settings.luma_nr,
            Self::LuminanceDetail => settings.luma_detail,
            Self::LuminanceContrast => settings.luma_contrast,
        }
    }

    pub fn set(self, settings: &mut DevelopSettings, value: f32, as_shot: (f32, f32)) {
        match self {
            Self::Exposure => settings.exposure = value,
            Self::Contrast => settings.contrast = value,
            Self::Highlights => settings.highlights = value,
            Self::Shadows => settings.shadows = value,
            Self::Whites => settings.whites = value,
            Self::Blacks => settings.blacks = value,
            Self::Temperature | Self::Tint => {
                let temperature = Self::Temperature.value(settings, as_shot);
                let tint = Self::Tint.value(settings, as_shot);
                settings.white_balance = super::WhiteBalance::Custom {
                    temperature: if self == Self::Temperature {
                        value
                    } else {
                        temperature
                    },
                    tint: if self == Self::Tint { value } else { tint },
                };
            }
            Self::Vibrance => settings.vibrance = value,
            Self::Saturation => settings.saturation = value,
            Self::Dehaze => settings.dehaze = value,
            Self::SharpenAmount => settings.sharpen.amount = value,
            Self::SharpenRadius => settings.sharpen.radius = value,
            Self::SharpenDetail => settings.sharpen.detail = value,
            Self::SharpenMasking => settings.sharpen.masking = value,
            Self::ColorNoise => {
                settings.color_nr = value;
                settings.mark_color_nr_edit();
            }
            Self::ColorDetail => {
                settings.color_detail = value;
                settings.mark_color_nr_edit();
            }
            Self::ColorSmoothness => {
                settings.color_smoothness = value;
                settings.mark_color_nr_edit();
            }
            Self::LuminanceNoise => {
                settings.luma_nr = value;
                settings.mark_luma_nr_edit();
            }
            Self::LuminanceDetail => {
                settings.luma_detail = value;
                settings.mark_luma_nr_edit();
            }
            Self::LuminanceContrast => {
                settings.luma_contrast = value;
                settings.mark_luma_nr_edit();
            }
        }
    }
}

impl crate::DecodedRaw {
    /// Calibrated as-shot label for the built-in profile used by the edit.
    pub fn as_shot_wb_label(&self, settings: &crate::DevelopSettings) -> (f32, f32) {
        let estimate = if crate::develop::uses_builtin_short_neutral(settings) {
            self.as_shot_estimate
                .short_white
                .as_ref()
                .map(|white| white.estimate)
        } else {
            None
        };
        let (temperature, tint) = estimate.unwrap_or_else(|| self.as_shot_temp_tint());
        crate::Calibration::default().as_shot_wb_label(temperature, tint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_tuning_availability_matches_version_and_amount() {
        let mut edit = DevelopSettings::default();
        for kind in [
            Adjustment::ColorDetail,
            Adjustment::ColorSmoothness,
            Adjustment::LuminanceDetail,
            Adjustment::LuminanceContrast,
        ] {
            assert!(!kind.available(&edit));
        }
        edit.upgrade_process();
        for (amount, tuning) in [
            (
                Adjustment::ColorNoise,
                [Adjustment::ColorDetail, Adjustment::ColorSmoothness],
            ),
            (
                Adjustment::LuminanceNoise,
                [Adjustment::LuminanceDetail, Adjustment::LuminanceContrast],
            ),
        ] {
            amount.set(&mut edit, 0.0, (0.0, 0.0));
            for kind in tuning {
                assert!(kind.available(&edit));
                assert!(!kind.enabled(&edit));
            }
            amount.set(&mut edit, 25.0, (0.0, 0.0));
            assert!(tuning.into_iter().all(|kind| kind.enabled(&edit)));
        }
    }

    #[test]
    fn detail_adjustments_preserve_fractional_values_and_noise_revisions() {
        let mut edit = DevelopSettings::default();
        edit.upgrade_process();
        let mut expected = edit.clone();
        for (kind, value) in [
            (Adjustment::SharpenAmount, 75.0),
            (Adjustment::SharpenRadius, 1.7),
            (Adjustment::SharpenDetail, 35.0),
            (Adjustment::SharpenMasking, 45.0),
            (Adjustment::ColorNoise, 45.0),
            (Adjustment::ColorDetail, 70.0),
            (Adjustment::ColorSmoothness, 60.0),
            (Adjustment::LuminanceNoise, 35.0),
            (Adjustment::LuminanceDetail, 65.0),
            (Adjustment::LuminanceContrast, 30.0),
        ] {
            assert!(kind.range().contains(&value));
            kind.set(&mut edit, value, (5500.0, 0.0));
            assert_eq!(kind.value(&edit, (5500.0, 0.0)), value);
        }
        expected.sharpen.amount = 75.0;
        expected.sharpen.radius = 1.7;
        expected.sharpen.detail = 35.0;
        expected.sharpen.masking = 45.0;
        expected.color_nr = 45.0;
        expected.color_detail = 70.0;
        expected.color_smoothness = 60.0;
        expected.luma_nr = 35.0;
        expected.luma_detail = 65.0;
        expected.luma_contrast = 30.0;
        expected.mark_color_nr_edit();
        expected.mark_luma_nr_edit();
        assert_eq!(edit, expected);
        assert_eq!(
            DevelopSettings::from_json(&edit.to_json().unwrap()).unwrap(),
            edit
        );
    }
}
