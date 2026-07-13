//! Non-destructive edit model. [`DevelopSettings`] is a pure, serializable
//! description of adjustments. It never touches pixels itself — the render
//! pipeline interprets it. Every field defaults to an identity (no-op) value —
//! except [`Sharpen`], whose default is Lightroom's capture sharpening — so a
//! freshly imported photo has `DevelopSettings::default()` applied.

use serde::{Deserialize, Serialize};

use crate::metadata::Orientation;

/// Current schema version, bumped when the serialized shape changes so old
/// catalogs can be migrated.
pub const DEVELOP_SCHEMA_VERSION: u32 = 1;

/// White balance treatment.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum WhiteBalance {
    /// Use the camera's as-shot multipliers (the default).
    #[default]
    AsShot,
    /// Explicit color temperature (Kelvin) and tint (green/magenta, -150..150).
    Custom { temperature: f32, tint: f32 },
}

/// Neutral daylight seed for a Custom white balance derived from As-shot — used
/// when one axis is set while the other is unspecified (matches editors that
/// seed Custom from a sensible default rather than from nothing).
pub const CUSTOM_WB_SEED: (f32, f32) = (5500.0, 0.0);

impl WhiteBalance {
    /// This WB as `(temperature, tint)`, seeding from [`CUSTOM_WB_SEED`] when
    /// currently As-shot.
    pub fn custom_components(self) -> (f32, f32) {
        match self {
            WhiteBalance::Custom { temperature, tint } => (temperature, tint),
            WhiteBalance::AsShot => CUSTOM_WB_SEED,
        }
    }

    /// Switch to Custom with the temperature replaced (tint preserved/seeded).
    pub fn with_temperature(self, temperature: f32) -> WhiteBalance {
        let (_, tint) = self.custom_components();
        WhiteBalance::Custom { temperature, tint }
    }

    /// Switch to Custom with the tint replaced (temperature preserved/seeded).
    pub fn with_tint(self, tint: f32) -> WhiteBalance {
        let (temperature, _) = self.custom_components();
        WhiteBalance::Custom { temperature, tint }
    }
}

/// The base render profile — the "look" every other adjustment sits on top of
/// (Lightroom's Profile picker). Real per-camera profiles (DCP / look tables,
/// #18) become further entries here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    /// The camera-matched base look: baseline exposure + base tone curve.
    #[default]
    Camera,
    /// Black & white: the camera base look with a fitted channel-mixer
    /// grayscale conversion (Lightroom's Adobe Monochrome analogue).
    Monochrome,
    /// No base look — the bare scene-linear→sRGB render. A flat starting
    /// point, and an honest view of the sensor data.
    Linear,
}

impl Profile {
    /// Every profile, in display order — drives the GUI dropdown and the parse
    /// error hint, so new entries are automatically listed everywhere.
    pub const ALL: [Profile; 3] = [Profile::Camera, Profile::Monochrome, Profile::Linear];

    /// Canonical lowercase name: the serde wire form (must match
    /// `rename_all = "snake_case"` above) and the CLI parse/print form.
    pub fn name(self) -> &'static str {
        match self {
            Profile::Camera => "camera",
            Profile::Monochrome => "monochrome",
            Profile::Linear => "linear",
        }
    }
}

impl std::str::FromStr for Profile {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        Profile::ALL
            .into_iter()
            .find(|p| p.name() == s)
            .ok_or_else(|| {
                let names: Vec<_> = Profile::ALL.iter().map(|p| p.name()).collect();
                format!("unknown profile '{s}' (use {})", names.join("|"))
            })
    }
}

impl std::fmt::Display for Profile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Detail-panel sharpening (Lightroom's Detail panel). `radius` is in
/// **full-resolution pixels**: renders at reduced resolution scale it down, so
/// a fit-view preview shows sharpening subtly while 1:1 shows the full effect
/// (as Lightroom does).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Sharpen {
    /// Overall strength, 0..=150; 0 disables the pass entirely.
    pub amount: f32,
    /// Unsharp-mask radius (Gaussian sigma), 0.5..=3.0 full-res pixels.
    pub radius: f32,
    /// High-frequency emphasis, 0..=100: low compresses strong edges (halo
    /// suppression), high boosts fine texture toward the raw high-pass.
    pub detail: f32,
    /// Edge-mask threshold, 0..=100: 0 sharpens everywhere; higher restricts
    /// sharpening to increasingly strong edges.
    pub masking: f32,
}

impl Default for Sharpen {
    /// Lightroom's raw-file Detail defaults (amount 40, radius 1.0, detail 25,
    /// masking 0) — the capture sharpening every raw receives by default.
    fn default() -> Self {
        Sharpen {
            amount: 40.0,
            radius: 1.0,
            detail: 25.0,
            masking: 0.0,
        }
    }
}

/// A crop rectangle in normalized [0,1] coordinates relative to the oriented
/// image, plus a straightening angle in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub angle: f32,
}

impl Default for Crop {
    fn default() -> Self {
        Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            angle: 0.0,
        }
    }
}

impl Crop {
    /// Whether this crop is the full-frame, unrotated identity.
    pub fn is_full_frame(&self) -> bool {
        *self == Crop::default()
    }
}

/// The complete set of develop adjustments for one photo (or virtual copy).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DevelopSettings {
    pub version: u32,

    /// Base look (`#[serde(default)]` so catalogs predating the field load as
    /// [`Profile::Camera`] without a schema bump).
    #[serde(default)]
    pub profile: Profile,

    pub white_balance: WhiteBalance,

    /// Exposure in stops (EV), default 0.0.
    pub exposure: f32,
    /// Contrast, -100..=100.
    pub contrast: f32,
    /// Tone region adjustments, each -100..=100.
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,

    /// Color, each -100..=100.
    pub vibrance: f32,
    pub saturation: f32,

    /// Dehaze, -100..=100 (+ cuts haze, − adds it). `#[serde(default)]` so
    /// catalogs predating the field load as 0.
    #[serde(default)]
    pub dehaze: f32,

    /// Detail-panel sharpening. `#[serde(default)]` so catalogs predating the
    /// field load with the Lightroom capture-sharpening defaults.
    #[serde(default)]
    pub sharpen: Sharpen,

    /// Geometry. `None` crop means full frame; orientation override rotates on
    /// top of the EXIF orientation (e.g. user-applied 90° turns).
    pub crop: Option<Crop>,
    pub orientation: Option<Orientation>,
}

impl Default for DevelopSettings {
    fn default() -> Self {
        DevelopSettings {
            version: DEVELOP_SCHEMA_VERSION,
            profile: Profile::default(),
            white_balance: WhiteBalance::default(),
            exposure: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
            vibrance: 0.0,
            saturation: 0.0,
            dehaze: 0.0,
            sharpen: Sharpen::default(),
            crop: None,
            orientation: None,
        }
    }
}

impl DevelopSettings {
    /// True when no adjustment has been made (settings equal the default).
    pub fn is_identity(&self) -> bool {
        *self == DevelopSettings::default()
    }

    /// Reset to defaults (clears all edits).
    pub fn reset(&mut self) {
        *self = DevelopSettings::default();
    }

    /// Set one numeric develop control by name — the single name→field map
    /// shared by the CLI's `--set` and the Lightroom sweep table, so a new
    /// slider can't reach one consumer and silently miss the other. Returns
    /// `false` for unknown names (callers pick their own error policy).
    pub fn set_slider(&mut self, name: &str, v: f32) -> bool {
        match name {
            "exposure" => self.exposure = v,
            "contrast" => self.contrast = v,
            "highlights" => self.highlights = v,
            "shadows" => self.shadows = v,
            "whites" => self.whites = v,
            "blacks" => self.blacks = v,
            "vibrance" => self.vibrance = v,
            "saturation" => self.saturation = v,
            "dehaze" => self.dehaze = v,
            "sharpen_amount" => self.sharpen.amount = v,
            "sharpen_radius" => self.sharpen.radius = v,
            "sharpen_detail" => self.sharpen.detail = v,
            "sharpen_masking" => self.sharpen.masking = v,
            "temperature" => self.white_balance = self.white_balance.with_temperature(v),
            "tint" => self.white_balance = self.white_balance.with_tint(v),
            _ => return false,
        }
        true
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_identity() {
        assert!(DevelopSettings::default().is_identity());
    }

    #[test]
    fn set_slider_reaches_every_control_and_rejects_unknown() {
        let mut s = DevelopSettings::default();
        for name in [
            "exposure",
            "contrast",
            "highlights",
            "shadows",
            "whites",
            "blacks",
            "vibrance",
            "saturation",
            "dehaze",
        ] {
            assert!(s.set_slider(name, 42.0), "unknown slider '{name}'");
        }
        assert_eq!(
            [
                s.exposure,
                s.contrast,
                s.highlights,
                s.shadows,
                s.whites,
                s.blacks,
                s.vibrance,
                s.saturation,
                s.dehaze
            ],
            [42.0; 9]
        );
        for name in [
            "sharpen_amount",
            "sharpen_radius",
            "sharpen_detail",
            "sharpen_masking",
        ] {
            assert!(s.set_slider(name, 7.0), "unknown slider '{name}'");
        }
        assert_eq!(
            (
                s.sharpen.amount,
                s.sharpen.radius,
                s.sharpen.detail,
                s.sharpen.masking
            ),
            (7.0, 7.0, 7.0, 7.0)
        );
        assert!(s.set_slider("temperature", 6500.0) && s.set_slider("tint", 12.0));
        assert_eq!(
            s.white_balance,
            WhiteBalance::Custom {
                temperature: 6500.0,
                tint: 12.0
            }
        );
        assert!(!s.set_slider("bogus", 1.0));
    }

    #[test]
    fn wb_helpers_seed_and_preserve_axes() {
        // From As-shot, setting one axis seeds the other from CUSTOM_WB_SEED.
        assert_eq!(
            WhiteBalance::AsShot.with_temperature(6000.0),
            WhiteBalance::Custom {
                temperature: 6000.0,
                tint: CUSTOM_WB_SEED.1,
            }
        );
        // From Custom, setting one axis preserves the other.
        let wb = WhiteBalance::Custom {
            temperature: 4800.0,
            tint: 12.0,
        };
        assert_eq!(
            wb.with_tint(-5.0),
            WhiteBalance::Custom {
                temperature: 4800.0,
                tint: -5.0,
            }
        );
    }

    #[test]
    fn profile_parses_displays_and_defaults_in_old_json() {
        // Every profile round-trips through its name (CLI `--set profile=` /
        // `--profile` path), and the serde wire name — maintained separately in
        // `rename_all` — stays in lock-step with `name()`.
        for p in Profile::ALL {
            assert_eq!(p.name().parse::<Profile>(), Ok(p));
            assert_eq!(serde_json::to_string(&p).unwrap(), format!("\"{p}\""));
        }
        assert_eq!(" Linear ".parse::<Profile>(), Ok(Profile::Linear));
        assert!("velvia".parse::<Profile>().is_err());

        // Catalogs serialized before the field existed load as Camera.
        let old = DevelopSettings::default().to_json().unwrap();
        let old = old.replace("\"profile\":\"camera\",", "");
        assert!(!old.contains("profile"), "field should be stripped: {old}");
        let back = DevelopSettings::from_json(&old).unwrap();
        assert_eq!(back.profile, Profile::Camera);
        assert!(back.is_identity());
    }

    #[test]
    fn sharpen_defaults_to_lr_capture_sharpening_in_old_json() {
        // The committed defaults are Lightroom's raw-file Detail defaults…
        let d = Sharpen::default();
        assert_eq!(
            (d.amount, d.radius, d.detail, d.masking),
            (40.0, 1.0, 25.0, 0.0)
        );

        // …and catalogs serialized before the field existed load those same
        // defaults (not zeros), so old photos pick up capture sharpening too.
        let json = DevelopSettings::default().to_json().unwrap();
        let stripped = strip_sharpen_object(&json);
        assert!(
            !stripped.contains("sharpen"),
            "field should be stripped: {stripped}"
        );
        let back = DevelopSettings::from_json(&stripped).unwrap();
        assert_eq!(back.sharpen, Sharpen::default());
        assert!(back.is_identity());
    }

    /// Remove the serialized `"sharpen":{…}` object from a settings JSON.
    fn strip_sharpen_object(json: &str) -> String {
        let start = json.find("\"sharpen\":").expect("sharpen serialized");
        let open = json[start..].find('{').unwrap() + start;
        let close = json[open..].find('}').unwrap() + open;
        // Also drop the trailing comma after the object.
        let mut out = String::new();
        out.push_str(&json[..start]);
        let rest = &json[close + 1..];
        out.push_str(rest.strip_prefix(',').unwrap_or(rest));
        out
    }

    #[test]
    fn edited_is_not_identity() {
        let mut d = DevelopSettings {
            exposure: 0.5,
            ..Default::default()
        };
        assert!(!d.is_identity());
        d.reset();
        assert!(d.is_identity());
    }

    #[test]
    fn json_roundtrip_including_custom_wb() {
        let d = DevelopSettings {
            white_balance: WhiteBalance::Custom {
                temperature: 6200.0,
                tint: 8.0,
            },
            contrast: -15.0,
            crop: Some(Crop {
                x: 0.1,
                y: 0.1,
                width: 0.8,
                height: 0.8,
                angle: 1.5,
            }),
            orientation: Some(Orientation::Rotate90),
            ..Default::default()
        };
        let json = d.to_json().unwrap();
        let back = DevelopSettings::from_json(&json).unwrap();
        assert_eq!(d, back);
    }
}
