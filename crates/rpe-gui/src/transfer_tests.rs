use super::*;
use rpe_core::test_support::{plain_v2, saved_in_v2_0};

#[test]
fn smooth_vibrance_follows_its_own_adjustment_on_paste() {
    let mut source = DevelopSettings::default();
    saved_in_v2_0(&mut source);
    source.smooth_vibrance = true;
    source.vibrance = 30.;
    let mut mask = rpe_core::Mask::from_geometry(rpe_core::MaskGeometry::Linear {
        start: [0., 0.],
        end: [1., 1.],
    });
    mask.adjustments.vibrance = 70.;
    mask.adjustments.smooth_vibrance = true;
    source.masks.push(mask);
    let paste = |name: &str, dest: &mut DevelopSettings| {
        Recipe {
            source: Arc::new(source.clone()),
            selected: 1 << LABELS.iter().position(|&s| s == name).unwrap(),
        }
        .apply(dest);
    };
    let mut dest = DevelopSettings::default();
    paste("Vibrance", &mut dest);
    paste("Masks and local edits", &mut dest);
    assert!(!dest.smooth_vibrance && !dest.masks[0].adjustments.smooth_vibrance);
    assert_eq!(
        (dest.vibrance, dest.masks[0].adjustments.vibrance),
        (30., 70.)
    );
    saved_in_v2_0(&mut dest);
    paste("Masks and local edits", &mut dest);
    assert!(!dest.smooth_vibrance && dest.masks[0].adjustments.smooth_vibrance);
    paste("Vibrance", &mut dest);
    assert_eq!(dest, source);
}

#[test]
fn a_paste_keeps_the_v2_version_of_the_destination() {
    use rpe_core::{develop::set_ai_denoise, V2Minor};
    let mut new = DevelopSettings::default();
    new.upgrade_process();
    new.luma_nr = 40.;
    set_ai_denoise(&mut new, true);
    let mut old = DevelopSettings::default();
    old.upgrade_process();
    old.v2_minor = V2Minor::V2_0;
    let everything = (1 << LABELS.len()) - 1;
    for (from, to) in [(&new, &old), (&old, &new)] {
        let mut dest = to.clone();
        Recipe {
            source: Arc::new(from.clone()),
            selected: everything,
        }
        .apply(&mut dest);
        assert_eq!(dest.v2_minor, to.v2_minor);
        assert_eq!(dest.ai_denoise.enabled, from.ai_denoise.enabled);
        // V2.0 has no separate brightness blend.
        assert!(!dest.ai_denoise.separate_chroma());
        assert_eq!(dest.luma_nr, if from.ai_denoise.enabled { 40. } else { 0. });
    }
}

#[test]
fn profile_paste_copies_the_selected_highlight_mapping() {
    let mut source = DevelopSettings::default();
    source.upgrade_process();
    let mut dest = source.clone();
    source.set_profile(rpe_core::Profile::Dcp(
        rpe_core::dcp::ProfileId::from_sha256([7; 32]),
    ));
    source.creative_look = Some(rpe_core::dcp::LookId::from_sha256([9; 32]));
    source.dcp_camera_tone = true;
    assert!(source.dcp_highlights && source.dcp_camera_boundary);
    for (highlights, boundary) in [(true, true), (true, false), (false, false)] {
        source.dcp_highlights = highlights;
        source.dcp_camera_boundary = boundary;
        Recipe {
            source: Arc::new(source.clone()),
            selected: 1 << LABELS.iter().position(|name| *name == "Profile").unwrap(),
        }
        .apply(&mut dest);
        assert_eq!(dest, source);
    }
}

#[test]
fn copying_dehaze_preserves_its_response_only_between_v2_edits() {
    let mut current = DevelopSettings::default();
    saved_in_v2_0(&mut current);
    rpe_core::develop::set_spatial_dehaze(&mut current, true);
    let paste = |from: &DevelopSettings, to: &mut DevelopSettings| {
        Recipe {
            source: Arc::new(from.clone()),
            selected: 1 << LABELS.iter().position(|name| *name == "Dehaze").unwrap(),
        }
        .apply(to);
    };
    let mut dst = DevelopSettings::default();
    paste(&current, &mut dst);
    assert!(!dst.spatial_dehaze && !dst.scene_haze && !dst.scene_dehaze);
    saved_in_v2_0(&mut dst);
    paste(&current, &mut dst);
    assert_eq!(dst, current);
    assert!(dst.scene_dehaze);
    current.scene_dehaze = false;
    paste(&current, &mut dst);
    assert_eq!(dst, current);
    current.scene_haze = false;
    paste(&current, &mut dst);
    assert_eq!(dst, current);
}

#[test]
fn edge_demosaic_pastes_only_between_v2_versions() {
    let mut source = DevelopSettings::default();
    saved_in_v2_0(&mut source);
    source.edge_demosaic = true;
    let mut recipe = Recipe {
        source: Arc::new(source),
        selected: 0,
    };
    recipe.selected = recipe.changed();
    assert_eq!(
        recipe.selected,
        1 << LABELS
            .iter()
            .position(|&s| s == "Recover fine detail")
            .unwrap()
    );
    let mut dst = DevelopSettings::default();
    recipe.apply(&mut dst);
    assert!(!dst.edge_demosaic);
    assert!(!dst.signed_color_guide);
    assert!(!dst.align_xtrans_color);
    assert!(!dst.match_xtrans_preview);
    saved_in_v2_0(&mut dst);
    dst.signed_color_guide = false;
    dst.align_xtrans_color = false;
    dst.match_xtrans_preview = false;
    recipe.apply(&mut dst);
    assert!(dst.uses_edge_demosaic());
    assert!(dst.signed_color_guide);
    assert!(dst.align_xtrans_color);
    assert!(dst.match_xtrans_preview);
    recipe.source = Arc::new(DevelopSettings::default());
    recipe.apply(&mut dst);
    assert!(dst.uses_edge_demosaic());
}

#[test]
fn working_space_travels_with_profile_and_never_upgrades_v1() {
    use rpe_core::color::WorkingSpace;
    let mut source = DevelopSettings::default();
    source.upgrade_process();
    source.set_profile(Profile::Linear);
    assert!(source.set_working_space(WorkingSpace::LinearProPhoto));
    let mut recipe = Recipe {
        source: Arc::new(source),
        selected: 1,
    };
    assert_eq!(recipe.changed(), recipe.selected);
    let mut dst = DevelopSettings::default();
    recipe.apply(&mut dst);
    assert_eq!(dst.profile, Profile::Linear);
    assert_eq!(dst.working_space, WorkingSpace::LinearSrgb);
    assert!(dst.upgrade_process());
    recipe.apply(&mut dst);
    assert!(dst.uses_wide_linear());
    assert_eq!(dst.version, 2);
    recipe.source = Arc::new(DevelopSettings::default());
    recipe.selected = !1;
    recipe.apply(&mut dst);
    assert!(dst.uses_wide_linear());
    recipe.selected = 1;
    recipe.apply(&mut dst);
    assert_eq!(dst.profile, Profile::Camera);
    assert_eq!(dst.working_space, WorkingSpace::LinearSrgb);
    assert_eq!(dst.version, 1);
    assert!(dst.smooth_camera_highlights);
    assert!(dst.smooth_linear_highlights);
    assert!(dst.bounded_sharpen);
    assert!(dst.smooth_low_bit_edges);
    assert!(dst.sharpen_before_output);
    assert!(dst.normalize_short_neutral);
    assert!(dst.profile_xy_white);
}

#[test]
fn float_sharpen_pastes_with_sharpening_only_between_v2_photos() {
    let mut source = DevelopSettings::default();
    saved_in_v2_0(&mut source);
    source.float_sharpen = true;
    let mut recipe = Recipe {
        source: Arc::new(source),
        selected: 0,
    };
    let sharpening = 1 << LABELS.iter().position(|&s| s == "Sharpening").unwrap();
    assert_eq!(recipe.changed(), sharpening);
    recipe.selected = sharpening;
    let mut dst = DevelopSettings::default();
    recipe.apply(&mut dst);
    assert!(!dst.float_sharpen);
    saved_in_v2_0(&mut dst);
    dst.bounded_sharpen = false;
    dst.smooth_low_bit_edges = false;
    dst.sharpen_before_output = false;
    recipe.apply(&mut dst);
    assert!(!dst.bounded_sharpen);
    assert!(!dst.smooth_low_bit_edges);
    assert!(!dst.sharpen_before_output);
    assert!(dst.uses_float_sharpen());
    let mut legacy = DevelopSettings::default();
    legacy.sharpen.amount = 85.;
    recipe.source = Arc::new(legacy);
    recipe.apply(&mut dst);
    assert!(dst.uses_float_sharpen());
    assert_eq!(dst.sharpen.amount, 85.);
    recipe.source = Arc::new(DevelopSettings {
        process_version: rpe_core::ProcessVersion::V2,
        ..Default::default()
    });
    recipe.apply(&mut dst);
    assert!(!dst.float_sharpen);
}

#[test]
fn manual_noise_pastes_tuning_only_between_v2_photos() {
    let mut source = DevelopSettings::default();
    source.upgrade_process();
    source.luma_nr = 65.;
    source.luma_detail = 81.;
    source.luma_contrast = 25.;
    source.color_detail = 67.;
    source.color_smoothness = 22.;
    let mut recipe = Recipe {
        source: Arc::new(source),
        selected: 0,
    };
    recipe.selected = recipe.changed();
    let mut dst = DevelopSettings::default();
    recipe.apply(&mut dst);
    assert_eq!(
        (dst.luma_nr, dst.luma_detail, dst.luma_contrast),
        (65., 50., 0.)
    );
    assert!(dst.upgrade_process());
    assert_eq!((dst.color_detail, dst.color_smoothness), (50., 50.));
    dst.protect_color_fringes = false;
    assert!(dst.limit_color_spread);
    assert!(dst.smooth_color_steps);
    assert!(dst.limit_edge_tint);
    assert!(dst.smooth_halo_guard);
    dst.limit_color_spread = false;
    dst.smooth_color_steps = false;
    dst.limit_edge_tint = false;
    dst.smooth_halo_guard = false;
    dst.preserve_point_colors = false;
    dst.signed_color_guide = false;
    dst.align_xtrans_color = false;
    dst.smooth_mottling = false;
    dst.smooth_bayer_shadows = false;
    dst.signed_luminance = false;
    dst.match_xtrans_preview = false;
    recipe.apply(&mut dst);
    assert!(dst.protect_color_fringes);
    assert!(!dst.limit_color_spread);
    assert!(!dst.smooth_color_steps);
    assert!(!dst.limit_edge_tint);
    assert!(!dst.smooth_halo_guard);
    assert!(dst.preserve_point_colors);
    assert!(dst.signed_color_guide);
    assert!(dst.align_xtrans_color);
    assert!(dst.smooth_mottling);
    assert!(dst.smooth_bayer_shadows);
    assert!(dst.signed_luminance);
    assert!(dst.match_xtrans_preview);
    assert_eq!((dst.color_detail, dst.color_smoothness), (67., 22.));
    assert_eq!((dst.luma_detail, dst.luma_contrast), (81., 25.));
    dst.limit_color_spread = true;
    dst.smooth_color_steps = true;
    Arc::make_mut(&mut recipe.source).limit_color_spread = false;
    Arc::make_mut(&mut recipe.source).smooth_color_steps = false;
    Arc::make_mut(&mut recipe.source).limit_edge_tint = false;
    Arc::make_mut(&mut recipe.source).smooth_halo_guard = false;
    recipe.apply(&mut dst);
    assert!(dst.limit_color_spread);
    assert!(dst.smooth_color_steps);
    assert!(dst.limit_edge_tint);
    assert!(dst.smooth_halo_guard);
}

#[test]
fn transferring_only_mask_noise_updates_the_native_guide_on_v2() {
    let mut source = DevelopSettings::default();
    source.upgrade_process();
    let mut mask = rpe_core::Mask::from_geometry(rpe_core::MaskGeometry::Linear {
        start: [0., 0.],
        end: [1., 1.],
    });
    mask.adjustments.noise = 30.;
    source.masks.push(mask);
    let paste = Recipe {
        source: Arc::new(source),
        selected: 1
            << LABELS
                .iter()
                .position(|&label| label == "Masks and local edits")
                .unwrap(),
    };
    let mut dst = DevelopSettings::default();
    paste.apply(&mut dst);
    assert!(!dst.signed_color_guide);
    assert!(!dst.align_xtrans_color);
    assert!(!dst.match_xtrans_preview);
    assert!(!dst.signed_luminance);
    assert!(!dst.noise_before_local);
    dst.process_version = rpe_core::ProcessVersion::V2;
    dst.v2_minor = rpe_core::V2Minor::LATEST;
    paste.apply(&mut dst);
    assert!(dst.signed_color_guide);
    assert!(dst.align_xtrans_color);
    assert!(dst.signed_luminance);
    assert!(dst.noise_before_local);
    assert!(!dst.smooth_camera_highlights);
    assert!(!dst.smooth_linear_highlights);
    assert!(!dst.linear_color_adjust);
    assert!(!dst.bounded_sharpen);
    assert!(!dst.smooth_low_bit_edges);
    assert!(!dst.sharpen_before_output);
    assert!(!dst.normalize_short_neutral);
    assert!(!dst.profile_xy_white);
    assert!(dst.match_xtrans_preview);
}

#[test]
fn selected_settings_preserve_unrelated_edits() {
    let mut recipe = Recipe {
        source: Arc::new(DevelopSettings {
            exposure: 1.,
            contrast: 20.,
            ..Default::default()
        }),
        selected: 0,
    };
    recipe.selected = recipe.changed() & !(1 << 3);
    let mut dst = DevelopSettings {
        contrast: -5.,
        ..Default::default()
    };
    recipe.apply(&mut dst);
    assert_eq!((dst.exposure, dst.contrast), (1., -5.));
}

#[test]
fn paste_updates_each_selected_photo() {
    let (mut app, ids) = crate::smoke_helpers::app_with_photos(3);
    app.session.select_all(&ids[1..]);
    let ctx = egui::Context::default();
    let mut recipe = Recipe {
        source: Arc::new(DevelopSettings {
            exposure: 1.,
            ..Default::default()
        }),
        selected: 0,
    };
    recipe.selected = recipe.changed();
    ctx.data_mut(|d| d.insert_temp(key(), recipe));
    run(&mut app, &ctx, ids[1], false);
    assert_eq!(source(&app, ids[0]).unwrap().exposure, 0.);
    for id in &ids[1..] {
        assert_eq!(source(&app, *id).unwrap().exposure, 1., "{}", app.status);
    }
}

#[test]
fn adaptive_tone_paste_preserves_revision_only_within_v2() {
    let mut local = DevelopSettings::default();
    plain_v2(&mut local);
    local.set_adaptive_tone(true);
    let legacy = DevelopSettings {
        process_version: rpe_core::ProcessVersion::V2,
        v2_minor: rpe_core::V2Minor::LATEST,
        protect_color_fringes: true,
        preserve_point_colors: true,
        noise_before_local: true,
        signed_color_guide: true,
        balance_xtrans_guide: true,
        align_xtrans_color: true,
        smooth_mottling: true,
        smooth_bayer_shadows: true,
        signed_luminance: true,
        match_xtrans_preview: true,
        adaptive_tone: true,
        ..Default::default()
    };
    let paste = |from: &DevelopSettings, to: &mut DevelopSettings| {
        Recipe {
            source: Arc::new(from.clone()),
            selected: 1
                << LABELS
                    .iter()
                    .position(|label| *label == "Adaptive tone")
                    .unwrap(),
        }
        .apply(to);
    };
    let mut dst = DevelopSettings::default();
    paste(&local, &mut dst);
    assert_eq!(dst, DevelopSettings::default());
    plain_v2(&mut dst);
    paste(&local, &mut dst);
    assert_eq!(dst, local);
    paste(&DevelopSettings::default(), &mut dst);
    assert_eq!(dst, local);
    let mut full = local.clone();
    assert!(full.set_fixed_recovery(true));
    paste(&full, &mut dst);
    assert_eq!(dst, full);
    paste(&local, &mut dst);
    assert_eq!(dst, local);
    use rpe_core::AdaptiveToneVersion as Rev;
    for revision in [
        Rev::LocalContrast,
        Rev::LocalContrastV2,
        Rev::LocalContrastV3,
        Rev::LocalContrastV4,
        Rev::LocalContrastV5,
        Rev::LocalContrastV6,
        Rev::LocalContrastV7,
        Rev::FixedRecovery,
    ] {
        let mut previous = local.clone();
        previous.adaptive_tone_version = revision;
        paste(&previous, &mut dst);
        assert_eq!(dst, previous);
    }
    paste(&legacy, &mut dst);
    assert!(dst.smooth_camera_highlights);
    assert!(dst.smooth_linear_highlights);
    assert!(dst.bounded_sharpen);
    assert!(dst.smooth_low_bit_edges);
    assert!(dst.sharpen_before_output);
    assert!(dst.normalize_short_neutral);
    assert!(dst.profile_xy_white);
    assert_eq!(
        dst,
        DevelopSettings {
            smooth_camera_highlights: true,
            smooth_linear_highlights: true,
            linear_color_adjust: true,
            dng_lens_correction: true,
            bounded_sharpen: true,
            smooth_low_bit_edges: true,
            sharpen_before_output: true,
            limit_color_spread: true,
            smooth_color_steps: true,
            smooth_edge_support: true,
            limit_edge_tint: true,
            smooth_halo_guard: true,
            normalize_short_neutral: true,
            profile_xy_white: true,
            ..legacy
        }
    );
    dst.smooth_camera_highlights = false;
    dst.smooth_linear_highlights = false;
    dst.linear_color_adjust = false;
    dst.bounded_sharpen = false;
    dst.smooth_low_bit_edges = false;
    dst.sharpen_before_output = false;
    dst.normalize_short_neutral = false;
    dst.profile_xy_white = false;
    paste(&local, &mut dst);
    assert_eq!(dst.adaptive_tone_version, Rev::LocalContrastV13);
    assert!(!dst.smooth_camera_highlights);
    assert!(!dst.smooth_linear_highlights);
    assert!(!dst.linear_color_adjust);
    assert!(!dst.bounded_sharpen);
    assert!(!dst.smooth_low_bit_edges);
    assert!(!dst.sharpen_before_output);
    assert!(!dst.normalize_short_neutral);
    assert!(!dst.profile_xy_white);
}

#[test]
fn copy_sections_cover_every_setting_once() {
    let mut seen = 0;
    for &title in SECTIONS {
        let bits = group_bits(title);
        assert_ne!(bits, 0);
        assert_eq!(seen & bits, 0);
        seen |= bits;
    }
    assert_eq!(seen, (1 << LABELS.len()) - 1);
}

#[test]
fn local_noise_blend_copies_to_v2_without_planting_an_absolute_amount_in_v1() {
    let mut source = DevelopSettings::default();
    source.upgrade_process();
    let mut mask = rpe_core::Mask::from_geometry(rpe_core::MaskGeometry::Linear {
        start: [0., 0.],
        end: [1., 1.],
    });
    mask.adjustments.noise = 15.;
    mask.adjustments.exposure = 0.5;
    source.masks.push(mask.clone());
    mask.adjustments.blend_noise = true;
    source.masks.push(mask);
    let paste = Recipe {
        source: Arc::new(source),
        selected: 1
            << LABELS
                .iter()
                .position(|&label| label == "Masks and local edits")
                .unwrap(),
    };
    let mut dst = DevelopSettings::default();
    paste.apply(&mut dst);
    assert_eq!(dst.masks[0].adjustments.noise, 15.);
    assert_eq!(dst.masks[1].adjustments.noise, 0.);
    assert!(!dst.masks[1].adjustments.blend_noise);
    assert_eq!(dst.masks[1].adjustments.exposure, 0.5);
    dst.process_version = rpe_core::ProcessVersion::V2;
    dst.v2_minor = rpe_core::V2Minor::LATEST;
    paste.apply(&mut dst);
    assert_eq!(dst.masks, paste.source.masks);
    assert!(dst.noise_before_local);
}

#[test]
fn pasting_across_v2_versions_keeps_how_the_photo_is_processed() {
    let mut old = DevelopSettings::default();
    saved_in_v2_0(&mut old);
    let mut new = DevelopSettings::default();
    new.upgrade_process();
    for (from, to) in [(&old, &new), (&new, &old)] {
        let mut source = from.clone();
        source.highlights = -40.;
        source.sharpen.amount = 90.;
        source.vibrance = 30.;
        source.dehaze = 20.;
        let mut expected = to.clone();
        expected.highlights = -40.;
        expected.sharpen.amount = 90.;
        expected.vibrance = 30.;
        expected.dehaze = 20.;
        let mut pasted = to.clone();
        // Everything that shows how a photo is processed, and those sliders.
        let labels = [
            "Highlights",
            "Vibrance",
            "Dehaze",
            "Sharpening",
            "Adaptive tone",
            "Recover fine detail",
        ];
        let selected = LABELS
            .iter()
            .enumerate()
            .filter(|(_, label)| labels.contains(label))
            .fold(0, |bits, (i, _)| bits | (1 << i));
        Recipe {
            source: Arc::new(source),
            selected,
        }
        .apply(&mut pasted);
        assert_eq!(pasted, expected);
    }
}

#[test]
fn only_an_edit_with_switches_offers_to_copy_them() {
    let bits = |label: &str| 1u32 << LABELS.iter().position(|&l| l == label).unwrap();
    let switches = bits("Adaptive tone") | bits("Recover fine detail");
    let mut edit = DevelopSettings::default();
    assert_eq!(offered(&edit) & switches, 0);
    edit.upgrade_process();
    assert_eq!(offered(&edit) & switches, 0);
    let recipe = Recipe {
        source: Arc::new(edit.clone()),
        selected: 0,
    };
    assert_eq!(recipe.changed(), 0);
    let mut old = DevelopSettings::default();
    saved_in_v2_0(&mut old);
    assert_eq!(offered(&old) & switches, switches);
}
