use super::*;
use rpe_core::test_support::plain_v2;
use rpe_core::{Crop, Mask, MaskGeometry, Orientation, Profile, WhiteBalance};

#[test]
fn dcp_camera_tone_gets_its_own_label_unless_the_profile_changes() {
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit.set_profile(Profile::Dcp(rpe_core::dcp::ProfileId::from_sha256([7; 32])));
    let before = edit.clone();
    let mut old = before.clone();
    old.dcp_highlights = false;
    assert_eq!(
        DevelopAction::Auto.describe(&old, &edit),
        ("profile", "Applied local camera profile".into())
    );
    let mut saved = before.clone();
    saved.dcp_camera_boundary = false;
    assert_eq!(
        DevelopAction::Auto.describe(&saved, &edit),
        ("profile", "Applied local camera profile".into())
    );
    edit.dcp_camera_tone = true;
    assert_eq!(
        DevelopAction::Auto.describe(&before, &edit),
        ("dcp_camera_tone", "Camera tone on".into())
    );
    assert_eq!(
        DevelopAction::Auto.describe(&edit, &before),
        ("dcp_camera_tone", "Camera tone off".into())
    );
    let mut hue = edit.clone();
    hue.dcp_preserve_hue = true;
    assert_eq!(
        DevelopAction::Auto.describe(&edit, &hue),
        ("dcp_preserve_hue", "Preserve hue on".into())
    );
    assert_eq!(
        DevelopAction::Auto.describe(&hue, &edit),
        ("dcp_preserve_hue", "Preserve hue off".into())
    );
    let mut cleared = hue.clone();
    cleared.set_profile(Profile::Camera);
    assert_eq!(DevelopAction::Auto.describe(&hue, &cleared).0, "profile");
    assert_eq!(DevelopAction::Auto.describe(&edit, &cleared).0, "profile");
}

#[test]
fn explicit_actions_have_stable_truthful_labels() {
    let previous = DevelopSettings::default();
    let current = DevelopSettings {
        exposure: 1.0,
        ..Default::default()
    };
    let cases = [
        (DevelopAction::Crop, "crop", "Crop adjusted"),
        (DevelopAction::RotateLeft, "rotate_left", "Rotated left"),
        (DevelopAction::RotateRight, "rotate_right", "Rotated right"),
        (DevelopAction::Mirror, "mirror", "Mirrored photo"),
        (DevelopAction::Reset, "reset", "Develop settings reset"),
        (DevelopAction::Undo, "undo", "Undo"),
        (DevelopAction::Redo, "redo", "Redo"),
        (
            DevelopAction::RestoreHistory(7),
            "restore_history",
            "Restored History state",
        ),
        (
            DevelopAction::ExternalUpdate,
            "external_update",
            "Develop settings updated",
        ),
    ];
    for (action, key, label) in cases {
        assert_eq!(
            action.describe(&previous, &current),
            (key, label.to_string())
        );
    }

    assert_eq!(
        DevelopAction::Mask.describe(&previous, &current),
        ("mask", "Mask adjusted".to_string())
    );
    let with_mask = DevelopSettings {
        masks: vec![Mask::from_geometry(MaskGeometry::Brush { strokes: vec![] })],
        ..Default::default()
    };
    assert_eq!(
        DevelopAction::Mask.describe(&previous, &with_mask).1,
        "Added mask"
    );
    assert_eq!(
        DevelopAction::Mask.describe(&with_mask, &previous).1,
        "Removed mask"
    );
}

#[test]
fn float_sharpen_history_describes_both_states() {
    let mut off = DevelopSettings::default();
    plain_v2(&mut off);
    let on = DevelopSettings {
        float_sharpen: true,
        ..off.clone()
    };
    assert_eq!(
        DevelopAction::Auto.describe(&off, &on),
        ("float_sharpen", "Precision sharpening on".to_owned())
    );
    assert_eq!(
        DevelopAction::Auto.describe(&on, &off),
        ("float_sharpen", "Precision sharpening off".to_owned())
    );
}

#[test]
fn auto_labels_every_single_field_and_uses_generic_for_compound_changes() {
    type Mutator = fn(&mut DevelopSettings);
    let numeric: [(&str, Mutator); 35] = [
        ("exposure", |s| s.exposure = 1.25),
        ("contrast", |s| s.contrast = 1.0),
        ("highlights", |s| s.highlights = 1.0),
        ("shadows", |s| s.shadows = 1.0),
        ("whites", |s| s.whites = 1.0),
        ("blacks", |s| s.blacks = 1.0),
        ("vibrance", |s| s.vibrance = 1.0),
        ("smooth_vibrance", |s| s.smooth_vibrance = true),
        ("saturation", |s| s.saturation = 1.0),
        ("dehaze", |s| s.dehaze = 1.0),
        ("spatial_dehaze", |s| s.spatial_dehaze = true),
        ("color_noise_reduction", |s| s.color_nr = 1.0),
        ("luminance_noise_reduction", |s| s.luma_nr = 1.0),
        ("luminance_detail", |s| s.luma_detail = 1.0),
        ("color_detail", |s| s.color_detail = 1.0),
        ("color_smoothness", |s| s.color_smoothness = 1.0),
        ("luminance_contrast", |s| s.luma_contrast = 1.0),
        ("sharpen_amount", |s| s.sharpen.amount = 1.0),
        ("sharpen_radius", |s| s.sharpen.radius = 2.0),
        ("sharpen_detail", |s| s.sharpen.detail = 1.0),
        ("sharpen_masking", |s| s.sharpen.masking = 1.0),
        ("grade_shadows_hue", |s| s.color_grade.shadows.hue = 1.0),
        ("grade_shadows_sat", |s| s.color_grade.shadows.sat = 1.0),
        ("grade_shadows_luma", |s| s.color_grade.shadows.luma = 1.0),
        ("grade_midtones_hue", |s| s.color_grade.midtones.hue = 1.0),
        ("grade_midtones_sat", |s| s.color_grade.midtones.sat = 1.0),
        ("grade_midtones_luma", |s| s.color_grade.midtones.luma = 1.0),
        ("grade_highlights_hue", |s| {
            s.color_grade.highlights.hue = 1.0
        }),
        ("grade_highlights_sat", |s| {
            s.color_grade.highlights.sat = 1.0
        }),
        ("grade_highlights_luma", |s| {
            s.color_grade.highlights.luma = 1.0
        }),
        ("grade_global_hue", |s| s.color_grade.global.hue = 1.0),
        ("grade_global_sat", |s| s.color_grade.global.sat = 1.0),
        ("grade_global_luma", |s| s.color_grade.global.luma = 1.0),
        ("grade_blending", |s| s.color_grade.blending = 1.0),
        ("grade_balance", |s| s.color_grade.balance = 1.0),
    ];
    for (key, mutate) in numeric {
        let previous = DevelopSettings::default();
        let mut current = previous.clone();
        mutate(&mut current);
        assert_eq!(DevelopAction::Auto.describe(&previous, &current).0, key);
    }

    let previous = DevelopSettings::default();
    let profile = DevelopSettings {
        profile: Profile::Monochrome,
        ..previous.clone()
    };
    assert_eq!(
        DevelopAction::Auto.describe(&previous, &profile).0,
        "profile"
    );

    let custom = DevelopSettings {
        white_balance: WhiteBalance::Custom {
            temperature: 5_000.0,
            tint: 2.0,
        },
        ..previous.clone()
    };
    assert_eq!(
        DevelopAction::Auto.describe(&previous, &custom),
        ("white_balance", "White balance changed".to_string())
    );
    let warmer = DevelopSettings {
        white_balance: WhiteBalance::Custom {
            temperature: 5_100.0,
            tint: 2.0,
        },
        ..custom.clone()
    };
    assert_eq!(
        DevelopAction::Auto.describe(&custom, &warmer).1,
        "Temperature 5100"
    );
    let tinted = DevelopSettings {
        white_balance: WhiteBalance::Custom {
            temperature: 5_000.0,
            tint: -1.25,
        },
        ..custom.clone()
    };
    assert_eq!(
        DevelopAction::Auto.describe(&custom, &tinted).1,
        "Tint -1.25"
    );

    let crop = DevelopSettings {
        crop: Some(Crop::default()),
        ..previous.clone()
    };
    assert_eq!(DevelopAction::Auto.describe(&previous, &crop).0, "crop");
    let oriented = DevelopSettings {
        orientation: Some(Orientation::Rotate90),
        ..previous.clone()
    };
    assert_eq!(
        DevelopAction::Auto.describe(&previous, &oriented).0,
        "orientation"
    );
    let masked = DevelopSettings {
        masks: vec![Mask::from_geometry(MaskGeometry::Brush { strokes: vec![] })],
        ..previous.clone()
    };
    assert_eq!(DevelopAction::Auto.describe(&previous, &masked).0, "mask");

    let compound = DevelopSettings {
        exposure: 1.0,
        contrast: 2.0,
        ..previous.clone()
    };
    assert_eq!(
        DevelopAction::Auto.describe(&previous, &compound),
        (
            "develop_adjustments",
            "Develop adjustments changed".to_string()
        )
    );
}

#[test]
fn switching_to_v2_is_named_as_one_change() {
    let v1 = DevelopSettings::default();
    let mut v2 = v1.clone();
    v2.upgrade_process();
    for (from, to, label) in [
        (&v1, &v2, "Rendering process changed to V2"),
        (&v2, &v1, "Rendering process changed to V1"),
    ] {
        assert_eq!(
            DevelopAction::Auto.describe(from, to),
            ("process_version", label.to_owned())
        );
    }
}
