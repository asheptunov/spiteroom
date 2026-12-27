use super::*;
use crate::test_support::plain_v2;
pub(super) use crate::test_support::XTRANS;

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
fn rendered_histogram_bins_channels_and_luma() {
    // Two pixels: pure black and pure white.
    let img = RenderedImage {
        width: 2,
        height: 1,
        rgba: vec![0, 0, 0, 255, 255, 255, 255, 255],
    };
    let h = img.histogram(256);
    assert_eq!(h.r.iter().sum::<u32>(), 2);
    assert_eq!(h.r[0], 1, "black -> bin 0");
    assert_eq!(h.r[255], 1, "white -> top bin");
    assert_eq!(h.luma[0], 1);
    assert_eq!(h.luma[255], 1);

    // Pure red: R in the top bin, G/B at the bottom, luma ~ 0.2126*255 = 54.
    let red = RenderedImage {
        width: 1,
        height: 1,
        rgba: vec![255, 0, 0, 255],
    };
    let h = red.histogram(256);
    assert_eq!(h.r[255], 1);
    assert_eq!(h.g[0], 1);
    assert_eq!(h.b[0], 1);
    assert_eq!(h.luma[54], 1);
    assert_eq!(h.rgb_peak(), 1);
}

fn solid(width: usize, height: usize, px: [u8; 4]) -> RenderedImage {
    let mut rgba = Vec::with_capacity(width * height * 4);
    for _ in 0..(width * height) {
        rgba.extend_from_slice(&px);
    }
    RenderedImage {
        width,
        height,
        rgba,
    }
}

#[test]
fn clipping_overlay_all_white_highlight_is_solid_red() {
    let img = solid(2, 2, [255, 255, 255, 255]);
    let overlay = img.clipping_overlay(ClipModes {
        highlight: true,
        shadow: false,
    });
    assert_eq!(overlay.width, img.width);
    assert_eq!(overlay.height, img.height);
    for px in overlay.rgba.chunks_exact(4) {
        assert_eq!(px, &[255, 0, 0, (255.0 * CLIP_OVERLAY_ALPHA).round() as u8]);
    }

    // Shadow mode off (only) -> fully transparent, even though pixels are white.
    let overlay = img.clipping_overlay(ClipModes {
        highlight: false,
        shadow: true,
    });
    for px in overlay.rgba.chunks_exact(4) {
        assert_eq!(px, &[0, 0, 0, 0]);
    }
}

#[test]
fn clipping_overlay_all_black_shadow_is_solid_blue() {
    let img = solid(2, 2, [0, 0, 0, 255]);
    let overlay = img.clipping_overlay(ClipModes {
        highlight: false,
        shadow: true,
    });
    for px in overlay.rgba.chunks_exact(4) {
        assert_eq!(px, &[0, 0, 255, (255.0 * CLIP_OVERLAY_ALPHA).round() as u8]);
    }

    // Highlight mode off (only) -> fully transparent, even though pixels are black.
    let overlay = img.clipping_overlay(ClipModes {
        highlight: true,
        shadow: false,
    });
    for px in overlay.rgba.chunks_exact(4) {
        assert_eq!(px, &[0, 0, 0, 0]);
    }
}

#[test]
fn clipping_overlay_single_channel_highlight_uses_pinned_table_color() {
    // R clipped, G/B mid-tone: only R hits 255.
    let img = solid(1, 1, [255, 128, 64, 255]);
    let overlay = img.clipping_overlay(ClipModes {
        highlight: true,
        shadow: false,
    });
    let expected = HIGH_CLIP_COLORS[(0b100 - 1) as usize];
    assert_eq!(
        &overlay.rgba[..3],
        &expected[..],
        "R-only highlight clip must use the pinned table color"
    );
    assert_eq!(overlay.rgba[3], (255.0 * CLIP_OVERLAY_ALPHA).round() as u8);
}

#[test]
fn clipping_overlay_two_channel_highlight_uses_pinned_table_color() {
    // R and G clipped, B mid-tone.
    let img = solid(1, 1, [255, 255, 0, 255]);
    let overlay = img.clipping_overlay(ClipModes {
        highlight: true,
        shadow: false,
    });
    let expected = HIGH_CLIP_COLORS[(0b110 - 1) as usize];
    assert_eq!(
        &overlay.rgba[..3],
        &expected[..],
        "R+G highlight clip must use the pinned table color"
    );
}

#[test]
fn clipping_overlay_midtone_frame_is_fully_transparent() {
    let img = solid(3, 3, [128, 128, 128, 255]);
    let both = ClipModes {
        highlight: true,
        shadow: true,
    };
    let overlay = img.clipping_overlay(both);
    for px in overlay.rgba.chunks_exact(4) {
        assert_eq!(px, &[0, 0, 0, 0]);
    }
}

#[test]
fn clip_summary_reports_per_end_channel_union() {
    // Pixel 0: R and B clip high (255), G mid-tone.
    // Pixel 1: G clips low (0), R/B mid-tone.
    let img = RenderedImage {
        width: 2,
        height: 1,
        rgba: vec![
            255, 128, 255, 255, // px0: R+B high
            128, 0, 128, 255, // px1: G low
        ],
    };
    let summary = img.clip_summary();
    assert_eq!(summary.high_channels, 0b101, "R+B high");
    assert_eq!(summary.low_channels, 0b010, "G low");
}

#[test]
fn clipping_overlay_dimensions_match_source() {
    let img = solid(37, 5, [255, 0, 0, 255]);
    let overlay = img.clipping_overlay(ClipModes {
        highlight: true,
        shadow: true,
    });
    assert_eq!(overlay.width, img.width);
    assert_eq!(overlay.height, img.height);
    assert_eq!(overlay.rgba.len(), img.rgba.len());
}

#[test]
fn plan_marks_implemented_and_planned() {
    let plan = build_plan(&DevelopSettings::default(), &Calibration::default());
    let implemented = plan
        .steps
        .iter()
        .filter(|s| s.status == StageStatus::Implemented)
        .count();
    // Every stage — including crop/geometry and full-resolution NR —
    // produces real output now.
    assert_eq!(implemented, RenderStage::pipeline().len());
    assert_eq!(plan.steps.len(), RenderStage::pipeline().len());
}

use crate::develop::Crop;
use crate::metadata::{ImageMetadata, Orientation};

const IDENTITY_CM: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// Build a synthetic RGGB raw with per-pixel sample values from `fill`.
pub(super) fn synth_raw(
    w: usize,
    h: usize,
    white: u32,
    wb: [f32; 4],
    active_area: Option<[u32; 4]>,
    fill: impl Fn(usize, usize) -> u16,
) -> DecodedRaw {
    let mut samples = vec![0u16; w * h];
    for y in 0..h {
        for x in 0..w {
            samples[y * w + x] = fill(x, y);
        }
    }
    let metadata = ImageMetadata {
        make: "synth".into(),
        model: "rggb".into(),
        lens: None,
        iso: None,
        shutter_speed: None,
        aperture: None,
        focal_length: None,
        captured_at: None,
        orientation: Orientation::Normal,
        width: w as u32,
        height: h as u32,
        cfa_pattern: "RGGB".into(),
        cpp: 1,
        bits_per_sample: 16,
        white_level: white,
        black_levels: vec![0.0; 4],
        wb_coeffs: wb,
        color_matrix: IDENTITY_CM,
        active_area,
        crop_area: None,
        gps: None,
        copyright: None,
        artist: None,
    };
    DecodedRaw {
        metadata,
        width: w,
        height: h,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn render(raw: &DecodedRaw, settings: &DevelopSettings, params: &RenderParams) -> RenderOutput {
    CpuRenderer::default()
        .render(raw, settings, params)
        .unwrap()
}

#[test]
fn produces_rgba_of_expected_dims() {
    let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 250);
    let out = render(&raw, &DevelopSettings::default(), &RenderParams::full());
    assert_eq!((out.image.width, out.image.height), (8, 8));
    assert_eq!(out.image.rgba.len(), 8 * 8 * 4);
    assert!(out.image.rgba.iter().skip(3).step_by(4).all(|&a| a == 255));
}

#[test]
fn ai_plate_amount_zero_and_full_are_distinct_and_deterministic() {
    let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |x, y| {
        (200 + x as u16 * 17 + y as u16 * 11).min(999)
    });
    let renderer = CpuRenderer::default();
    let mut working = renderer
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let plate = AiPlate::new(8, 8, vec![[65535, 0, 0]; 64]).unwrap();
    assert!(renderer.set_ai_plate(&mut working, Some(plate)));
    let mut zero = DevelopSettings::default();
    zero.ai_denoise.enabled = true;
    zero.ai_denoise.amount = 0.0;
    let mut full = zero.clone();
    full.ai_denoise.amount = 100.0;
    let mut half = zero.clone();
    half.ai_denoise.amount = 50.0;
    let mut no_plate = DevelopSettings::default();
    no_plate.ai_denoise.enabled = true;
    no_plate.ai_denoise.amount = 0.0;
    let base = renderer
        .render_working(&working, &raw, &no_plate, None)
        .unwrap();
    let at_zero = renderer
        .render_working(&working, &raw, &zero, None)
        .unwrap();
    let at_full = renderer
        .render_working(&working, &raw, &full, None)
        .unwrap();
    let at_half = renderer
        .render_working(&working, &raw, &half, None)
        .unwrap();
    assert_eq!(base, at_zero);
    assert_ne!(at_zero, at_full);
    assert_ne!(at_half, at_zero);
    assert_ne!(at_half, at_full);
    assert_eq!(
        at_half,
        renderer
            .render_working(&working, &raw, &half, None)
            .unwrap()
    );
}

#[test]
fn default_full_render_matches_the_pre_denoise_slider_bytes() {
    // This digest and the collision-resistant spot checks were recorded
    // before #227 moved automatic Color NR out of the cached head. They
    // pin the untouched DevelopSettings::default() output independently
    // of any same-code fresh-vs-cached comparison after the refactor.
    let raw = synth_raw(24, 20, 4095, [2.0, 1.0, 1.45, 1.0], None, |x, y| {
        let base = 280 + ((x * 173 + y * 97 + x * y * 19) % 2600);
        let speckle = ((x * 41 + y * 67 + x * y * 11) % 181) as i32 - 90;
        let value = match (x % 2, y % 2) {
            (0, 0) => base as i32 + speckle,
            (1, 1) => base as i32 - speckle,
            _ => base as i32,
        };
        value.clamp(0, 4095) as u16
    });
    let image = render(&raw, &DevelopSettings::default(), &RenderParams::full()).image;
    let digest = image
        .rgba
        .iter()
        .fold(0xcbf29ce484222325u64, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        });
    let pixel = |x: usize, y: usize| -> [u8; 4] {
        image.rgba[(y * image.width + x) * 4..][..4]
            .try_into()
            .unwrap()
    };
    assert_eq!(
        (
            digest,
            [pixel(0, 0), pixel(7, 5), pixel(13, 11), pixel(23, 19)]
        ),
        (
            10_783_494_936_781_902_025,
            [
                [198, 0, 199, 255],
                [255, 238, 255, 255],
                [243, 0, 226, 255],
                [245, 0, 222, 255],
            ],
        )
    );
}

#[test]
fn region_render_matches_the_same_rect_of_a_full_render() {
    // Non-uniform content so a mislocated region couldn't pass by luck.
    let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
        (100 + x * 37 + y * 53) as u16
    });
    let full = render(&raw, &DevelopSettings::default(), &RenderParams::full());
    let (rx, ry, rw, rh) = (5, 3, 7, 9);
    let region = render(
        &raw,
        &DevelopSettings::default(),
        &RenderParams::for_region(rx, ry, rw, rh),
    );
    assert_eq!((region.image.width, region.image.height), (rw, rh));
    for y in 0..rh {
        for x in 0..rw {
            let f = ((ry + y) * full.image.width + rx + x) * 4;
            let r = (y * rw + x) * 4;
            assert_eq!(
                full.image.rgba[f..f + 4],
                region.image.rgba[r..r + 4],
                "pixel ({x},{y}) differs from the full render"
            );
        }
    }
}

#[test]
fn region_is_clamped_to_the_roi() {
    let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 250);
    let out = render(
        &raw,
        &DevelopSettings::default(),
        &RenderParams::for_region(6, 6, 100, 100),
    );
    assert_eq!((out.image.width, out.image.height), (2, 2));
}

#[test]
fn crop_changes_output_dims() {
    let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 250);
    let settings = DevelopSettings {
        crop: Some(Crop {
            x: 0.25,
            y: 0.0,
            width: 0.5,
            height: 1.0,
            angle: 0.0,
        }),
        ..Default::default()
    };
    let out = render(&raw, &settings, &RenderParams::full());
    assert_eq!((out.image.width, out.image.height), (4, 8));
}

#[test]
fn orientation_override_swaps_dims() {
    // A 90° override turns an 8x4 render into 4x8.
    let raw = synth_raw(8, 4, 1000, [1.0; 4], None, |_, _| 250);
    let settings = DevelopSettings {
        orientation: Some(Orientation::Rotate90),
        ..Default::default()
    };
    let out = render(&raw, &settings, &RenderParams::full());
    assert_eq!((out.image.width, out.image.height), (4, 8));
}

#[test]
fn exif_orientation_is_applied_by_default() {
    // EXIF orientation alone (no edits) must orient the output: an 8x4 sensor
    // shot at Rotate90 renders upright as 4x8.
    let mut raw = synth_raw(8, 4, 1000, [1.0; 4], None, |_, _| 250);
    raw.metadata.orientation = Orientation::Rotate90;
    let out = render(&raw, &DevelopSettings::default(), &RenderParams::full());
    assert_eq!((out.image.width, out.image.height), (4, 8));
}

use crate::develop::{
    BrushStroke, ColorGrade, CombineOp, GradeWheel, LocalAdjustments, Mask, MaskComponent,
    MaskGeometry, RangeChannel, RangeMask, StrokePoint,
};

/// A hard-edged giant dot (radius 2× the long edge): full `1.0` coverage
/// over any frame, carrying `adjustments`.
fn full_mask(adjustments: LocalAdjustments) -> Mask {
    Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Brush {
            strokes: vec![BrushStroke {
                points: vec![StrokePoint {
                    pos: [0.5, 0.5],
                    pressure: 1.0,
                }],
                size: 2.0,
                feather: 0.0,
                flow: 1.0,
                density: 1.0,
                erase: false,
                auto_mask: false,
            }],
        })],
        adjustments,
        invert: false,
        opacity: 1.0,
    }
}

#[test]
fn full_coverage_mask_reproduces_the_global_tone_and_color_sliders() {
    // The #83 equivalence discipline, extended to masks: a mask covering
    // every pixel whose adjustments equal the global sliders must render
    // **byte-identically** — same ToneCurve LUT, same ColorAdjust, same
    // sampling, just scoped by coverage. Linear profile so no base-look
    // chroma/tone terms complicate the comparison.
    let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
        (80 + x * 23 + y * 31) as u16
    });
    let adj = LocalAdjustments {
        contrast: 30.0,
        highlights: -20.0,
        shadows: 25.0,
        whites: 10.0,
        blacks: -15.0,
        saturation: 20.0,
        vibrance: -10.0,
        ..Default::default()
    };
    let mut global = linear_settings();
    global.contrast = adj.contrast;
    global.highlights = adj.highlights;
    global.shadows = adj.shadows;
    global.whites = adj.whites;
    global.blacks = adj.blacks;
    global.saturation = adj.saturation;
    global.vibrance = adj.vibrance;
    let mut masked = linear_settings();
    masked.masks = vec![full_mask(adj)];
    let a = render(&raw, &global, &RenderParams::full());
    let b = render(&raw, &masked, &RenderParams::full());
    assert_eq!(a.image.rgba, b.image.rgba);
}

#[test]
fn full_coverage_grade_mask_reproduces_the_global_wheels() {
    let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
        (80 + x * 23 + y * 31) as u16
    });
    let grade = ColorGrade {
        shadows: GradeWheel {
            hue: 205.0,
            sat: 55.0,
            luma: -8.0,
        },
        midtones: GradeWheel {
            hue: 30.0,
            sat: 18.0,
            luma: 5.0,
        },
        highlights: GradeWheel {
            hue: 42.0,
            sat: 48.0,
            luma: 10.0,
        },
        global: GradeWheel {
            hue: 310.0,
            sat: 7.0,
            luma: 0.0,
        },
        blending: 35.0,
        balance: 12.0,
    };
    let mut global = linear_settings();
    global.color_grade = grade;
    let mut masked = linear_settings();
    masked.masks = vec![full_mask(LocalAdjustments {
        color_grade: grade,
        ..Default::default()
    })];
    let global = render(&raw, &global, &RenderParams::full());
    let masked = render(&raw, &masked, &RenderParams::full());
    assert_eq!(global.image.rgba, masked.image.rgba);
}

#[test]
fn inert_grade_hue_keeps_render_bytes_unchanged() {
    let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
        (80 + x * 23 + y * 31) as u16
    });
    let base = render(&raw, &linear_settings(), &RenderParams::full());
    let mut spun = linear_settings();
    spun.color_grade.shadows.hue = 217.0;
    spun.color_grade.midtones.hue = 81.0;
    spun.color_grade.highlights.hue = 33.0;
    spun.color_grade.global.hue = 295.0;
    spun.color_grade.blending = 95.0;
    spun.color_grade.balance = -70.0;
    let out = render(&raw, &spun, &RenderParams::full());
    assert_eq!(base.image.rgba, out.image.rgba);
}

#[test]
fn grade_pass_preserves_endpoints_and_tint_luma() {
    let pass = GradePass::from_grade(&ColorGrade {
        shadows: GradeWheel {
            hue: 205.0,
            sat: 100.0,
            luma: -100.0,
        },
        midtones: GradeWheel {
            hue: 30.0,
            sat: 100.0,
            luma: 100.0,
        },
        highlights: GradeWheel {
            hue: 75.0,
            sat: 100.0,
            luma: -100.0,
        },
        global: GradeWheel {
            hue: 310.0,
            sat: 100.0,
            luma: 100.0,
        },
        ..Default::default()
    })
    .unwrap();
    assert_eq!(pass.apply([0.0; 3]), [0.0; 3]);
    assert_eq!(pass.apply([1.0; 3]), [1.0; 3]);

    let tint_only = GradePass::from_grade(&ColorGrade {
        global: GradeWheel {
            hue: 215.0,
            sat: 100.0,
            luma: 0.0,
        },
        ..Default::default()
    })
    .unwrap();
    let input = [0.5; 3];
    let out = tint_only.apply(input);
    assert!(
        (display_luma(out) - display_luma(input)).abs() <= 1e-3,
        "{input:?} -> {out:?}"
    );
}

#[test]
fn grade_band_weights_respond_to_blending_and_balance() {
    let shadow = |blending| {
        GradePass::from_grade(&ColorGrade {
            shadows: GradeWheel {
                hue: 200.0,
                sat: 100.0,
                ..Default::default()
            },
            blending,
            ..Default::default()
        })
        .unwrap()
    };
    let hard = shadow(0.0);
    assert_ne!(hard.apply([0.1; 3]), [0.1; 3]);
    assert_eq!(hard.apply([0.9; 3]), [0.9; 3]);
    let broad_delta = {
        let out = shadow(100.0).apply([0.5; 3]);
        (out[0] - 0.5).abs() + (out[1] - 0.5).abs() + (out[2] - 0.5).abs()
    };
    let hard_delta = {
        let out = hard.apply([0.5; 3]);
        (out[0] - 0.5).abs() + (out[1] - 0.5).abs() + (out[2] - 0.5).abs()
    };
    assert!(
        broad_delta > hard_delta + 0.01,
        "{broad_delta} <= {hard_delta}"
    );

    let highlight_delta = |balance| {
        let pass = GradePass::from_grade(&ColorGrade {
            highlights: GradeWheel {
                hue: 35.0,
                sat: 100.0,
                ..Default::default()
            },
            blending: 0.0,
            balance,
            ..Default::default()
        })
        .unwrap();
        let out = pass.apply([0.55; 3]);
        (out[0] - 0.55).abs() + (out[1] - 0.55).abs() + (out[2] - 0.55).abs()
    };
    assert!(
        highlight_delta(100.0) > highlight_delta(0.0) + 0.01,
        "positive balance should give highlights more reach"
    );
}

#[test]
fn full_coverage_dehaze_mask_reproduces_the_global_slider() {
    // Dehaze is a value-domain veil term plus a chroma gain, not a spatial
    // op, so scoping it to a mask must be *exact*, not approximate: a mask
    // covering every pixel has to render byte-identically to the global
    // slider. Both signs — the positive and negative veil branches are
    // separate code paths, and only the positive one clamps.
    let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
        (80 + x * 23 + y * 31) as u16
    });
    for amount in [40.0, -40.0] {
        let mut global = linear_settings();
        global.dehaze = amount;
        let mut masked = linear_settings();
        masked.masks = vec![full_mask(LocalAdjustments {
            dehaze: amount,
            ..Default::default()
        })];
        let a = render(&raw, &global, &RenderParams::full());
        let b = render(&raw, &masked, &RenderParams::full());
        assert_eq!(
            a.image.rgba, b.image.rgba,
            "local dehaze {amount:+} diverged from the global slider"
        );
    }
}

#[test]
fn local_color_sliders_change_only_the_covered_region() {
    // Temp/Tint/Hue have no global counterpart to compare against (see
    // `local_wb_gains`), so the contract they *do* have to meet is
    // containment: they change covered pixels and leave the rest of the
    // frame byte-identical to a render with no mask at all.
    let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
        (300 + x * 37 + y * 13) as u16
    });
    let base = render(&raw, &linear_settings(), &RenderParams::full());
    let mut masked = linear_settings();
    // A linear gradient running right-to-left: coverage clamps to 1 at and
    // past `end` and to 0 at and before `start`, so this is full coverage
    // at the left edge, ramping to none by a third of the way across —
    // leaving the right edge firmly outside any falloff.
    masked.masks = vec![Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Linear {
            start: [0.33, 0.5],
            end: [0.0, 0.5],
        })],
        adjustments: LocalAdjustments {
            temp: 60.0,
            tint: -40.0,
            hue: 35.0,
            ..Default::default()
        },
        invert: false,
        opacity: 1.0,
    }];
    let out = render(&raw, &masked, &RenderParams::full());
    let stride = out.image.width * 4;

    // Covered: the leftmost column must have moved.
    let left_changed = (0..out.image.height).any(|y| {
        base.image.rgba[y * stride..y * stride + 3] != out.image.rgba[y * stride..y * stride + 3]
    });
    assert!(left_changed, "local temp/tint/hue changed nothing");

    // Uncovered: the rightmost column must be untouched.
    for y in 0..out.image.height {
        let x0 = y * stride + (out.image.width - 1) * 4;
        assert_eq!(
            base.image.rgba[x0..x0 + 4],
            out.image.rgba[x0..x0 + 4],
            "row {y}: local color leaked outside the mask"
        );
    }
}

/// A hard-edged Rect mask covering the right half of the frame
/// (`x >= width/2`), feather 0 — the containment fixture shared by the
/// Local Sharpness and Local Noise tests below.
fn right_half_mask(adjustments: LocalAdjustments) -> Mask {
    Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Rect {
            min: [0.5, 0.0],
            max: [1.0, 1.0],
            feather: 0.0,
        })],
        adjustments,
        invert: false,
        opacity: 1.0,
    }
}

#[test]
fn local_sharpness_only_affects_the_covered_half_and_sharpens_its_edge() {
    // Local Sharpness is a whole-image spatial pass blended back in by
    // coverage, unlike the per-pixel color/tone masks above — so the
    // contract to prove is the same containment plus the classic
    // unsharp-mask signature (overshoot) actually landing on the covered
    // side. Global sharpen off so only the local pass is in play.
    let raw = step_raw(); // step edge at x = 12 of a 24-wide frame
    let mut settings = linear_settings();
    settings.sharpen = Sharpen {
        amount: 0.0,
        ..Default::default()
    };
    let base = render(&raw, &settings, &RenderParams::full()).image;

    let mut masked = settings.clone();
    masked.masks = vec![right_half_mask(LocalAdjustments {
        sharpness: 100.0,
        ..Default::default()
    })];
    let out = render(&raw, &masked, &RenderParams::full()).image;

    // Uncovered (dark, left) half is untouched, including the pixels
    // right up to the mask's own hard edge.
    for y in 0..out.height {
        for x in 0..12 {
            let i = (y * out.width + x) * 4;
            assert_eq!(
                base.rgba[i..i + 4],
                out.rgba[i..i + 4],
                "local sharpness leaked into the uncovered half at ({x},{y})"
            );
        }
    }
    // Covered (bright) side of the step overshoots, the same signature
    // `sharpening_overshoots_at_edges_and_leaves_flat_areas_alone` checks
    // for the global pass.
    let px = |img: &RenderedImage, x: usize, y: usize| img.rgba[(y * img.width + x) * 4];
    assert!(
        px(&out, 13, 8) > px(&base, 13, 8),
        "covered side of the edge should overshoot"
    );
}

#[test]
fn local_noise_only_affects_the_covered_half_and_denoises() {
    // Chroma speckle straight on the mosaic (same construction as
    // `built_in_chroma_nr_flattens_speckle_but_strength_zero_keeps_it`),
    // covering the whole frame so both halves start out equally noisy.
    // Global Color NR off so only the mask's own Local Noise amount can
    // be responsible for any flattening.
    let n = 64usize;
    let mut state = 99u32;
    let mut noise = vec![0i32; n * n];
    for v in noise.iter_mut() {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        *v = ((state >> 8) % 200) as i32 - 100;
    }
    let raw = synth_raw(n, n, 1000, [1.0; 4], None, |x, y| {
        let nz = noise[y * n + x];
        let v = match (x % 2, y % 2) {
            (0, 0) => 500 + nz,
            (1, 1) => 500 - nz,
            _ => 500,
        };
        v.clamp(0, 1000) as u16
    });
    let mut settings = linear_settings();
    settings.color_nr = 0.0;
    // Global capture-sharpen is on by default (`Sharpen::default`) and is
    // a spatial pass that reads a few neighboring pixels — left on, its
    // Gaussian blur would smear the covered half's denoising a pixel or
    // two across the mask boundary and break the containment check below
    // for reasons that have nothing to do with Local Noise. Off isolates
    // the one effect this test is about.
    settings.sharpen = Sharpen {
        amount: 0.0,
        ..Default::default()
    };
    let base = render(&raw, &settings, &RenderParams::full()).image;

    let mut masked = settings.clone();
    masked.masks = vec![right_half_mask(LocalAdjustments {
        noise: 100.0,
        ..Default::default()
    })];
    let out = render(&raw, &masked, &RenderParams::full()).image;

    // Uncovered (left) half is byte-identical to the no-mask render.
    for y in 0..out.height {
        for x in 0..n / 2 {
            let i = (y * out.width + x) * 4;
            assert_eq!(
                base.rgba[i..i + 4],
                out.rgba[i..i + 4],
                "local noise leaked into the uncovered half at ({x},{y})"
            );
        }
    }

    // Covered (right) half: mean |R - B| speckle spread must drop sharply
    // relative to the same half of the unmasked render.
    let rb_spread = |img: &RenderedImage, xs: std::ops::Range<usize>| -> f32 {
        let mut sum = 0.0f32;
        let mut count = 0usize;
        for y in 0..img.height {
            for x in xs.clone() {
                let i = (y * img.width + x) * 4;
                sum += (img.rgba[i] as f32 - img.rgba[i + 2] as f32).abs();
                count += 1;
            }
        }
        sum / count as f32
    };
    let base_spread = rb_spread(&base, n / 2..n);
    let out_spread = rb_spread(&out, n / 2..n);
    assert!(
        out_spread < base_spread / 3.0,
        "local noise should flatten speckle in the covered half: {out_spread:.2} vs {base_spread:.2}"
    );
}

#[test]
fn local_wb_gains_preserve_neutral_luma_and_direction() {
    for (temp, tint) in [(300., 0.), (0., 300.), (-300., -300.), (300., 300.)] {
        let gains = local_wb_gains(temp, tint);
        assert!(gains.iter().all(|g| g.is_finite() && *g > 0.));
        assert_ne!(gains, local_wb_gains(temp / 3., tint / 3.));
    }
    let luma = |g: [f32; 3]| 0.2126 * g[0] + 0.7152 * g[1] + 0.0722 * g[2];

    // At rest the mapping is exactly the identity, so a mask that never
    // touches Temp/Tint cannot perturb a single pixel.
    let rest = local_wb_gains(0.0, 0.0);
    for gain in rest {
        assert!((gain - 1.0).abs() < 1e-6, "at-rest gains {rest:?}");
    }

    for (temp, tint) in [(100.0, 0.0), (-100.0, 0.0), (0.0, 100.0), (55.0, -30.0)] {
        let g = local_wb_gains(temp, tint);
        assert!(
            (luma(g) - 1.0).abs() < 1e-5,
            "temp {temp}, tint {tint}: gains {g:?} shift luma to {}",
            luma(g)
        );
        assert!(g.iter().all(|&v| v >= 0.0), "negative gain in {g:?}");
    }

    // Direction: +temp warms (red over blue), −temp cools, +tint pushes
    // magenta by pulling green down.
    assert!(local_wb_gains(80.0, 0.0)[0] > local_wb_gains(80.0, 0.0)[2]);
    assert!(local_wb_gains(-80.0, 0.0)[0] < local_wb_gains(-80.0, 0.0)[2]);
    assert!(local_wb_gains(0.0, 80.0)[1] < 1.0);
    assert!(local_wb_gains(0.0, -80.0)[1] > 1.0);
}

#[test]
fn full_coverage_exposure_mask_approximates_the_global_slider() {
    // Local exposure applies its gain display-referred (folded into the
    // mask LUT); the linear gain commutes with the color matrix but not
    // with the highlight clip or the LUT grid, so on unclipped content
    // it matches the global slider within one 8-bit step. Sharpening off:
    // its unsharp mask would amplify that sub-step difference.
    let raw = synth_raw(16, 16, 4000, [1.0; 4], None, |x, y| {
        (200 + x * 9 + y * 11) as u16
    });
    let mut global = linear_settings();
    global.exposure = 1.0;
    global.sharpen.amount = 0.0;
    let mut masked = linear_settings();
    masked.sharpen.amount = 0.0;
    masked.masks = vec![full_mask(LocalAdjustments {
        exposure: 1.0,
        ..Default::default()
    })];
    let a = render(&raw, &global, &RenderParams::full());
    let b = render(&raw, &masked, &RenderParams::full());
    let worst = a
        .image
        .rgba
        .iter()
        .zip(&b.image.rgba)
        .map(|(&x, &y)| (x as i16 - y as i16).unsigned_abs())
        .max()
        .unwrap();
    assert!(worst <= 1, "exposure mask off by {worst} 8-bit steps");
}

#[test]
fn identity_and_unpainted_masks_change_nothing() {
    // Masks that cannot affect a pixel — identity adjustments, no
    // strokes, or zero opacity — must leave the render byte-identical
    // (and cost nothing: LocalPass::build rejects them before
    // rasterizing).
    let raw = synth_raw(12, 12, 1000, [1.0; 4], None, |x, y| {
        (150 + x * 17 + y * 29) as u16
    });
    let base = render(&raw, &DevelopSettings::default(), &RenderParams::full());
    let strong = LocalAdjustments {
        exposure: 2.0,
        ..Default::default()
    };
    let with = DevelopSettings {
        masks: vec![
            full_mask(LocalAdjustments::default()),
            Mask {
                name: None,
                components: vec![MaskComponent::new(MaskGeometry::Brush { strokes: vec![] })],
                adjustments: strong,
                invert: false,
                opacity: 1.0,
            },
            Mask {
                opacity: 0.0,
                ..full_mask(strong)
            },
        ],
        ..Default::default()
    };
    let out = render(&raw, &with, &RenderParams::full());
    assert_eq!(base.image.rgba, out.image.rgba);
}

#[test]
fn mask_application_order_changes_overlapping_output() {
    // Two full-coverage masks with opposite strong exposure. A pixel crushed
    // to black can't be brightened back and a pixel blown to white can't be
    // fully recovered, so applying -EV then +EV differs from +EV then -EV.
    // Swapping the two masks therefore changes the render — locking the
    // render tail's sequential, Vec-order mask application (#242).
    let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |x, y| {
        (200 + x * 20 + y * 20) as u16
    });
    let bright = full_mask(LocalAdjustments {
        exposure: 5.0,
        ..Default::default()
    });
    let dark = full_mask(LocalAdjustments {
        exposure: -5.0,
        ..Default::default()
    });
    let ab = DevelopSettings {
        masks: vec![bright.clone(), dark.clone()],
        ..Default::default()
    };
    let ba = DevelopSettings {
        masks: vec![dark, bright],
        ..Default::default()
    };
    let out_ab = render(&raw, &ab, &RenderParams::full());
    let out_ba = render(&raw, &ba, &RenderParams::full());
    assert_ne!(
        out_ab.image.rgba, out_ba.image.rgba,
        "swapping the order of two overlapping masks must change the render"
    );
}

#[test]
fn range_refinement_gates_the_local_effect_by_luminance() {
    // Left half dark, right half bright.
    let raw = synth_raw(
        8,
        8,
        1000,
        [1.0; 4],
        None,
        |x, _| if x < 4 { 50 } else { 950 },
    );
    let mut masked = full_mask(LocalAdjustments {
        exposure: 2.0,
        ..Default::default()
    });
    // Restrict the +2 EV to the bright half via a hard luminance band.
    masked.components[0].range = Some(RangeMask {
        channel: RangeChannel::Luminance,
        low: 0.5,
        high: 1.0,
        feather: 0.0,
    });
    let mut with = linear_settings();
    with.masks = vec![masked];
    let plain = linear_settings();

    let a = render(&raw, &plain, &RenderParams::full());
    let b = render(&raw, &with, &RenderParams::full());
    let at = |img: &[u8], x: usize, y: usize| img[(y * 8 + x) * 4] as i16;
    // Bright half (x=6) gets the masked exposure; dark half (x=1) is gated out.
    assert!(
        at(&b.image.rgba, 6, 4) > at(&a.image.rgba, 6, 4),
        "bright pixel receives +2 EV"
    );
    assert_eq!(
        at(&b.image.rgba, 1, 4),
        at(&a.image.rgba, 1, 4),
        "dark pixel excluded by the range"
    );
}

#[test]
fn opacity_scales_the_local_effect() {
    let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 200);
    let px = |opacity: Option<f32>| -> u8 {
        let mut s = linear_settings();
        if let Some(op) = opacity {
            let mut m = full_mask(LocalAdjustments {
                exposure: 1.0,
                ..Default::default()
            });
            m.opacity = op;
            s.masks = vec![m];
        }
        let out = render(&raw, &s, &RenderParams::full());
        out.image.rgba[(4 * 8 + 4) * 4]
    };
    let (none, half, full) = (px(None), px(Some(0.5)), px(Some(1.0)));
    assert!(
        none < half && half < full,
        "half-opacity +1EV must land strictly between: {none} < {half} < {full}"
    );
}

#[test]
fn masks_anchor_to_the_oriented_frame() {
    // An 8x4 sensor shot at Rotate90 displays as 4x8. A small +2EV dot
    // painted at the *final* frame's top-center must brighten there —
    // i.e. the stroke is anchored to the image the user sees, not to
    // sensor coordinates. (Sharpening off so the comparison is purely
    // local.)
    let mut raw = synth_raw(8, 4, 1000, [1.0; 4], None, |_, _| 200);
    raw.metadata.orientation = Orientation::Rotate90;
    let mut plain = linear_settings();
    plain.sharpen.amount = 0.0;
    let mut masked = plain.clone();
    masked.masks = vec![Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Brush {
            strokes: vec![BrushStroke {
                points: vec![StrokePoint {
                    pos: [0.5, 0.125],
                    pressure: 1.0,
                }],
                size: 0.15,
                feather: 0.0,
                flow: 1.0,
                density: 1.0,
                erase: false,
                auto_mask: false,
            }],
        })],
        adjustments: LocalAdjustments {
            exposure: 2.0,
            ..Default::default()
        },
        invert: false,
        opacity: 1.0,
    }];
    let a = render(&raw, &plain, &RenderParams::full());
    let b = render(&raw, &masked, &RenderParams::full());
    assert_eq!((b.image.width, b.image.height), (4, 8));
    let diff = |x: usize, y: usize| -> i16 {
        let i = (y * 4 + x) * 4;
        b.image.rgba[i] as i16 - a.image.rgba[i] as i16
    };
    assert!(diff(2, 1) > 0, "dot must brighten the final frame's top");
    assert_eq!(diff(2, 6), 0, "bottom of the frame untouched");
    assert_eq!(diff(0, 7), 0, "far corner untouched");
}

#[test]
fn masked_adjustment_stays_on_the_content_when_the_crop_changes() {
    // AC1 (#270): a mask anchored to the frame it was authored under must
    // keep brightening the same image content after the settings' crop
    // changes to a tighter, aspect-changed window. 64x64 uniform raw; the
    // stroke is anchored to the identity crop at working pixel (32, 16).
    let raw = synth_raw(64, 64, 1000, [1.0; 4], None, |_, _| 200);
    let anchor = Crop::default();
    let mask = Mask {
        name: None,
        components: vec![MaskComponent::anchored(
            MaskGeometry::Brush {
                strokes: vec![BrushStroke {
                    points: vec![StrokePoint {
                        pos: [0.5, 0.25],
                        pressure: 1.0,
                    }],
                    size: 0.15,
                    feather: 0.0,
                    flow: 1.0,
                    density: 1.0,
                    erase: false,
                    auto_mask: false,
                }],
            },
            CombineOp::Add,
            anchor,
        )],
        adjustments: LocalAdjustments {
            exposure: 2.0,
            ..Default::default()
        },
        invert: false,
        opacity: 1.0,
    };

    let mut plain = linear_settings();
    plain.sharpen.amount = 0.0;
    let mut masked = plain.clone();
    masked.masks = vec![mask];

    // At the anchor's own crop (no crop applied), the dot lands exactly
    // at the working pixel it was painted on.
    let a = render(&raw, &plain, &RenderParams::full());
    let b = render(&raw, &masked, &RenderParams::full());
    assert_eq!((b.image.width, b.image.height), (64, 64));
    let diff_a = |x: usize, y: usize| -> i16 {
        let i = (y * 64 + x) * 4;
        b.image.rgba[i] as i16 - a.image.rgba[i] as i16
    };
    assert!(diff_a(32, 16) > 0, "dot must brighten its painted content");
    assert_eq!(diff_a(0, 0), 0, "far corner untouched at the anchor crop");

    // A tighter, aspect-changed crop: an exact-pixel 32x24 window at
    // source offset (16, 0), aspect 4:3 vs. the anchor's 1:1. The same
    // content pixel (32,16) is now crop-local pixel (16,16). Before this
    // fix, a crop change re-interpreted the stroke's stored numbers
    // against the new crop's frame instead of anchoring them, so the
    // brightened spot would slide to a different pixel (here, (16,8) —
    // see the fail-check performed by hand before this test was kept).
    let tight = Crop {
        x: 0.25,
        y: 0.0,
        width: 0.5,
        height: 0.375,
        angle: 0.0,
    };
    plain.crop = Some(tight);
    masked.crop = Some(tight);
    let a2 = render(&raw, &plain, &RenderParams::full());
    let b2 = render(&raw, &masked, &RenderParams::full());
    assert_eq!((b2.image.width, b2.image.height), (32, 24));
    let diff_b = |x: usize, y: usize| -> i16 {
        let i = (y * 32 + x) * 4;
        b2.image.rgba[i] as i16 - a2.image.rgba[i] as i16
    };
    assert!(
        diff_b(16, 16) > 0,
        "the same content must still be brightened after the crop changes"
    );
    assert_eq!(diff_b(0, 0), 0, "far corner untouched under the new crop");
    assert_eq!(
        diff_b(31, 23),
        0,
        "opposite far corner untouched under the new crop"
    );
}

#[test]
fn masked_region_render_matches_the_same_rect_of_a_full_render() {
    // The region == full-rect invariant survives a feathered,
    // partial-coverage mask: coverage is a pure function of whole-frame
    // position, so the region sees the identical values.
    let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
        (100 + x * 37 + y * 53) as u16
    });
    let s = DevelopSettings {
        masks: vec![Mask {
            name: None,
            components: vec![MaskComponent::new(MaskGeometry::Brush {
                strokes: vec![BrushStroke {
                    points: vec![StrokePoint {
                        pos: [0.4, 0.5],
                        pressure: 1.0,
                    }],
                    size: 0.25,
                    feather: 1.0,
                    flow: 1.0,
                    density: 1.0,
                    erase: false,
                    auto_mask: false,
                }],
            })],
            adjustments: LocalAdjustments {
                exposure: 1.5,
                saturation: 30.0,
                ..Default::default()
            },
            invert: false,
            opacity: 0.8,
        }],
        ..Default::default()
    };
    let full = render(&raw, &s, &RenderParams::full());
    let (rx, ry, rw, rh) = (5, 3, 7, 9);
    let region = render(&raw, &s, &RenderParams::for_region(rx, ry, rw, rh));
    assert_eq!((region.image.width, region.image.height), (rw, rh));
    for y in 0..rh {
        for x in 0..rw {
            let f = ((ry + y) * full.image.width + rx + x) * 4;
            let r = (y * rw + x) * 4;
            assert_eq!(
                full.image.rgba[f..f + 4],
                region.image.rgba[r..r + 4],
                "pixel ({x},{y}) differs from the full render"
            );
        }
    }
}

#[test]
fn auto_mask_brush_gates_on_the_pre_local_image() {
    // A 16x16 sensor with a hard dark/bright split at x=8 (values vary
    // only by x, so demosaic reproduces the step as neutral gray on both
    // sides). Both halves stay well under the white level so a +2EV local
    // exposure never clips either one to pure white — a clipped pixel
    // can't show whether it was gated or not. An auto-mask stroke
    // centered on the dark half, sized to overrun the split, must
    // brighten the dark side and leave the bright side exactly untouched
    // — the gate rejects it at rasterize time.
    let raw = synth_raw(
        16,
        16,
        1000,
        [1.0; 4],
        None,
        |x, _| if x < 8 { 20 } else { 240 },
    );
    let mut plain = linear_settings();
    plain.sharpen.amount = 0.0;

    let auto_stroke = BrushStroke {
        points: vec![StrokePoint {
            pos: [0.25, 0.5],
            pressure: 1.0,
        }],
        size: 0.75,
        feather: 0.0,
        flow: 1.0,
        density: 1.0,
        erase: false,
        auto_mask: true,
    };
    let build = |stroke: BrushStroke| {
        let mut s = plain.clone();
        s.masks = vec![Mask {
            name: None,
            components: vec![MaskComponent::new(MaskGeometry::Brush {
                strokes: vec![stroke],
            })],
            adjustments: LocalAdjustments {
                exposure: 2.0,
                ..Default::default()
            },
            invert: false,
            opacity: 1.0,
        }];
        s
    };

    let plain_out = render(&raw, &plain, &RenderParams::full()).image;
    let masked_out = render(&raw, &build(auto_stroke.clone()), &RenderParams::full()).image;

    let px = |img: &RenderedImage, x: usize, y: usize| -> [u8; 4] {
        let i = (y * img.width + x) * 4;
        [
            img.rgba[i],
            img.rgba[i + 1],
            img.rgba[i + 2],
            img.rgba[i + 3],
        ]
    };

    assert!(
        px(&masked_out, 2, 8)[0] > px(&plain_out, 2, 8)[0],
        "dark side must brighten under the auto-masked stroke"
    );
    assert_eq!(
        px(&masked_out, 13, 8),
        px(&plain_out, 13, 8),
        "bright side must be exactly unchanged: the auto-mask gate rejected it"
    );

    // The same geometric stroke with auto_mask off *does* bleed onto the
    // bright side, so the assertion above isn't vacuously true.
    let mut off_stroke = auto_stroke;
    off_stroke.auto_mask = false;
    let unguarded_out = render(&raw, &build(off_stroke), &RenderParams::full()).image;
    assert_ne!(
        px(&unguarded_out, 13, 8),
        px(&plain_out, 13, 8),
        "without auto mask the same stroke must bleed onto the bright side"
    );
}

#[test]
fn rendered_mask_coverage_is_pixel_aware_and_applies_opacity_once() {
    let raw = synth_raw(
        16,
        16,
        1000,
        [1.0; 4],
        None,
        |x, _| if x < 8 { 20 } else { 240 },
    );
    let mask = Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Brush {
            strokes: vec![BrushStroke {
                points: vec![
                    StrokePoint {
                        pos: [0.15, 0.5],
                        pressure: 1.0,
                    },
                    StrokePoint {
                        pos: [0.85, 0.5],
                        pressure: 1.0,
                    },
                ],
                size: 0.2,
                feather: 0.0,
                flow: 1.0,
                density: 1.0,
                erase: false,
                auto_mask: true,
            }],
        })],
        adjustments: LocalAdjustments::default(),
        invert: false,
        opacity: 0.5,
    };
    let settings = DevelopSettings {
        masks: vec![mask.clone()],
        ..linear_settings()
    };
    let renderer = CpuRenderer::default();
    let working = renderer
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let rendered = renderer
        .render_mask_coverage(&working, &raw, &settings, &mask, None)
        .unwrap();

    let at = |x: usize, y: usize| rendered.coverage[y * rendered.width + x];
    assert_eq!((rendered.width, rendered.height), (16, 16));
    assert!(
        (at(3, 8) - 0.5).abs() < 1e-6,
        "full geometric coverage must carry mask opacity exactly once"
    );
    assert_eq!(
        at(13, 8),
        0.0,
        "the render-derived overlay must reject the opposite side of the edge"
    );
}

#[test]
fn rendered_mask_coverage_aligns_with_final_orientation() {
    let mut raw = synth_raw(8, 4, 1000, [1.0; 4], None, |_, _| 200);
    raw.metadata.orientation = Orientation::Rotate90;
    let mask = Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Brush {
            strokes: vec![BrushStroke {
                points: vec![StrokePoint {
                    pos: [0.5, 0.125],
                    pressure: 1.0,
                }],
                size: 0.15,
                feather: 0.0,
                flow: 1.0,
                density: 1.0,
                erase: false,
                auto_mask: false,
            }],
        })],
        adjustments: LocalAdjustments::default(),
        invert: false,
        opacity: 1.0,
    };
    let settings = DevelopSettings {
        masks: vec![mask.clone()],
        ..linear_settings()
    };
    let renderer = CpuRenderer::default();
    let working = renderer
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let rendered = renderer
        .render_mask_coverage(&working, &raw, &settings, &mask, None)
        .unwrap();

    assert_eq!((rendered.width, rendered.height), (4, 8));
    assert!(rendered.coverage[rendered.width + 2] > 0.0);
    assert_eq!(rendered.coverage[6 * rendered.width + 2], 0.0);
}

#[test]
fn rendered_mask_coverage_reserves_none_for_cancellation() {
    let raw = synth_raw(4, 4, 1000, [1.0; 4], None, |_, _| 200);
    let mask = full_mask(LocalAdjustments::default());
    let settings = DevelopSettings {
        masks: vec![mask.clone()],
        ..Default::default()
    };
    let renderer = CpuRenderer::default();
    let working = renderer
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let cancel = AtomicBool::new(true);
    assert!(renderer
        .render_mask_coverage(&working, &raw, &settings, &mask, Some(&cancel))
        .is_none());
}

#[test]
fn existing_brush_masks_render_identically_after_auto_mask() {
    // AC3: a plain brush mask (no auto_mask, no range) must still
    // reproduce the equivalent global tone/color sliders bit-for-bit —
    // the same #83 equivalence discipline as
    // `full_coverage_mask_reproduces_the_global_tone_and_color_sliders`,
    // now exercised through the auto-mask-aware code paths. Paired with
    // `masks_without_range_or_auto_mask_need_no_pixels` (develop.rs),
    // which proves `needs_pixels() == false` for this exact mask shape,
    // so "the old path is literally untouched" is mechanical, not visual.
    let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
        (90 + x * 19 + y * 27) as u16
    });
    let adj = LocalAdjustments {
        contrast: 18.0,
        highlights: -12.0,
        shadows: 20.0,
        whites: 8.0,
        blacks: -10.0,
        saturation: 15.0,
        vibrance: -8.0,
        ..Default::default()
    };
    let mask = full_mask(adj);
    assert!(!mask.needs_pixels(), "plain brush mask needs no pixels");

    let mut global = linear_settings();
    global.contrast = adj.contrast;
    global.highlights = adj.highlights;
    global.shadows = adj.shadows;
    global.whites = adj.whites;
    global.blacks = adj.blacks;
    global.saturation = adj.saturation;
    global.vibrance = adj.vibrance;
    let mut masked = linear_settings();
    masked.masks = vec![mask];

    let a = render(&raw, &global, &RenderParams::full());
    let b = render(&raw, &masked, &RenderParams::full());
    assert_eq!(a.image.rgba, b.image.rgba);
}

/// Settings that bypass the base look: the fitted Camera profile is
/// deliberately not hue-neutral (WB trim + look matrix), so pipeline
/// -neutrality tests (demosaic/CFA correctness) render Linear.
fn linear_settings() -> DevelopSettings {
    DevelopSettings {
        profile: Profile::Linear,
        ..Default::default()
    }
}

#[test]
fn uniform_mosaic_renders_neutral_gray() {
    // Identity color matrix + neutral WB: a flat mosaic must come out with
    // R == G == B at every pixel (the normalize/invert chain is hue-neutral).
    let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 300);
    let out = render(&raw, &linear_settings(), &RenderParams::full());
    for px in out.image.rgba.chunks_exact(4) {
        assert!(
            px[0].abs_diff(px[1]) <= 1 && px[1].abs_diff(px[2]) <= 1,
            "expected gray, got {px:?}"
        );
    }
}

#[test]
fn xtrans_uniform_mosaic_renders_neutral_gray() {
    // 6×6 X-Trans, flat field, identity matrix + neutral WB. The generalized
    // 36-cell CFA table and the pattern-sized full-res demosaic must still
    // resolve R == G == B everywhere — every output pixel has to see all
    // three colors (a regression here would leave a channel at 0 = colored).
    let mut raw = synth_raw(12, 12, 1000, [1.0; 4], None, |_, _| 300);
    raw.metadata.cfa_pattern = XTRANS.into();
    let out = render(&raw, &linear_settings(), &RenderParams::full());
    assert_eq!((out.image.width, out.image.height), (12, 12));
    for px in out.image.rgba.chunks_exact(4) {
        assert!(
            px[0].abs_diff(px[1]) <= 1 && px[1].abs_diff(px[2]) <= 1,
            "expected gray on X-Trans flat field, got {px:?}"
        );
    }
}

#[test]
fn xtrans_downsampled_renders_without_color_cast() {
    // The downsampled (block) path bumps its window to a full pattern period
    // for non-Bayer CFAs; a flat X-Trans field must stay neutral there too.
    let mut raw = synth_raw(24, 24, 1000, [1.0; 4], None, |_, _| 300);
    raw.metadata.cfa_pattern = XTRANS.into();
    let out = render(
        &raw,
        &linear_settings(),
        &RenderParams::for_max_dim(&raw, 8),
    );
    for px in out.image.rgba.chunks_exact(4) {
        assert!(
            px[0].abs_diff(px[1]) <= 1 && px[1].abs_diff(px[2]) <= 1,
            "expected gray on downsampled X-Trans, got {px:?}"
        );
    }
}

#[test]
fn built_in_chroma_nr_flattens_speckle_but_strength_zero_keeps_it() {
    // Chroma speckle straight on the mosaic: R sites lifted, B sites cut
    // by a deterministic per-pixel noise, G sites clean — demosaiced,
    // that's color noise with flat luma. The default (NR on) render must
    // come out far more neutral than a strength-0 render of the same
    // mosaic. Linear profile so base-look chroma trims don't interfere.
    let mut state = 99u32;
    let mut noise = vec![0i32; 64 * 64];
    for n in noise.iter_mut() {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        *n = ((state >> 8) % 200) as i32 - 100;
    }
    let raw = synth_raw(64, 64, 1000, [1.0; 4], None, |x, y| {
        let n = noise[y * 64 + x];
        let v = match (x % 2, y % 2) {
            (0, 0) => 500 + n, // R site (RGGB)
            (1, 1) => 500 - n, // B site
            _ => 500,          // G sites
        };
        v.clamp(0, 1000) as u16
    });
    let mean_rb_spread = |strength: f32| -> f32 {
        let renderer = CpuRenderer {
            calibration: Calibration {
                chroma_nr_strength: strength,
                ..Default::default()
            },
            ..Default::default()
        };
        let out = renderer
            .render(&raw, &linear_settings(), &RenderParams::full())
            .unwrap();
        let sum: f32 = out
            .image
            .rgba
            .chunks_exact(4)
            .map(|px| (px[0] as f32 - px[2] as f32).abs())
            .sum();
        sum / (out.image.width * out.image.height) as f32
    };
    let (denoised, raw_spread) = (mean_rb_spread(1.0), mean_rb_spread(0.0));
    assert!(
        denoised < raw_spread / 3.0,
        "chroma NR should flatten speckle: {denoised:.2} vs {raw_spread:.2} without"
    );
}

#[test]
fn mhc_is_exact_on_flat_fields_for_all_bayer_orders() {
    // Every MHC correction term is a Laplacian (zero on constants), so a
    // flat field must come back exactly flat — for any Bayer order, since
    // the kernels are chosen by mosaic geometry, not an assumed RGGB.
    for pattern in ["RGGB", "BGGR", "GRBG", "GBRG"] {
        let mut raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 300);
        raw.metadata.cfa_pattern = pattern.into();
        let frame = Frame::new(&raw);
        for y in 2..6 {
            for x in 2..6 {
                for ch in frame.demosaic_mhc(x, y) {
                    assert!(
                        (ch - 0.3).abs() < 1e-5,
                        "{pattern} at ({x},{y}) not flat: {ch}"
                    );
                }
            }
        }
    }
}

#[test]
fn non_bayer_2x2_patterns_keep_the_bilinear_path() {
    // A 2×2 whose Gs aren't on a diagonal isn't a Bayer mosaic; the MHC
    // kernels' geometry assumptions wouldn't hold, so Frame classifies
    // once at construction and full-res dispatch stays plain bilinear.
    let mut raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 300);
    raw.metadata.cfa_pattern = "RGRG".into();
    assert!(!Frame::new(&raw).bayer);
    for pattern in ["RGGB", "BGGR", "GRBG", "GBRG"] {
        let mut raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 300);
        raw.metadata.cfa_pattern = pattern.into();
        assert!(Frame::new(&raw).bayer, "{pattern} must classify as Bayer");
    }
}

#[test]
fn mhc_reproduces_a_linear_ramp_exactly() {
    // The kernels are symmetric with unit gain, so any affine field is
    // reproduced exactly — the no-op sanity between flat and edge cases.
    let raw = synth_raw(12, 12, 1000, [1.0; 4], None, |x, y| {
        (100 + 20 * x + 10 * y) as u16
    });
    let frame = Frame::new(&raw);
    for y in 2..10 {
        for x in 2..10 {
            let want = (100 + 20 * x + 10 * y) as f32 / 1000.0;
            for ch in frame.demosaic_mhc(x, y) {
                assert!(
                    (ch - want).abs() < 1e-4,
                    "ramp at ({x},{y}): got {ch}, want {want}"
                );
            }
        }
    }
}

#[test]
fn mhc_leaves_less_false_color_than_bilinear_on_a_step_edge() {
    // A neutral diagonal step edge — the classic zipper case: the scene
    // has no color, so any R/G/B spread in the reconstruction is false
    // color, the artifact class MHC exists to reduce (#89's feather moiré
    // at macro scale). (On a purely axis-aligned step the two methods'
    // aggregate spread happens to coincide; the diagonal separates them.)
    let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |x, y| {
        if x + y < 16 {
            200
        } else {
            800
        }
    });
    let frame = Frame::new(&raw);
    let spread = |rgb: [f32; 3]| {
        rgb.iter().fold(f32::MIN, |a, &b| a.max(b)) - rgb.iter().fold(f32::MAX, |a, &b| a.min(b))
    };
    let (mut mhc, mut bil) = (0.0f32, 0.0f32);
    for y in 2..14 {
        for x in 2..14 {
            mhc += spread(frame.demosaic_mhc(x, y));
            bil += spread(frame.demosaic_bilinear(x, y));
        }
    }
    assert!(
        mhc < bil,
        "MHC should cut edge false color: mhc {mhc:.4} vs bilinear {bil:.4}"
    );
}

#[test]
fn exposure_brightens() {
    let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 200);
    let dark = render(&raw, &DevelopSettings::default(), &RenderParams::full());
    let bright = render(
        &raw,
        &DevelopSettings {
            exposure: 1.0,
            ..Default::default()
        },
        &RenderParams::full(),
    );
    let mean = |o: &RenderOutput| {
        o.image
            .rgba
            .iter()
            .step_by(4)
            .map(|&v| v as u64)
            .sum::<u64>()
    };
    assert!(mean(&bright) > mean(&dark), "+1EV should brighten");
}

#[test]
fn white_balance_shifts_channels() {
    // Boosting the red multiplier must raise red relative to blue.
    let raw = synth_raw(8, 8, 1000, [2.0, 1.0, 1.0, 1.0], None, |_, _| 300);
    let out = render(&raw, &DevelopSettings::default(), &RenderParams::full());
    let px = &out.image.rgba[0..4];
    assert!(px[0] > px[2], "red-weighted WB should make R>B, got {px:?}");
}

#[test]
fn custom_wb_warms_and_cools() {
    // Custom WB neutralizes the chosen illuminant: a higher Kelvin (bluer
    // illuminant) is corrected with more red / less blue than a lower one.
    let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 300);
    let warm = render(
        &raw,
        &DevelopSettings {
            white_balance: WhiteBalance::Custom {
                temperature: 9000.0,
                tint: 0.0,
            },
            ..Default::default()
        },
        &RenderParams::full(),
    );
    let cool = render(
        &raw,
        &DevelopSettings {
            white_balance: WhiteBalance::Custom {
                temperature: 3000.0,
                tint: 0.0,
            },
            ..Default::default()
        },
        &RenderParams::full(),
    );
    assert!(
        warm.image.rgba[0] >= cool.image.rgba[0] && warm.image.rgba[2] <= cool.image.rgba[2],
        "warmer temp should not be bluer: warm={:?} cool={:?}",
        &warm.image.rgba[0..4],
        &cool.image.rgba[0..4]
    );
}

#[path = "render_picker_tests.rs"]
mod picker_tests;

#[test]
fn as_shot_equals_custom_at_calibrated_label() {
    // #38: a Custom WB seeded with the calibrated as-shot *label* must
    // produce the same neutralizing multipliers as As-shot — i.e.
    // `Calibration::as_shot_wb_label` is the exact inverse of the Custom
    // anchoring in `effective_wb`. This is what lets the develop UI show
    // the as-shot temp/tint and seed Custom on switch without any visible
    // change (the acceptance criterion "As-shot ↔ Custom is identical").
    let raw = synth_raw(4, 4, 4095, [2.0, 1.0, 1.5, 1.0], None, |_, _| 1000);
    let calib = Calibration::default();
    let (t0, tint0) = raw.as_shot_temp_tint();
    let (label_temp, label_tint) = calib.as_shot_wb_label(t0, tint0);

    let as_shot = DevelopSettings {
        white_balance: WhiteBalance::AsShot,
        ..Default::default()
    };
    let custom = DevelopSettings {
        white_balance: WhiteBalance::Custom {
            temperature: label_temp,
            tint: label_tint,
        },
        ..Default::default()
    };

    let wb_as_shot = effective_wb(&raw, &as_shot, &calib, None, None);
    let wb_custom = effective_wb(&raw, &custom, &calib, None, None);
    for i in 0..3 {
        assert!(
            (wb_as_shot[i] - wb_custom[i]).abs() < 1e-3,
            "channel {i}: as-shot {} vs custom(label) {} should match",
            wb_as_shot[i],
            wb_custom[i]
        );
    }
}

#[test]
fn downsample_halves_resolution() {
    let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 250);
    let out = render(
        &raw,
        &DevelopSettings::default(),
        &RenderParams {
            downsample: 2,
            ..Default::default()
        },
    );
    assert_eq!((out.image.width, out.image.height), (4, 4));
    assert_eq!(out.image.rgba.len(), 4 * 4 * 4);
}

#[test]
fn for_max_dim_picks_downsample() {
    let raw = synth_raw(8, 8, 1000, [1.0; 4], None, |_, _| 250);
    let p = RenderParams::for_max_dim(&raw, 4);
    assert_eq!(p.downsample, 2);
    let out = render(&raw, &DevelopSettings::default(), &p);
    assert_eq!((out.image.width, out.image.height), (4, 4));
}

#[test]
fn active_area_crops_render() {
    // 8×8 sensor, valid 4×4 region offset by (2,2).
    let raw = synth_raw(8, 8, 1000, [1.0; 4], Some([2, 2, 4, 4]), |_, _| 250);
    let out = render(&raw, &DevelopSettings::default(), &RenderParams::full());
    assert_eq!((out.image.width, out.image.height), (4, 4));
}

#[test]
fn block_and_bilinear_agree_on_flat_field() {
    // On a perfectly flat field both demosaic paths must yield the same color.
    let raw = synth_raw(8, 8, 1000, [1.5, 1.0, 1.2, 1.0], None, |_, _| 400);
    let full = render(&raw, &DevelopSettings::default(), &RenderParams::full());
    let half = render(
        &raw,
        &DevelopSettings::default(),
        &RenderParams {
            downsample: 2,
            ..Default::default()
        },
    );
    assert_eq!(&full.image.rgba[0..3], &half.image.rgba[0..3]);
}

/// Red channel of the first rendered pixel for a flat gray raw at `fill`.
fn red_at(fill: u16, settings: &DevelopSettings) -> u8 {
    let raw = synth_raw(8, 8, 1000, [1.0; 4], None, move |_, _| fill);
    render(&raw, settings, &RenderParams::full()).image.rgba[0]
}

// Raw fills that land clearly below / above the tone-curve pivot *after* the
// base-profile baseline exposure, so the slider-direction tests below aren't
// masked by clipping. Re-check if `Calibration::base_exposure_ev` changes
// materially.
const DARK_FILL: u16 = 80;
const BRIGHT_FILL: u16 = 350;

#[test]
fn base_profile_curve_keeps_endpoints_and_pivot() {
    let calib = Calibration::default();
    let base = MonotoneSpline::new(&BASE_CURVE_XS, &calib.base_curve);
    let apply = |v: f32| base.eval(v);
    assert!(apply(0.0).abs() < 1e-6);
    assert!((apply(1.0) - 1.0).abs() < 1e-6);
    // The fitted curve isn't pinned at the pivot, but mid-gray stays close.
    assert!((apply(0.5) - 0.5).abs() < 0.05, "mid-gray ~fixed");
    // Adds contrast: darkens below the pivot, brightens above.
    assert!(apply(0.25) < 0.25 && apply(0.75) > 0.75);
}

#[test]
fn default_render_applies_the_base_look() {
    // With the base profile, a default render is *not* a flat passthrough:
    // a mid-low tone is lifted by the baseline exposure well above its bare
    // gamma-encoded value.
    let bare = (color::srgb_gamma(0.30) * 255.0) as u8;
    assert!(
        red_at(300, &DevelopSettings::default()) > bare + 10,
        "baseline exposure should lift the default render"
    );
}

#[test]
fn linear_profile_bypasses_the_base_look() {
    // Profile::Linear restores the bare scene-linear→sRGB render: no
    // baseline exposure, no base curve — a flat passthrough at defaults.
    let linear = DevelopSettings {
        profile: Profile::Linear,
        ..Default::default()
    };
    let bare = (color::srgb_gamma(0.30) * 255.0 + 0.5) as u8;
    assert_eq!(red_at(300, &linear), bare);
    assert!(red_at(300, &DevelopSettings::default()) > red_at(300, &linear));
}

#[test]
fn contrast_steepens_and_flattens_tones() {
    let base = DevelopSettings::default();
    let more = DevelopSettings {
        contrast: 80.0,
        ..Default::default()
    };
    let less = DevelopSettings {
        contrast: -80.0,
        ..Default::default()
    };
    // A dark tone (below the 0.5 pivot) darkens with +contrast, lifts with −.
    assert!(red_at(DARK_FILL, &more) < red_at(DARK_FILL, &base));
    assert!(red_at(DARK_FILL, &less) > red_at(DARK_FILL, &base));
    // A bright tone (above the pivot) brightens with +contrast.
    assert!(red_at(BRIGHT_FILL, &more) > red_at(BRIGHT_FILL, &base));
}

#[test]
fn whites_and_blacks_remap_endpoints() {
    let base = DevelopSettings::default();
    let crush = DevelopSettings {
        blacks: -100.0,
        ..Default::default()
    };
    let lift = DevelopSettings {
        whites: 100.0,
        ..Default::default()
    };
    assert!(
        red_at(DARK_FILL, &crush) < red_at(DARK_FILL, &base),
        "−blacks crushes"
    );
    assert!(
        red_at(BRIGHT_FILL, &lift) > red_at(BRIGHT_FILL, &base),
        "+whites brightens"
    );
}

#[test]
fn highlights_and_shadows_target_their_regions() {
    let base = DevelopSettings::default();
    let lift_sh = DevelopSettings {
        shadows: 100.0,
        ..Default::default()
    };
    let recover_hi = DevelopSettings {
        highlights: -100.0,
        ..Default::default()
    };
    assert!(
        red_at(DARK_FILL, &lift_sh) > red_at(DARK_FILL, &base),
        "+shadows lifts darks"
    );
    assert!(
        red_at(BRIGHT_FILL, &recover_hi) < red_at(BRIGHT_FILL, &base),
        "−highlights recovers brights"
    );
}

#[test]
fn saturation_grayscales_and_boosts() {
    // Red-weighted WB makes a chromatic pixel (R>G,B). Keep the fill low so
    // the base-profile baseline exposure doesn't clip channels to 255 (which
    // would mask the chroma spread).
    let raw = synth_raw(8, 8, 1000, [2.0, 1.0, 1.4, 1.0], None, |_, _| 50);
    let spread = |s: &DevelopSettings| {
        let px = render(&raw, s, &RenderParams::full()).image.rgba;
        px[0].abs_diff(px[2])
    };
    let base = spread(&DevelopSettings::default());
    let gray = spread(&DevelopSettings {
        saturation: -100.0,
        ..Default::default()
    });
    // +25, not +100: the fitted +saturation response is strong enough
    // that a full boost clips this pixel's red to 255, which *narrows*
    // the spread — the direction check needs an unclipped boost.
    let boosted = spread(&DevelopSettings {
        saturation: 25.0,
        ..Default::default()
    });
    assert_eq!(gray, 0, "−100 saturation is grayscale");
    assert!(boosted > base, "+saturation widens channel spread");
}

/// The whole point of #83: one cached demosaic head, developed with many
/// different settings, must be byte-identical to rendering each setting from
/// scratch. This is what guarantees the live-preview cache never serves a
/// stale result and that the split is a true no-op vs. the fused pipeline.
#[test]
fn cached_head_matches_a_fresh_render_for_every_edit() {
    // A non-flat, chromatic mosaic so tone/color/WB edits actually differ.
    let raw = synth_raw(24, 16, 1000, [1.6, 1.0, 1.3, 1.0], None, |x, y| {
        120 + ((x * 7 + y * 13) % 400) as u16
    });
    let r = CpuRenderer::default();
    let edits = [
        DevelopSettings::default(),
        DevelopSettings {
            exposure: 0.8,
            ..Default::default()
        },
        DevelopSettings {
            contrast: 45.0,
            shadows: 30.0,
            ..Default::default()
        },
        DevelopSettings {
            saturation: -60.0,
            vibrance: 40.0,
            ..Default::default()
        },
        DevelopSettings {
            white_balance: WhiteBalance::Custom {
                temperature: 7200.0,
                tint: 8.0,
            },
            ..Default::default()
        },
        DevelopSettings {
            orientation: Some(Orientation::Rotate90),
            ..Default::default()
        },
    ];
    for ds in [1usize, 2, 3] {
        let params = RenderParams {
            downsample: ds,
            ..Default::default()
        };
        // One head, reused for every edit — the cache path.
        let head = r.working_image(&raw, &params, None).unwrap();
        for s in &edits {
            let cached = r.render_working(&head, &raw, s, None).unwrap();
            let fresh = r.render(&raw, s, &params).unwrap().image;
            assert_eq!(
                cached, fresh,
                "cached-head render must equal a fresh render (ds={ds}, settings={s:?})"
            );
        }
    }
}

#[test]
fn chroma_guard_keeps_ai_bypass_cached_pixels_and_region_coordinates() {
    let raw = noisy_detail_raw();
    let cpu = CpuRenderer::default();
    let mut head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let plate = AiPlate::new(64, 64, vec![[1200, 1800, 320]; 4096]).unwrap();
    assert!(cpu.set_ai_plate(&mut head, Some(plate)));
    let mut settings = DevelopSettings {
        color_nr: 60.,
        luma_nr: 35.,
        ..Default::default()
    };
    settings.ai_denoise.enabled = true;
    let original = head.clone();
    let old = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
    let new = |s: &DevelopSettings| render_chroma_working(&cpu, &head, &raw, s).unwrap();
    assert_eq!(old(&settings), new(&settings));
    settings.ai_denoise.enabled = false;
    settings.color_nr = 0.;
    assert_eq!(old(&settings), new(&settings));
    settings.color_nr = 60.;
    settings.sharpen.amount = 0.;
    let full = new(&settings);
    let params = RenderParams::for_region(17, 13, 19, 27);
    let region = cpu.working_image(&raw, &params, None).unwrap();
    let part = render_chroma_working(&cpu, &region, &raw, &settings).unwrap();
    assert_eq!(part, crop_rendered(full, 17, 13, 19, 27));
    assert_eq!(head, original);
    let small = cpu
        .working_image(&raw, &RenderParams::for_max_dim(&raw, 32), None)
        .unwrap();
    assert!(render_chroma_working(&cpu, &small, &raw, &settings).is_err());
}

fn noisy_detail_raw() -> DecodedRaw {
    synth_raw(64, 64, 4095, [1.7, 1.0, 1.3, 1.0], None, |x, y| {
        let base = 1200 + ((x * 29 + y * 43 + x * y * 3) % 900) as i32;
        let chroma = ((x * 61 + y * 31 + x * y * 17) % 301) as i32 - 150;
        let luma = ((x * 47 + y * 73 + x * y * 13) % 81) as i32 - 40;
        let value = match (x % 2, y % 2) {
            (0, 0) => base + chroma + luma,
            (1, 1) => base - chroma + luma,
            _ => base + luma,
        };
        value.clamp(0, 4095) as u16
    })
}

fn nr_settings(color_nr: f32, luma_nr: f32) -> DevelopSettings {
    DevelopSettings {
        profile: Profile::Linear,
        color_nr,
        luma_nr,
        sharpen: Sharpen {
            amount: 0.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn one_cached_head_renders_distinct_nr_amounts_and_matches_fresh() {
    let raw = noisy_detail_raw();
    let renderer = CpuRenderer::default();
    let params = RenderParams::full();
    let head = renderer.working_image(&raw, &params, None).unwrap();
    let settings = [
        nr_settings(0.0, 0.0),
        nr_settings(25.0, 0.0),
        nr_settings(100.0, 0.0),
        nr_settings(25.0, 100.0),
    ];
    let cached: Vec<RenderedImage> = settings
        .iter()
        .map(|s| {
            let from_head = renderer.render_working(&head, &raw, s, None).unwrap();
            let fresh = renderer.render(&raw, s, &params).unwrap().image;
            assert_eq!(from_head, fresh);
            from_head
        })
        .collect();
    assert_ne!(cached[0], cached[1], "Color 0 and 25 must differ");
    assert_ne!(
        cached[1], cached[2],
        "Color above 25 must keep changing output"
    );
    assert_ne!(cached[1], cached[3], "Luminance 0 and 100 must differ");
}

#[test]
fn nr_boundaries_keep_full_and_region_renders_byte_identical() {
    let raw = noisy_detail_raw();
    let (rx, ry, rw, rh) = (17, 11, 29, 31);
    let mut local = nr_settings(0., 0.);
    local.upgrade_process();
    local.masks.push(full_mask(LocalAdjustments {
        noise: 63.,
        ..Default::default()
    }));
    let mut sharpened = nr_settings(60., 35.);
    sharpened.upgrade_process();
    sharpened.luma_detail = 88.;
    sharpened.luma_contrast = 65.;
    sharpened.sharpen.amount = 40.;
    for settings in [
        local,
        sharpened,
        nr_settings(0.0, 0.0),
        nr_settings(25.0, 0.0),
        nr_settings(100.0, 0.0),
        nr_settings(25.0, 100.0),
    ] {
        let full = render(&raw, &settings, &RenderParams::full()).image;
        let region = render(&raw, &settings, &RenderParams::for_region(rx, ry, rw, rh)).image;
        assert_eq!((region.width, region.height), (rw, rh));
        for y in 0..rh {
            for x in 0..rw {
                let fi = ((ry + y) * full.width + rx + x) * 4;
                let ri = (y * rw + x) * 4;
                assert_eq!(
                    full.rgba[fi..fi + 4],
                    region.rgba[ri..ri + 4],
                    "NR region collision at ({x},{y}) for {settings:?}"
                );
            }
        }
    }
}

#[test]
fn v2_luma_retention_ignores_disabled_manual_filters_and_leaves_masks_independent() {
    let raw = noisy_detail_raw();
    for downsample in [1, 2, 4] {
        let params = RenderParams {
            downsample,
            region: None,
        };
        let compare = |settings: &DevelopSettings| {
            let mut changed = settings.clone();
            changed.luma_detail = 95.;
            changed.luma_contrast = 75.;
            assert_eq!(
                render(&raw, settings, &params).image,
                render(&raw, &changed, &params).image
            );
        };
        let mut edit = nr_settings(45., 75.);
        compare(&edit); // V1
        edit.upgrade_process();
        edit.ai_denoise.enabled = true;
        compare(&edit);
        edit.ai_denoise.enabled = false;
        edit.luma_nr = 0.;
        compare(&edit);
        edit.masks.push(full_mask(LocalAdjustments {
            noise: 70.,
            ..Default::default()
        }));
        compare(&edit);
        edit.color_nr = 0.;
        let masked = render(&raw, &edit, &params).image;
        edit.color_detail = 90.;
        edit.color_smoothness = 12.;
        assert_eq!(masked, render(&raw, &edit, &params).image);
    }
}

#[test]
fn v2_preview_applies_global_and_local_noise_on_the_same_grid() {
    let raw = noisy_detail_raw();
    let mut strong = nr_settings(60., 60.);
    strong.upgrade_process();
    let mut none = nr_settings(0., 0.);
    none.upgrade_process();
    let mut local = none.clone();
    local.masks.push(full_mask(LocalAdjustments {
        noise: 60.,
        ..Default::default()
    }));
    for downsample in [2, 4, 8] {
        let params = RenderParams {
            downsample,
            region: None,
        };
        let full = render(&raw, &strong, &params).image;
        assert_ne!(full, render(&raw, &none, &params).image);
        assert_eq!(full, render(&raw, &local, &params).image);
        let tile = RenderParams {
            downsample,
            region: Some((16, 8, 32, 24)),
        };
        let crop = |image| {
            crop_rendered(
                image,
                16 / downsample,
                8 / downsample,
                32 / downsample,
                24 / downsample,
            )
        };
        let expected = crop(full);
        assert_eq!(expected, render(&raw, &strong, &tile).image);
        assert_eq!(expected, render(&raw, &local, &tile).image);
        let mut tuned = strong.clone();
        tuned.luma_detail = 80.;
        tuned.luma_contrast = 65.;
        tuned.color_detail = 85.;
        tuned.color_smoothness = 93.;
        assert_eq!(
            crop(render(&raw, &tuned, &params).image),
            render(&raw, &tuned, &tile).image
        );
    }
}

#[test]
fn coarse_heads_safely_skip_full_resolution_nr() {
    let raw = noisy_detail_raw();
    let params = RenderParams {
        downsample: 2,
        ..Default::default()
    };
    let off = render(&raw, &nr_settings(0.0, 0.0), &params).image;
    let strong = render(&raw, &nr_settings(100.0, 100.0), &params).image;
    assert_eq!(off, strong);
}

#[test]
fn range_masks_and_final_output_share_the_denoised_camera_pixel() {
    for process in [ProcessVersion::V1, ProcessVersion::V2] {
        check_denoised_range(process, false);
    }
    check_denoised_range(ProcessVersion::V2, true);
}

fn check_denoised_range(process: ProcessVersion, adaptive: bool) {
    let raw = noisy_detail_raw();
    let mut plain = nr_settings(25.0, 0.0);
    plain.process_version = process;
    if adaptive {
        plain.adaptive_tone = true;
        plain.highlights = -85.;
        plain.shadows = 60.;
    }
    let mut strong = plain.clone();
    strong.luma_nr = 100.;
    let plain_image = render(&raw, &plain, &RenderParams::full()).image;
    let strong_image = render(&raw, &strong, &RenderParams::full()).image;

    let ((pixel_index, channel), delta) = (0..strong_image.width * strong_image.height)
        .flat_map(|i| (0..3).map(move |channel| (i, channel)))
        .filter(|&(i, channel)| (20..=210).contains(&strong_image.rgba[i * 4 + channel]))
        .map(|(i, channel)| {
            (
                (i, channel),
                strong_image.rgba[i * 4 + channel].abs_diff(plain_image.rgba[i * 4 + channel]),
            )
        })
        .max_by_key(|&(_, delta)| delta)
        .unwrap();
    assert!(
        delta >= 3,
        "fixture needs a visible luma-NR pixel collision"
    );

    let center = strong_image.rgba[pixel_index * 4 + channel] as f32 / 255.0;
    let half_width = 1.5 / 255.0;
    let mut mask = full_mask(LocalAdjustments {
        exposure: 0.5,
        ..Default::default()
    });
    mask.components[0].range = Some(RangeMask {
        channel: [RangeChannel::Red, RangeChannel::Green, RangeChannel::Blue][channel],
        low: center - half_width,
        high: center + half_width,
        feather: 0.0,
    });
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let overlay = cpu
        .render_mask_coverage(&head, &raw, &strong, &mask, None)
        .unwrap();
    assert_eq!(overlay.coverage[pixel_index], 1.);
    let mut ranged = strong;
    ranged.masks = vec![mask];
    let ranged_image = render(&raw, &ranged, &RenderParams::full()).image;
    assert!(
        ranged_image.rgba[pixel_index * 4 + channel] > strong_image.rgba[pixel_index * 4 + channel],
        "range selection derived from the denoised pixel must affect that same output pixel"
    );
}

#[test]
fn process_upgrade_changes_native_nr_without_changing_the_head_or_ai() {
    let raw = noisy_detail_raw();
    let cpu = CpuRenderer::default();
    let params = RenderParams::full();
    let head = cpu.working_image(&raw, &params, None).unwrap();
    let cached = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
    let mut legacy = nr_settings(60., 60.);
    let old = cached(&legacy);
    let mut upgraded = legacy.clone();
    plain_v2(&mut upgraded);
    let new = cached(&upgraded);
    assert_ne!(new.rgba, old.rgba);
    assert_eq!(new, render(&raw, &upgraded, &params).image);
    assert_eq!(old, cached(&legacy));
    let mut local = nr_settings(0., 0.);
    plain_v2(&mut local);
    local.masks.push(full_mask(LocalAdjustments {
        noise: 60.,
        ..Default::default()
    }));
    assert_eq!(new, cached(&local));
    let stop = AtomicBool::new(true);
    assert!(cpu
        .render_working(&head, &raw, &upgraded, Some(&stop))
        .is_none());
    legacy.ai_denoise.enabled = true;
    local.ai_denoise.enabled = true;
    upgraded.ai_denoise.enabled = true;
    // This Linear fixture contains channels above white. Compare AI bypass
    // against zero manual NR for each rendering of those highlights.
    let mut clean = nr_settings(0., 0.);
    plain_v2(&mut clean);
    assert_eq!(cached(&clean), cached(&upgraded));
    assert_eq!(cached(&clean), cached(&local));
    upgraded.smooth_linear_highlights = false;
    local.smooth_linear_highlights = false;
    assert_eq!(cached(&legacy), cached(&upgraded));
    assert_eq!(cached(&legacy), cached(&local));
}

#[test]
fn render_plan_reports_effective_nr_amounts() {
    let settings = DevelopSettings {
        color_nr: f32::NAN,
        luma_nr: 140.0,
        ..Default::default()
    };
    let plan = build_plan(&settings, &Calibration::default());
    let step = plan
        .steps
        .iter()
        .find(|step| step.stage == RenderStage::NoiseReduction)
        .unwrap();
    assert_eq!(
        step.note,
        "Color 25.0, Luminance 100.0 (full-resolution only)"
    );
}

#[test]
fn render_plan_reports_color_grading_status() {
    fn grading_note(plan: &RenderPlan) -> &str {
        &plan
            .steps
            .iter()
            .find(|step| step.stage == RenderStage::ColorGrading)
            .unwrap()
            .note
    }

    let mut settings = DevelopSettings::default();
    let off = build_plan(&settings, &Calibration::default());
    assert_eq!(grading_note(&off), "off");

    settings.color_grade.shadows.sat = 30.0;
    settings.color_grade.global.luma = 12.0;
    settings.color_grade.blending = 65.0;
    settings.color_grade.balance = -20.0;
    let active = build_plan(&settings, &Calibration::default());
    assert_eq!(
        grading_note(&active),
        "active (2 wheels), blending 65, balance -20"
    );
}

#[test]
fn working_head_is_independent_of_settings() {
    // The head takes no settings; building it under wildly different edits
    // must yield the identical buffer (the invariant behind the cache key).
    let raw = synth_raw(16, 16, 1000, [1.4, 1.0, 1.2, 1.0], None, |x, y| {
        50 + ((x + y) * 11 % 500) as u16
    });
    let r = CpuRenderer::default();
    let params = RenderParams {
        downsample: 2,
        ..Default::default()
    };
    let a = r.working_image(&raw, &params, None).unwrap();
    let b = r.working_image(&raw, &params, None).unwrap();
    assert_eq!(a, b);
    // A finer resolution is a different head (different cache entry).
    let full = r.working_image(&raw, &RenderParams::full(), None).unwrap();
    assert_ne!((full.width, full.height), (a.width, a.height));
}

#[test]
fn a_tripped_cancel_abandons_the_render() {
    let raw = synth_raw(16, 16, 1000, [1.0; 4], None, |_, _| 300);
    let r = CpuRenderer::default();
    let params = RenderParams::full();
    let flag = AtomicBool::new(true);
    assert!(
        r.working_image(&raw, &params, Some(&flag)).is_none(),
        "head bails when cancel is already set"
    );
    // Build a real head, then a pre-tripped cancel must abort the tail too.
    let head = r.working_image(&raw, &params, None).unwrap();
    assert!(
        r.render_working(&head, &raw, &DevelopSettings::default(), Some(&flag))
            .is_none(),
        "tail bails when cancel is already set"
    );
    // A live (untripped) flag renders normally.
    let live = AtomicBool::new(false);
    assert!(r
        .render_working(&head, &raw, &DevelopSettings::default(), Some(&live))
        .is_some());

    let strong = DevelopSettings {
        color_nr: 100.0,
        luma_nr: 100.0,
        ..Default::default()
    };
    assert!(
        r.render_working(&head, &raw, &strong, Some(&flag))
            .is_none(),
        "tail cancellation must abandon extra NR filtering"
    );
}

use crate::develop::Sharpen;

/// A vertical step edge (dark left half, bright right half), rendered
/// Linear so the base look doesn't reshape tones under the assertions.
fn step_raw() -> DecodedRaw {
    synth_raw(
        24,
        16,
        1000,
        [1.0; 4],
        None,
        |x, _| {
            if x < 12 {
                100
            } else {
                600
            }
        },
    )
}

#[test]
fn adaptive_tone_keeps_legacy_edits_and_matches_local_sliders_at_each_scale() {
    let raw = noisy_detail_raw();
    let cpu = CpuRenderer::default();
    let mut s = nr_settings(25., 35.);
    s.exposure = -0.8;
    s.whites = 20.;
    s.blacks = -10.;
    s.highlights = -80.;
    s.shadows = 60.;
    assert!(!s.to_json().unwrap().contains("adaptive_tone"));
    let base = render(&raw, &s, &RenderParams::full()).image;
    s.adaptive_tone = true;
    assert_eq!(base, render(&raw, &s, &RenderParams::full()).image);
    s.upgrade_process();
    assert_eq!(
        DevelopSettings::from_json(&s.to_json().unwrap()).unwrap(),
        s
    );
    let mut masked = s.clone();
    masked.masks = vec![full_mask(LocalAdjustments {
        highlights: s.highlights,
        shadows: s.shadows,
        ..Default::default()
    })];
    masked.highlights = 0.;
    masked.shadows = 0.;
    for ds in [1, 2, 4] {
        let params = RenderParams {
            downsample: ds,
            region: None,
        };
        let head = cpu.working_image(&raw, &params, None).unwrap();
        let show = |edit| cpu.render_working(&head, &raw, edit, None).unwrap();
        let previous = DevelopSettings {
            adaptive_tone: false,
            ..s.clone()
        };
        let before = show(&previous);
        let full = show(&s);
        assert!(full != before);
        assert!(full == show(&masked), "local and global differ at 1/{ds}");
        assert_eq!(before, show(&previous));
        let expected = crop_rendered(full, 12 / ds, 8 / ds, 32 / ds, 32 / ds);
        let region = RenderParams {
            downsample: ds,
            region: Some((12, 8, 32, 32)),
        };
        assert_eq!(expected, render(&raw, &s, &region).image);
        assert_eq!(expected, render(&raw, &masked, &region).image);
    }
}

#[test]
fn scene_tone_preview_is_opt_in_and_preserves_its_cached_head() {
    let raw = step_raw();
    let cpu = CpuRenderer::default();
    let params = RenderParams::for_max_dim(&raw, 12);
    let head = cpu.working_image(&raw, &params, None).unwrap();
    let base = DevelopSettings::default();
    let reference = cpu.render_working(&head, &raw, &base, None).unwrap();
    let probe = |s| scene_tone::preview(&cpu, &head, &raw, s).unwrap();
    assert_eq!(probe(&base), reference);
    let adjusted = probe(&DevelopSettings {
        highlights: -100.,
        shadows: 100.,
        ..base.clone()
    });
    assert!(adjusted.rgba[0] > reference.rgba[0]);
    assert!(adjusted.rgba[40] < reference.rgba[40]);
    assert_eq!(
        cpu.render_working(&head, &raw, &base, None).unwrap(),
        reference
    );
    let region = RenderParams {
        region: Some((0, 0, 8, 8)),
        ..params
    };
    let partial = cpu.working_image(&raw, &region, None).unwrap();
    assert!(scene_tone::preview(&cpu, &partial, &raw, &base).is_none());
}

fn sharpen_settings(sharpen: Sharpen) -> DevelopSettings {
    DevelopSettings {
        profile: Profile::Linear,
        sharpen,
        ..Default::default()
    }
}

/// Red channel at (x, y) of a full-res render.
fn red_px(raw: &DecodedRaw, s: &DevelopSettings, x: usize, y: usize) -> u8 {
    let img = render(raw, s, &RenderParams::full()).image;
    img.rgba[(y * img.width + x) * 4]
}

#[test]
fn region_renders_sharpen_at_their_true_resolution() {
    // The sigma comes from the head's recorded downsample, not its width:
    // a narrow full-res region must still sharpen (inferring the scale
    // from the width used to collapse the sigma and silently skip the
    // pass, so region-based metrics measured an unsharpened pipeline).
    let raw = step_raw();
    let region = RenderParams::for_region(8, 4, 8, 8); // spans the edge
    let on = render(
        &raw,
        &sharpen_settings(Sharpen {
            amount: 150.0,
            ..Default::default()
        }),
        &region,
    );
    let off = render(
        &raw,
        &sharpen_settings(Sharpen {
            amount: 0.0,
            ..Default::default()
        }),
        &region,
    );
    assert_ne!(
        on.image, off.image,
        "sharpening must apply inside a full-res region render"
    );
}

#[test]
fn sharpening_overshoots_at_edges_and_leaves_flat_areas_alone() {
    let raw = step_raw();
    let off = sharpen_settings(Sharpen {
        amount: 0.0,
        ..Default::default()
    });
    let on = sharpen_settings(Sharpen {
        amount: 150.0,
        ..Default::default()
    });
    // Classic unsharp-mask signature at the edge (x = 11|12, mid row):
    // undershoot on the dark side, overshoot on the bright side.
    assert!(
        red_px(&raw, &on, 10, 8) < red_px(&raw, &off, 10, 8),
        "dark side of the edge should undershoot"
    );
    assert!(
        red_px(&raw, &on, 13, 8) > red_px(&raw, &off, 13, 8),
        "bright side of the edge should overshoot"
    );
    // Far from the edge the high-pass is zero: flat areas are untouched.
    assert_eq!(red_px(&raw, &on, 2, 8), red_px(&raw, &off, 2, 8));
    assert_eq!(red_px(&raw, &on, 21, 8), red_px(&raw, &off, 21, 8));
}

#[test]
fn masking_suppresses_sharpening_below_the_edge_threshold() {
    let raw = step_raw();
    let off = render(
        &raw,
        &sharpen_settings(Sharpen {
            amount: 0.0,
            ..Default::default()
        }),
        &RenderParams::full(),
    )
    .image;
    let diff_vs_off = |masking: f32| -> u8 {
        let img = render(
            &raw,
            &sharpen_settings(Sharpen {
                amount: 150.0,
                masking,
                ..Default::default()
            }),
            &RenderParams::full(),
        )
        .image;
        img.rgba
            .iter()
            .zip(&off.rgba)
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap()
    };
    let unmasked = diff_vs_off(0.0);
    let masked = diff_vs_off(100.0);
    assert!(unmasked >= 5, "unmasked sharpening must move edge pixels");
    assert!(
        masked < unmasked,
        "masking 100 must suppress this soft edge: masked {masked} vs unmasked {unmasked}"
    );
}

#[test]
fn sharpen_mask_overlay_is_white_unmasked_black_when_off() {
    let raw = step_raw();
    let r = CpuRenderer::default();
    let head = r.working_image(&raw, &RenderParams::full(), None).unwrap();
    let overlay = |sharpen: Sharpen| {
        r.render_sharpen_mask(&head, &raw, &sharpen_settings(sharpen), None)
            .unwrap()
    };

    // Masking 0: everything is sharpened — an all-white overlay.
    let white = overlay(Sharpen::default());
    assert!(white.rgba.chunks_exact(4).all(|px| px[0] == 255));

    // Amount 0: the pass is off — an all-black overlay.
    let black = overlay(Sharpen {
        amount: 0.0,
        ..Default::default()
    });
    assert!(black.rgba.chunks_exact(4).all(|px| px[0] == 0));

    // Masking 100: flat areas go dark (suppressed) — e.g. the corner.
    let masked = overlay(Sharpen {
        masking: 100.0,
        ..Default::default()
    });
    assert_eq!(masked.rgba[0], 0, "flat corner is masked out");
    // The overlay is grayscale (R == G == B) and registers with the render.
    assert_eq!((masked.width, masked.height), (white.width, white.height));
    for px in masked.rgba.chunks_exact(4) {
        assert!(px[0] == px[1] && px[1] == px[2]);
    }
}

#[test]
fn downsampled_previews_skip_sharpening_like_lightroom() {
    // radius 1.0 at downsample 4 → sigma 0.25 < MIN_SHARPEN_SIGMA: the
    // pass is skipped, so the render must be byte-identical to amount 0
    // (Lightroom likewise only shows sharpening near 1:1).
    let raw = step_raw();
    let p = RenderParams {
        downsample: 4,
        ..Default::default()
    };
    let on = render(
        &raw,
        &sharpen_settings(Sharpen {
            amount: 150.0,
            ..Default::default()
        }),
        &p,
    );
    let off = render(
        &raw,
        &sharpen_settings(Sharpen {
            amount: 0.0,
            ..Default::default()
        }),
        &p,
    );
    assert_eq!(on.image, off.image);
}

#[test]
fn sharpen_cancel_bails_between_passes() {
    let raw = step_raw();
    let r = CpuRenderer::default();
    let head = r.working_image(&raw, &RenderParams::full(), None).unwrap();
    let tripped = AtomicBool::new(true);
    assert!(r
        .render_sharpen_mask(&head, &raw, &DevelopSettings::default(), Some(&tripped))
        .is_none());
}

#[test]
fn gaussian_blur_preserves_a_flat_plane() {
    let flat = vec![0.4f32; 8 * 6];
    let out = gaussian_blur(&flat, 8, 6, 1.0, None).unwrap();
    for v in out {
        assert!((v - 0.4).abs() < 1e-5);
    }
}

#[test]
fn vibrance_boosts_chroma() {
    // Dim fill + mild boost: the fitted vibrance response clips a bright
    // pixel's dominant channel at full strength, which would mask the
    // spread widening this asserts.
    let raw = synth_raw(8, 8, 1000, [1.3, 1.0, 1.1, 1.0], None, |_, _| 150);
    let spread = |s: &DevelopSettings| {
        let px = render(&raw, s, &RenderParams::full()).image.rgba;
        px[0].abs_diff(px[2])
    };
    let base = spread(&DevelopSettings::default());
    let vibrant = spread(&DevelopSettings {
        vibrance: 40.0,
        ..Default::default()
    });
    assert!(vibrant > base, "+vibrance widens channel spread");
}
