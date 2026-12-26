use super::*;

#[test]
fn default_is_identity() {
    assert!(DevelopSettings::default().is_identity());
}

#[test]
fn ai_denoise_defaults_and_slider_round_trip() {
    let mut settings = DevelopSettings::default();
    assert!(!settings.ai_denoise.enabled);
    assert_eq!(settings.ai_denoise.amount, 50.0);
    assert!(settings.set_slider("ai_denoise_amount", 72.0));
    assert_eq!(settings.ai_denoise.amount, 72.0);
    let old = serde_json::to_string(&DevelopSettings::default()).unwrap();
    assert_eq!(
        DevelopSettings::from_json(&old).unwrap().ai_denoise.amount,
        50.0
    );
}

#[test]
fn crop_uv_maps_round_trip_through_the_oriented_frame() {
    // `oriented_to_uv` must be the exact inverse of `uv_to_oriented` for
    // any crop (offset, aspect-changed, straightened) and any point,
    // since every mask geometry relies on that round trip (#270).
    let crops = [
        Crop::default(),
        Crop {
            x: 0.1,
            y: 0.2,
            width: 0.6,
            height: 0.5,
            angle: 0.0,
        },
        Crop {
            x: 0.0,
            y: 0.3,
            width: 0.9,
            height: 0.2,
            angle: -15.0,
        },
        Crop {
            x: 0.25,
            y: 0.1,
            width: 0.4,
            height: 0.75,
            angle: 33.0,
        },
    ];
    let (ow, oh) = (137.0, 89.0);
    for crop in crops {
        for uv in [[0.0, 0.0], [1.0, 1.0], [0.5, 0.5], [0.1, 0.9], [0.8, 0.35]] {
            let oriented = crop.uv_to_oriented(uv, ow, oh);
            let back = crop.oriented_to_uv(oriented, ow, oh);
            assert!(
                (back[0] - uv[0]).abs() < 1e-4 && (back[1] - uv[1]).abs() < 1e-4,
                "crop {crop:?}, uv {uv:?}: round trip gave {back:?}"
            );
        }
    }
}

#[test]
fn remap_uv_is_the_identity_for_an_equal_crop() {
    // The D5 short-circuit: mapping through an unchanged crop must be
    // bit-identical, not merely close, so the overwhelmingly common case
    // (anchor == current crop) costs no float arithmetic (requirement 8).
    let crop = Crop {
        x: 0.15,
        y: 0.05,
        width: 0.7,
        height: 0.6,
        angle: 7.0,
    };
    for uv in [[0.0, 0.0], [0.5, 0.5], [0.3, 0.9], [1.0, 0.0]] {
        assert_eq!(crop.remap_uv(&crop, uv, 200.0, 150.0), uv);
    }
    // Also true for the default crop against itself.
    assert_eq!(
        Crop::default().remap_uv(&Crop::default(), [0.42, 0.17], 64.0, 64.0),
        [0.42, 0.17]
    );
}

#[test]
fn remap_size_preserves_the_pixel_extent() {
    // A size fraction of one crop's long edge must convert to a fraction
    // of another crop's long edge that spans the identical pixel extent —
    // this is how a brush stamp's on-screen radius survives a crop change
    // to a different aspect (requirement 7).
    let (ow, oh) = (400.0, 300.0);
    let a = Crop {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        angle: 0.0,
    };
    let b = Crop {
        x: 0.1,
        y: 0.1,
        width: 0.5,
        height: 0.25, // aspect-changed vs. `a`
        angle: 0.0,
    };
    let size = 0.2;
    let remapped = a.remap_size(&b, size, ow, oh);
    let (aw, ah) = a.final_dims(ow, oh);
    let (bw, bh) = b.final_dims(ow, oh);
    assert!(
        (size * aw.max(ah) - remapped * bw.max(bh)).abs() < 1e-3,
        "pixel extent drifted: {} vs {}",
        size * aw.max(ah),
        remapped * bw.max(bh)
    );
    // Identity crop: no-op, bit-identical (same short-circuit as remap_uv).
    assert_eq!(a.remap_size(&a, size, ow, oh), size);
}

#[test]
fn legacy_radial_without_angle_defaults_to_zero() {
    // A radial serialized before rotation existed has no `angle` key; it must
    // still deserialize, defaulting to 0 (axis-aligned) so old catalogs load
    // unchanged (#244).
    let json = r#"{"type":"radial","center":[0.5,0.5],"radius":[0.3,0.2],"feather":0.5}"#;
    let geometry: MaskGeometry = serde_json::from_str(json).expect("legacy radial parses");
    match geometry {
        MaskGeometry::Radial {
            center,
            radius,
            feather,
            angle,
        } => {
            assert_eq!(center, [0.5, 0.5]);
            assert_eq!(radius, [0.3, 0.2]);
            assert_eq!(feather, 0.5);
            assert_eq!(angle, 0.0, "missing angle defaults to 0");
        }
        other => panic!("expected Radial, got {other:?}"),
    }
}

#[test]
fn radial_angle_round_trips_through_serde() {
    let geometry = MaskGeometry::Radial {
        center: [0.4, 0.6],
        radius: [0.3, 0.2],
        feather: 0.5,
        angle: 37.5,
    };
    let json = serde_json::to_string(&geometry).unwrap();
    let back: MaskGeometry = serde_json::from_str(&json).unwrap();
    assert_eq!(geometry, back);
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
    for name in [
        "grade_shadows_hue",
        "grade_shadows_sat",
        "grade_shadows_luma",
        "grade_midtones_hue",
        "grade_midtones_sat",
        "grade_midtones_luma",
        "grade_highlights_hue",
        "grade_highlights_sat",
        "grade_highlights_luma",
        "grade_global_hue",
        "grade_global_sat",
        "grade_global_luma",
        "grade_blending",
        "grade_balance",
    ] {
        assert!(s.set_slider(name, 23.0), "unknown slider '{name}'");
    }
    assert_eq!(
        [
            s.color_grade.shadows.hue,
            s.color_grade.shadows.sat,
            s.color_grade.shadows.luma,
            s.color_grade.midtones.hue,
            s.color_grade.midtones.sat,
            s.color_grade.midtones.luma,
            s.color_grade.highlights.hue,
            s.color_grade.highlights.sat,
            s.color_grade.highlights.luma,
            s.color_grade.global.hue,
            s.color_grade.global.sat,
            s.color_grade.global.luma,
            s.color_grade.blending,
            s.color_grade.balance,
        ],
        [23.0; 14]
    );
    assert!(s.set_slider("color_nr", 60.0));
    assert!(s.set_slider("luma_nr", 35.0));
    assert_eq!((s.color_nr, s.luma_nr), (60.0, 35.0));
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

#[test]
fn noise_reduction_defaults_roundtrip_and_load_in_old_json() {
    let defaults = DevelopSettings::default();
    assert_eq!((defaults.color_nr, defaults.luma_nr), (25.0, 0.0));

    let edited = DevelopSettings {
        color_nr: 72.5,
        luma_nr: 34.0,
        ..Default::default()
    };
    assert_eq!(
        DevelopSettings::from_json(&edited.to_json().unwrap()).unwrap(),
        edited
    );

    let old = defaults.to_json().unwrap();
    let old = old.replace("\"color_nr\":25.0,", "");
    let old = old.replace("\"luma_nr\":0.0,", "");
    assert!(!old.contains("color_nr") && !old.contains("luma_nr"));
    let back = DevelopSettings::from_json(&old).unwrap();
    assert_eq!((back.color_nr, back.luma_nr), (25.0, 0.0));
    assert!(back.is_identity());

    let mut reset = edited;
    reset.reset();
    assert_eq!((reset.color_nr, reset.luma_nr), (25.0, 0.0));
    assert!(reset.is_identity());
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
fn masks_default_empty_in_old_json() {
    // Catalogs serialized before the field existed load with no masks and
    // stay identity — the same no-schema-bump discipline as profile/dehaze.
    let json = DevelopSettings::default().to_json().unwrap();
    let stripped = json.replace(",\"masks\":[]", "");
    assert!(
        !stripped.contains("masks"),
        "field should be stripped: {stripped}"
    );
    let back = DevelopSettings::from_json(&stripped).unwrap();
    assert!(back.masks.is_empty());
    assert!(back.is_identity());
}

#[test]
fn mask_roundtrips_and_defaults_optional_fields() {
    let mask = Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Brush {
            strokes: vec![BrushStroke {
                points: vec![
                    StrokePoint {
                        pos: [0.25, 0.5],
                        pressure: 1.0,
                    },
                    StrokePoint {
                        pos: [0.75, 0.5],
                        pressure: 0.5,
                    },
                ],
                size: 0.1,
                feather: 0.5,
                flow: 1.0,
                density: 1.0,
                erase: false,
                auto_mask: false,
            }],
        })],
        adjustments: LocalAdjustments {
            exposure: 0.7,
            shadows: 40.0,
            ..Default::default()
        },
        invert: true,
        opacity: 0.8,
    };
    let d = DevelopSettings {
        masks: vec![mask],
        ..Default::default()
    };
    assert!(!d.is_identity());
    let json = d.to_json().unwrap();
    // `from_json` back-fills un-anchored components with the settings'
    // own crop (#270) — here the full-frame identity; everything else
    // round-trips unchanged, and a second round trip is stable.
    let back = DevelopSettings::from_json(&json).unwrap();
    let mut expected = d.clone();
    expected.masks[0].components[0].anchor = Some(Crop::default());
    assert_eq!(back, expected);
    assert_eq!(
        DevelopSettings::from_json(&back.to_json().unwrap()).unwrap(),
        expected
    );

    // A mask serialized without the serde-defaulted knobs loads with
    // invert off and full opacity.
    let bare: Mask = serde_json::from_str(
        r#"{"components":[{"geometry":{"type":"brush","strokes":[]}}],
            "adjustments":{"exposure":1.0}}"#,
    )
    .unwrap();
    assert!(!bare.invert);
    assert_eq!(bare.opacity, 1.0);
    assert_eq!(bare.adjustments.exposure, 1.0);
    assert_eq!(bare.adjustments.contrast, 0.0);
    assert_eq!(bare.components.len(), 1);
    assert_eq!(bare.components[0].op, CombineOp::Add);

    // A P1/P2 mask (single `geometry`, no `components`) migrates to one
    // additive component on load — no schema bump.
    let legacy: Mask = serde_json::from_str(
        r#"{"geometry":{"type":"brush","strokes":[]},"adjustments":{},"invert":true}"#,
    )
    .unwrap();
    assert_eq!(
        legacy.components.len(),
        1,
        "legacy geometry -> one component"
    );
    assert!(matches!(
        legacy.components[0].geometry,
        MaskGeometry::Brush { .. }
    ));
    assert_eq!(legacy.components[0].op, CombineOp::Add);
    assert!(legacy.invert);
}

#[test]
fn brush_stroke_auto_mask_defaults_to_false_when_absent() {
    // Catalogs written before Auto Mask existed have no `auto_mask` key —
    // they must deserialize to `false`, today's behavior.
    let stroke: BrushStroke = serde_json::from_str(
        r#"{"points":[],"size":0.1,"feather":0.5,"flow":1.0,"density":1.0,"erase":false}"#,
    )
    .unwrap();
    assert!(!stroke.auto_mask);

    // A stroke with `auto_mask: true` round-trips.
    let with_auto_mask = BrushStroke {
        points: vec![],
        size: 0.1,
        feather: 0.5,
        flow: 1.0,
        density: 1.0,
        erase: false,
        auto_mask: true,
    };
    let json = serde_json::to_string(&with_auto_mask).unwrap();
    let back: BrushStroke = serde_json::from_str(&json).unwrap();
    assert_eq!(back, with_auto_mask);
    assert!(back.auto_mask);
}

#[test]
fn masks_without_range_or_auto_mask_need_no_pixels() {
    // A plain brush mask with real adjustments but no range gate and no
    // auto-mask stroke never needs the pre-local buffer.
    let plain_stroke = BrushStroke {
        points: vec![],
        size: 0.1,
        feather: 0.5,
        flow: 1.0,
        density: 1.0,
        erase: false,
        auto_mask: false,
    };
    let mut mask = Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Brush {
            strokes: vec![plain_stroke.clone()],
        })],
        adjustments: LocalAdjustments {
            exposure: 0.5,
            ..Default::default()
        },
        invert: false,
        opacity: 1.0,
    };
    assert!(!mask.needs_pixels());

    // Setting `auto_mask` on the stroke flips it to true.
    let auto_mask_stroke = BrushStroke {
        auto_mask: true,
        ..plain_stroke.clone()
    };
    mask.components[0].geometry = MaskGeometry::Brush {
        strokes: vec![auto_mask_stroke],
    };
    assert!(mask.needs_pixels());

    // A ranged component also needs pixels, independent of auto_mask.
    let mut ranged = mask.clone();
    ranged.components[0].geometry = MaskGeometry::Brush {
        strokes: vec![plain_stroke.clone()],
    };
    ranged.components[0].range = Some(RangeMask::default());
    assert!(ranged.needs_pixels());

    // Identity adjustments or zero opacity short-circuit to false even
    // with an auto-mask stroke present.
    let mut identity_adjustments = mask.clone();
    identity_adjustments.adjustments = LocalAdjustments::default();
    assert!(!identity_adjustments.needs_pixels());

    let mut zero_opacity = mask.clone();
    zero_opacity.opacity = 0.0;
    assert!(!zero_opacity.needs_pixels());
}

#[test]
fn from_json_anchors_legacy_components_to_the_files_own_crop() {
    // A catalog serialized before anchors existed stored mask coordinates
    // in the frame of its saved crop. Loading must pin that crop as each
    // component's anchor (#270) so the render is unchanged today and a
    // future crop edit can't move the mask.
    let crop = Crop {
        x: 0.1,
        y: 0.2,
        width: 0.6,
        height: 0.5,
        angle: -4.0,
    };
    let d = DevelopSettings {
        crop: Some(crop),
        masks: vec![Mask::from_geometry(MaskGeometry::Linear {
            start: [0.2, 0.1],
            end: [0.8, 0.9],
        })],
        ..Default::default()
    };
    assert_eq!(d.masks[0].components[0].anchor, None, "pre-serde: unset");
    let json = d.to_json().unwrap();
    assert!(
        !json.contains("anchor"),
        "None anchor must serialize away (legacy-shaped JSON): {json}"
    );
    let back = DevelopSettings::from_json(&json).unwrap();
    assert_eq!(back.masks[0].components[0].anchor, Some(crop));
    // An already-anchored component keeps its own anchor, even when the
    // settings' crop has since moved on.
    let mut moved = back.clone();
    moved.crop = Some(Crop::default());
    let back2 = DevelopSettings::from_json(&moved.to_json().unwrap()).unwrap();
    assert_eq!(back2.masks[0].components[0].anchor, Some(crop));
}

#[test]
fn range_mask_weight_gates_by_channel() {
    // Hard luminance band [0.4, 0.6]: inside → 1, outside → 0.
    let hard = RangeMask {
        channel: RangeChannel::Luminance,
        low: 0.4,
        high: 0.6,
        feather: 0.0,
    };
    assert_eq!(hard.weight([0.5, 0.5, 0.5]), 1.0);
    assert_eq!(hard.weight([0.0, 0.0, 0.0]), 0.0);
    assert_eq!(hard.weight([1.0, 1.0, 1.0]), 0.0);

    // Feathered edges ramp between 0 and 1 just outside the band.
    let soft = RangeMask {
        feather: 0.5,
        ..hard
    };
    let w = soft.weight([0.32, 0.32, 0.32]);
    assert!(w > 0.0 && w < 1.0, "feathered edge ramps, got {w}");

    // Color channels select that channel directly.
    let red = RangeMask {
        channel: RangeChannel::Red,
        low: 0.5,
        high: 1.0,
        feather: 0.0,
    };
    assert_eq!(red.weight([0.8, 0.0, 0.0]), 1.0);
    assert_eq!(red.weight([0.2, 1.0, 1.0]), 0.0);
}

#[test]
fn local_adjustments_identity() {
    assert!(LocalAdjustments::default().is_identity());
    assert!(!LocalAdjustments {
        saturation: 10.0,
        ..Default::default()
    }
    .is_identity());
    // The color/effects sliders count toward identity too, or a mask
    // carrying only a Dehaze or Hue edit would be silently dropped by
    // `LocalPass::build`'s identity fast path.
    for a in [
        LocalAdjustments {
            temp: 5.0,
            ..Default::default()
        },
        LocalAdjustments {
            tint: -5.0,
            ..Default::default()
        },
        LocalAdjustments {
            hue: 5.0,
            ..Default::default()
        },
        LocalAdjustments {
            dehaze: 5.0,
            ..Default::default()
        },
        LocalAdjustments {
            color_grade: ColorGrade {
                shadows: GradeWheel {
                    sat: 5.0,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        },
        LocalAdjustments {
            sharpness: 5.0,
            ..Default::default()
        },
        LocalAdjustments {
            noise: 5.0,
            ..Default::default()
        },
    ] {
        assert!(!a.is_identity(), "{a:?} read as identity");
    }
}

#[test]
fn local_adjustments_without_color_fields_load_as_identity() {
    // A mask serialized before Temp/Tint/Hue/Dehaze/Color Grading/
    // Sharpness/Noise existed
    // must still load, with the new sliders at rest — so an existing
    // catalog renders exactly as it did. This is the whole reason the
    // fields are `#[serde(default)]` instead of a schema bump.
    let legacy = r#"{
        "exposure": 0.5, "contrast": 10.0, "highlights": 0.0,
        "shadows": 0.0, "whites": 0.0, "blacks": 0.0,
        "vibrance": 0.0, "saturation": 0.0
    }"#;
    let a: LocalAdjustments = serde_json::from_str(legacy).unwrap();
    assert_eq!(a.exposure, 0.5);
    assert_eq!(a.contrast, 10.0);
    assert_eq!(
        (a.temp, a.tint, a.hue, a.dehaze, a.sharpness, a.noise),
        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
    );
    assert_eq!(a.color_grade, ColorGrade::default());

    // And the extended struct round-trips.
    let full = LocalAdjustments {
        temp: -20.0,
        tint: 35.0,
        hue: 60.0,
        dehaze: -15.0,
        color_grade: ColorGrade {
            highlights: GradeWheel {
                hue: 35.0,
                sat: 40.0,
                luma: 10.0,
            },
            balance: -20.0,
            ..Default::default()
        },
        sharpness: 45.0,
        noise: 30.0,
        ..a
    };
    let back: LocalAdjustments =
        serde_json::from_str(&serde_json::to_string(&full).unwrap()).unwrap();
    assert_eq!(back, full);
}

#[test]
fn color_grade_defaults_and_old_develop_json_are_identity() {
    let defaults = ColorGrade::default();
    assert!(defaults.is_identity());
    assert_eq!(defaults.blending, 50.0);
    assert!(ColorGrade {
        shadows: GradeWheel {
            hue: 220.0,
            ..Default::default()
        },
        balance: 75.0,
        ..Default::default()
    }
    .is_identity());

    let json = DevelopSettings::default().to_json().unwrap();
    let start = json
        .find("\"color_grade\":")
        .expect("color_grade serialized");
    let open = json[start..].find('{').unwrap() + start;
    let mut depth = 0;
    let close = json[open..]
        .char_indices()
        .find_map(|(offset, ch)| {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(open + offset);
                    }
                }
                _ => {}
            }
            None
        })
        .unwrap();
    let mut old = String::from(&json[..start]);
    let rest = &json[close + 1..];
    old.push_str(rest.strip_prefix(',').unwrap_or(rest));
    let back = DevelopSettings::from_json(&old).unwrap();
    assert_eq!(back.color_grade, defaults);
    assert!(back.is_identity());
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

#[test]
fn raster_geometry_roundtrips_compressed() {
    // A raster mask (P4 AI selections) round-trips exactly, and its
    // payload serializes as one compressed base64 string, not a JSON
    // number array — a 64x64 grid must stay far under the ~12 KB the raw
    // numbers would take.
    let coverage: Vec<f32> = (0..64 * 64).map(|i| (i % 256) as f32 / 255.0).collect();
    let d = DevelopSettings {
        masks: vec![Mask::from_geometry(MaskGeometry::raster_from_coverage(
            64, 64, &coverage,
        ))],
        ..Default::default()
    };
    let json = d.to_json().unwrap();
    let mut expected = d.clone();
    expected.masks[0].components[0].anchor = Some(Crop::default()); // #270 back-fill
    assert_eq!(DevelopSettings::from_json(&json).unwrap(), expected);
    assert!(
        !json.contains("\"data\":["),
        "raster data must not serialize as a number array"
    );
    assert!(
        json.len() < 4096,
        "compressed raster JSON unexpectedly large: {} bytes",
        json.len()
    );
}

#[test]
fn rect_geometry_roundtrips_and_feather_defaults() {
    // A Rect mask round-trips exactly through JSON, tagged "rect".
    let d = DevelopSettings {
        masks: vec![Mask::from_geometry(MaskGeometry::Rect {
            min: [0.2, 0.3],
            max: [0.8, 0.7],
            feather: 0.25,
        })],
        ..Default::default()
    };
    let json = d.to_json().unwrap();
    assert!(json.contains("\"type\":\"rect\""), "rect tag: {json}");
    let mut expected = d.clone();
    expected.masks[0].components[0].anchor = Some(Crop::default()); // #270 back-fill
    assert_eq!(DevelopSettings::from_json(&json).unwrap(), expected);

    // `feather` is serde-default, so a rect written without it loads as 0.
    let no_feather = r#"{"type":"rect","min":[0.1,0.1],"max":[0.5,0.5]}"#;
    let g: MaskGeometry = serde_json::from_str(no_feather).unwrap();
    assert_eq!(
        g,
        MaskGeometry::Rect {
            min: [0.1, 0.1],
            max: [0.5, 0.5],
            feather: 0.0,
        }
    );
}

#[test]
fn with_op_presets_the_combine_op() {
    // The Add/Subtract/Intersect tool rows create a component with its op
    // preset; `new` stays the plain additive default.
    let g = || MaskGeometry::Rect {
        min: [0.0, 0.0],
        max: [1.0, 1.0],
        feather: 0.0,
    };
    assert_eq!(MaskComponent::new(g()).op, CombineOp::Add);
    assert_eq!(
        MaskComponent::with_op(g(), CombineOp::Subtract).op,
        CombineOp::Subtract
    );
    assert_eq!(
        MaskComponent::with_op(g(), CombineOp::Intersect).op,
        CombineOp::Intersect
    );
    // with_op leaves the other fields at their component defaults.
    let c = MaskComponent::with_op(g(), CombineOp::Intersect);
    assert!(!c.invert);
    assert!(c.range.is_none());
}

#[test]
fn raster_from_coverage_inverted_is_the_complement() {
    // Select Background bakes 1 - coverage: a fully-covered subject pixel
    // becomes fully-uncovered background, and vice versa, with the same
    // clamp+quantize as the non-inverted bake.
    // Includes out-of-range inputs (-0.3, 1.7) to confirm the clamp runs
    // before the inversion, matching `raster_from_coverage`.
    let coverage = [0.0f32, 1.0, 0.25, -0.3, 1.7];
    let MaskGeometry::Raster {
        width,
        height,
        data: inv,
        ..
    } = MaskGeometry::raster_from_coverage_inverted(5, 1, &coverage)
    else {
        panic!("expected a raster");
    };
    assert_eq!((width, height), (5, 1));
    // 1-0=1→255, 1-1=0→0, 1-0.25=0.75→191, clamp(-0.3)=0→255, clamp(1.7)=1→0.
    assert_eq!(inv, vec![255, 0, 191, 255, 0]);
}

#[test]
fn raster_without_a_source_key_loads_as_subject() {
    // Catalogs written before #236 have no `source`. They must still load,
    // and the only AI selection that could have made them was Subject —
    // so `None` is what the GUI renders as "Subject".
    let json = serde_json::to_string(&MaskGeometry::raster_from_coverage(2, 1, &[1.0, 0.0]))
        .expect("serializes");
    let stripped = json.replace(",\"source\":null", "");
    assert!(
        !stripped.contains("source"),
        "test needs a payload with no source key, got {stripped}"
    );
    let MaskGeometry::Raster { source, .. } =
        serde_json::from_str::<MaskGeometry>(&stripped).expect("legacy raster still loads")
    else {
        panic!("expected a raster");
    };
    assert_eq!(source, None);
}

#[test]
fn raster_source_round_trips_and_labels() {
    for want in [
        RasterSource::Subject,
        RasterSource::Background,
        RasterSource::Sky,
        RasterSource::Vegetation,
        RasterSource::Water,
        RasterSource::Building,
        RasterSource::Person,
        RasterSource::Ground,
    ] {
        let baked = MaskGeometry::raster_from_coverage_with_source(2, 1, &[1.0, 0.0], Some(want));
        let json = serde_json::to_string(&baked).expect("serializes");
        let MaskGeometry::Raster { source, .. } =
            serde_json::from_str::<MaskGeometry>(&json).expect("round-trips")
        else {
            panic!("expected a raster");
        };
        assert_eq!(source, Some(want));
        assert!(!want.label().is_empty());
    }
}

#[test]
fn the_plain_bake_constructors_record_no_source() {
    // Requirement: the pre-#236 constructors keep their exact behavior.
    for g in [
        MaskGeometry::raster_from_coverage(2, 1, &[1.0, 0.0]),
        MaskGeometry::raster_from_coverage_inverted(2, 1, &[1.0, 0.0]),
    ] {
        let MaskGeometry::Raster { source, .. } = g else {
            panic!("expected a raster");
        };
        assert_eq!(source, None);
    }
}

#[test]
fn labeling_a_raster_does_not_change_its_coverage_bytes() {
    // The label is metadata: identical coverage must bake to identical data
    // whether or not a source is attached.
    let cov = [0.0f32, 0.5, 1.0];
    let MaskGeometry::Raster { data: plain, .. } = MaskGeometry::raster_from_coverage(3, 1, &cov)
    else {
        panic!("expected a raster");
    };
    let MaskGeometry::Raster { data: tagged, .. } =
        MaskGeometry::raster_from_coverage_with_source(3, 1, &cov, Some(RasterSource::Sky))
    else {
        panic!("expected a raster");
    };
    assert_eq!(plain, tagged);
}

#[test]
fn corrupt_raster_data_is_an_error_not_a_panic() {
    for bad in [
        r#"{"type":"raster","width":2,"height":1,"data":"not base64!!"}"#,
        // Valid base64 of bytes that aren't a zlib stream.
        r#"{"type":"raster","width":2,"height":1,"data":"AAAA"}"#,
    ] {
        assert!(
            serde_json::from_str::<MaskGeometry>(bad).is_err(),
            "corrupt raster payload must fail to deserialize: {bad}"
        );
    }
}

#[test]
fn mask_name_is_optional_and_unnamed_recipe_bytes_are_stable() {
    let mut mask = Mask::from_geometry(MaskGeometry::Brush { strokes: vec![] });
    let original = serde_json::to_string(&mask).unwrap();
    assert!(!original.contains("name"));
    assert_eq!(serde_json::from_str::<Mask>(&original).unwrap(), mask);
    mask.name = Some("Window".into());
    let named = serde_json::to_string(&mask).unwrap();
    let mut restored: Mask = serde_json::from_str(&named).unwrap();
    assert_eq!(restored, mask);
    restored.name = None;
    assert_eq!(serde_json::to_string(&restored).unwrap(), original);
}

#[test]
fn ai_denoise_new_edits_store_and_restore_the_previous_noise_controls() {
    let mut s = DevelopSettings {
        color_nr: 37.,
        luma_nr: 14.,
        ..Default::default()
    };
    s.set_ai_denoise(true);
    assert_eq!((s.ai_denoise.amount, s.luma_nr, s.color_nr), (30., 0., 0.));
    s.set_slider("ai_denoise_amount", 0.);
    assert_eq!(s.ai_denoise.amount, 1.);
    s.set_slider("ai_denoise_amount", 115.);
    assert_eq!(s.ai_denoise.amount, 100.);
    s.color_nr = 21.;
    s.set_ai_denoise(true);
    assert_eq!(s.color_nr, 21.);
    let mut loaded = DevelopSettings::from_json(&s.to_json().unwrap()).unwrap();
    assert_eq!(s, loaded);
    loaded.set_ai_denoise(false);
    assert_eq!((loaded.luma_nr, loaded.color_nr), (14., 37.));
    assert!(!loaded.ai_denoise.requested());
}
