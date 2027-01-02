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
        }
    }

    pub fn range(self) -> RangeInclusive<f32> {
        match self {
            Self::Exposure => -5.0..=5.0,
            Self::Temperature => 2000.0..=50000.0,
            Self::Tint => -150.0..=150.0,
            _ => -100.0..=100.0,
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
