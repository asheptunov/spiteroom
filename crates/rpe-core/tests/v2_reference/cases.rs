//! The edits that get a reference render.
//!
//! An edit is built from a base recipe plus a JSON patch and then saved with
//! `to_json()`, so this file compiles against every release since 0.6.0. The
//! saved JSON is whatever that release writes.
//!
//! The check reads the edits from the stored manifest, not from this list. A
//! change here affects only the references generated afterwards.

use rpe_core::{dcp::LookId, dcp::ProfileId, DevelopSettings, ProcessVersion, Profile};
use serde_json::{json, Map, Value};

pub const PROFILE_ID: [u8; 32] = [7; 32];
pub const LOOK_ID: [u8; 32] = [8; 32];

#[derive(Clone, Copy)]
pub enum Base {
    /// What upgrading a photo to V2 saves.
    V2,
    /// V2 with every optional processing flag off, as early V2 edits have.
    Bare,
    /// The original process, which shares demosaic and noise code with V2.
    V1,
    /// V2 with a local camera profile and Camera tone.
    Dcp,
    /// The same with a creative look on top.
    DcpLook,
}

pub struct Case {
    pub name: String,
    pub scene: &'static str,
    /// `full`, `fit:N`, `preview:N`, `region:x,y,w,h` or `preview-region:...`.
    pub view: &'static str,
    pub base: Base,
    pub patch: Value,
}

impl Case {
    /// The edit as this release saves it.
    pub fn saved_json(&self) -> String {
        let mut edit = DevelopSettings::default();
        match self.base {
            Base::V1 => edit.process_version = ProcessVersion::V1,
            Base::Bare => edit.process_version = ProcessVersion::V2,
            Base::V2 => {
                edit.upgrade_process();
            }
            Base::Dcp | Base::DcpLook => {
                edit.upgrade_process();
                edit.set_profile(Profile::Dcp(ProfileId::from_sha256(PROFILE_ID)));
                edit.dcp_camera_tone = true;
                if matches!(self.base, Base::DcpLook) {
                    edit.creative_look = Some(LookId::from_sha256(LOOK_ID));
                }
            }
        }
        let mut value: Value = serde_json::from_str(&edit.to_json().unwrap()).unwrap();
        let patch: &Map<String, Value> = self.patch.as_object().unwrap();
        for (key, new) in patch {
            value[key] = new.clone();
        }
        let saved = DevelopSettings::from_json(&value.to_string())
            .unwrap_or_else(|e| panic!("{}: {e}", self.name))
            .to_json()
            .unwrap();
        // Serde skips unknown keys, so catch a misspelled or unsupported one.
        let kept: Value = serde_json::from_str(&saved).unwrap();
        for (key, new) in patch {
            assert!(
                new == &json!(false) || kept.get(key).is_some(),
                "{}: {key} was not saved",
                self.name
            );
        }
        saved
    }
}

fn sharpen(amount: f32, radius: f32, detail: f32, masking: f32) -> Value {
    json!({"amount": amount, "radius": radius, "detail": detail, "masking": masking})
}

/// Two overlapping masks with local Noise, one absolute and one blended.
fn masks() -> Value {
    json!([
        {
            "components": [{"geometry":
                {"type": "linear", "start": [0.2, 0.1], "end": [0.8, 0.9]}}],
            "adjustments": {"noise": 80.0, "exposure": 0.4, "sharpness": 40.0},
        },
        {
            "components": [{"geometry": {"type": "radial",
                "center": [0.45, 0.55], "radius": [0.35, 0.4], "feather": 0.5}}],
            "adjustments": {"noise": 60.0, "blend_noise": true, "shadows": 40.0},
        },
    ])
}

/// The edits tried on every sensor scene.
fn common() -> Vec<(&'static str, Value)> {
    let off = sharpen(0.0, 1.0, 25.0, 0.0);
    vec![
        (
            "no-nr",
            json!({"color_nr": 0.0, "luma_nr": 0.0, "sharpen": off}),
        ),
        ("defaults", json!({})),
        (
            "luma-nr",
            json!({"luma_nr": 60.0, "luma_detail": 70.0, "luma_contrast": 30.0}),
        ),
        (
            "color-nr",
            json!({"color_nr": 90.0, "color_detail": 25.0, "color_smoothness": 80.0}),
        ),
        ("fine-detail", json!({"edge_demosaic": true})),
        (
            "precision-sharpen",
            json!({"float_sharpen": true, "sharpen": sharpen(110.0, 1.3, 70.0, 30.0)}),
        ),
        (
            "mix",
            json!({
                "edge_demosaic": true, "float_sharpen": true, "luma_nr": 35.0,
                "color_nr": 55.0, "sharpen": sharpen(80.0, 0.8, 40.0, 10.0),
                "exposure": 0.7, "shadows": 45.0, "highlights": -60.0,
                "vibrance": 30.0, "dehaze": 15.0,
            }),
        ),
    ]
}

pub fn cases() -> Vec<Case> {
    let mut all = Vec::new();
    let mut add = |name: String, scene, view, base, patch| {
        all.push(Case {
            name,
            scene,
            view,
            base,
            patch,
        });
    };
    for scene in ["bayer-low", "bayer-high", "xtrans-low", "xtrans-high"] {
        for (name, patch) in common() {
            add(format!("{scene}-{name}"), scene, "full", Base::V2, patch);
        }
    }
    let noisy = json!({"luma_nr": 45.0, "color_nr": 60.0});
    let fine = json!({"edge_demosaic": true, "float_sharpen": true, "luma_nr": 45.0});
    for scene in ["bayer-high", "xtrans-high"] {
        let short = &scene[..scene.len() - 5];
        for (name, view, patch) in [
            ("fit", "fit:192", noisy.clone()),
            ("preview", "preview:192", noisy.clone()),
            ("preview-small", "preview:128", fine.clone()),
            ("preview-full", "preview:0", fine.clone()),
            ("region", "region:118,70,180,130", fine.clone()),
            (
                "preview-region",
                "preview-region:118,70,180,130",
                noisy.clone(),
            ),
            (
                "crop",
                "full",
                json!({"luma_nr": 45.0, "crop":
                    {"x": 0.12, "y": 0.2, "width": 0.7, "height": 0.6, "angle": 4.0}}),
            ),
        ] {
            add(format!("{short}-{name}"), scene, view, Base::V2, patch);
        }
        for (name, before) in [("masks", true), ("masks-after-local", false)] {
            let patch = json!({"masks": masks(), "noise_before_local": before});
            add(format!("{short}-{name}"), scene, "full", Base::V2, patch);
        }
        // Per-filter flags that a 0.6.0 edit can still lack.
        for (name, patch) in [
            (
                "no-halo-guard",
                json!({"color_nr": 80.0, "smooth_halo_guard": false}),
            ),
            (
                "old-color",
                json!({"color_nr": 80.0, "smooth_color_steps": false,
                    "smooth_edge_support": false, "limit_edge_tint": false,
                    "smooth_halo_guard": false, "limit_color_spread": false}),
            ),
        ] {
            add(format!("{short}-{name}"), scene, "full", Base::V2, patch);
        }
        add(
            format!("{short}-bare-v2"),
            scene,
            "full",
            Base::Bare,
            noisy.clone(),
        );
        add(
            format!("{short}-v1"),
            scene,
            "full",
            Base::V1,
            noisy.clone(),
        );
        // AI switched on at zero strength, and a Color amount below the
        // default, each take their own branch.
        add(
            format!("{short}-ai-zero"),
            scene,
            "full",
            Base::V2,
            json!({"ai_denoise": {"enabled": true, "amount": 0.0}, "luma_nr": 40.0}),
        );
        add(
            format!("{short}-low-color"),
            scene,
            "full",
            Base::V2,
            json!({"color_nr": 10.0, "luma_nr": 40.0, "signed_luminance": true}),
        );
        for (name, view, amount, color) in [
            ("ai-full", "full", 60.0, 0.0),
            ("ai-low", "full", 20.0, 0.0),
            ("ai-color", "full", 50.0, 50.0),
            ("ai-preview", "preview:192", 50.0, 25.0),
        ] {
            let patch = json!({"ai_denoise": {"enabled": true, "amount": amount},
                "color_nr": color});
            add(format!("{short}-{name}"), scene, view, Base::V2, patch);
        }
        // Since 0.6.1, turning AI Denoise on saves the earlier Noise values and
        // blends brightness differently. 0.6.0 drops them.
        for (name, view, amount) in [
            ("ai-prior-full", "full", 60.0),
            ("ai-prior-low", "full", 20.0),
            ("ai-prior-preview", "preview:192", 50.0),
        ] {
            let patch = json!({"ai_denoise": {"enabled": true, "amount": amount,
                "prior_manual": [30.0, 25.0]}, "luma_nr": 0.0, "color_nr": 0.0});
            add(format!("{short}-{name}"), scene, view, Base::V2, patch);
        }
    }
    for (name, patch) in common() {
        if ["defaults", "color-nr", "mix"].contains(&name) {
            add(
                format!("bayer-12bit-{name}"),
                "bayer-12bit",
                "full",
                Base::V2,
                patch,
            );
        }
    }
    add(
        "camera-tone".into(),
        "bayer-high",
        "full",
        Base::Dcp,
        json!({"exposure": 0.5}),
    );
    add(
        "camera-tone-mix".into(),
        "bayer-high",
        "full",
        Base::Dcp,
        json!({"edge_demosaic": true, "float_sharpen": true, "luma_nr": 40.0,
            "color_nr": 50.0, "shadows": 40.0}),
    );
    add(
        "camera-tone-look".into(),
        "bayer-high",
        "full",
        Base::DcpLook,
        json!({}),
    );
    all
}
