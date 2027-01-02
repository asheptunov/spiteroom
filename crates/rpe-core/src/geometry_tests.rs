use super::*;

/// All 8 EXIF orientations, for exhaustive search/iteration in tests.
const ALL_ORIENTATIONS: [Orientation; 8] = [
    Orientation::Normal,
    Orientation::MirrorHorizontal,
    Orientation::Rotate180,
    Orientation::MirrorVertical,
    Orientation::MirrorHorizontalRotate270,
    Orientation::Rotate90,
    Orientation::MirrorHorizontalRotate90,
    Orientation::Rotate270,
];

/// 2x3 RGBA image where each pixel's red channel encodes `y*10 + x` so we can
/// track where pixels land after a transform. Green = x, blue = y.
fn ramp(width: usize, height: usize) -> Vec<u8> {
    let mut v = vec![0u8; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let i = (y * width + x) * 4;
            v[i] = (y * 10 + x) as u8;
            v[i + 1] = x as u8;
            v[i + 2] = y as u8;
            v[i + 3] = 255;
        }
    }
    v
}

fn red_at(buf: &[u8], w: usize, x: usize, y: usize) -> u8 {
    buf[(y * w + x) * 4]
}

#[test]
fn orientation_normal_is_unchanged() {
    let src = ramp(2, 3);
    let (out, w, h) = apply_orientation(&src, 2, 3, Orientation::Normal);
    assert_eq!((w, h), (2, 3));
    assert_eq!(out, src);
}

#[test]
fn rotate90_cw_swaps_dims_and_moves_corners() {
    // Source 2x3. Rotate 90 CW -> 3x2. Top-left source (0,0) should land at
    // the top-right of the output.
    let src = ramp(2, 3);
    let (out, w, h) = apply_orientation(&src, 2, 3, Orientation::Rotate90);
    assert_eq!((w, h), (3, 2));
    assert_eq!(red_at(&out, w, w - 1, 0), red_at(&src, 2, 0, 0)); // TL -> TR
    assert_eq!(red_at(&out, w, 0, 0), red_at(&src, 2, 0, h)); // bottom-left src -> TL
}

#[test]
fn scalar_orientation_matches_rgba_pixel_mapping() {
    let scalar = vec![0.0, 0.1, 0.2, 0.3, 0.4, 0.5];
    let rgba: Vec<u8> = scalar
        .iter()
        .flat_map(|v| {
            let byte = (*v * 100.0 + 0.5) as u8;
            [byte, byte, byte, 255]
        })
        .collect();
    for orientation in ALL_ORIENTATIONS {
        let (sv, sw, sh) = apply_orientation_scalar(&scalar, 2, 3, orientation);
        let (rv, rw, rh) = apply_orientation(&rgba, 2, 3, orientation);
        assert_eq!((sw, sh), (rw, rh));
        for (value, pixel) in sv.iter().zip(rv.chunks_exact(4)) {
            assert_eq!((*value * 100.0 + 0.5) as u8, pixel[0]);
        }
    }
}

#[test]
fn mirror_horizontal_flips_x() {
    let src = ramp(2, 3);
    let (out, w, h) = apply_orientation(&src, 2, 3, Orientation::MirrorHorizontal);
    assert_eq!((w, h), (2, 3));
    assert_eq!(red_at(&out, w, 0, 0), red_at(&src, 2, 1, 0));
    assert_eq!(red_at(&out, w, 1, 2), red_at(&src, 2, 0, 2));
    let _ = h;
}

#[test]
fn rotate90_four_times_is_identity() {
    let src = ramp(2, 3);
    let (mut buf, mut w, mut h) = (src.clone(), 2usize, 3usize);
    for _ in 0..4 {
        let (b, nw, nh) = apply_orientation(&buf, w, h, Orientation::Rotate90);
        buf = b;
        w = nw;
        h = nh;
    }
    assert_eq!((w, h), (2, 3));
    assert_eq!(buf, src);
}

#[test]
fn full_frame_crop_zero_angle_roundtrips() {
    let src = ramp(4, 4);
    let crop = Crop::default();
    let (out, w, h) = apply_crop_straighten(&src, 4, 4, &crop);
    assert_eq!((w, h), (4, 4));
    // Zero-angle, full-frame crop samples each pixel center exactly.
    assert_eq!(out, src);
}

#[test]
fn crop_output_size_uses_renderer_rounding() {
    assert_eq!(crop_output_size(7, 5, None), (7, 5));
    assert_eq!(crop_output_size(7, 5, Some(&Crop::default())), (7, 5));
    let crop = Crop {
        width: 0.5,
        height: 0.1,
        angle: 4.0,
        ..Default::default()
    };
    let (_, width, height) = apply_crop_straighten(&ramp(7, 5), 7, 5, &crop);
    assert_eq!((width, height), (4, 1));
    assert_eq!(crop_output_size(7, 5, Some(&crop)), (width, height));
}

#[test]
fn crop_clips_to_rect() {
    // Crop the right half of a 4x4: x=0.5, width=0.5 -> 2 wide, 4 tall.
    let src = ramp(4, 4);
    let crop = Crop {
        x: 0.5,
        y: 0.0,
        width: 0.5,
        height: 1.0,
        angle: 0.0,
    };
    let (out, w, h) = apply_crop_straighten(&src, 4, 4, &crop);
    assert_eq!((w, h), (2, 4));
    // Output (0,0) is source (2,0).
    assert_eq!(red_at(&out, w, 0, 0), red_at(&src, 4, 2, 0));
    assert_eq!(red_at(&out, w, 1, 3), red_at(&src, 4, 3, 3));
}

#[test]
fn scalar_crop_preserves_fractional_coverage() {
    let src = vec![0.0, 0.25, 0.5, 0.75];
    let crop = Crop {
        x: 0.25,
        y: 0.0,
        width: 0.5,
        height: 1.0,
        angle: 0.0,
    };
    let (out, w, h) = apply_crop_straighten_scalar(&src, 4, 1, &crop);
    assert_eq!((w, h), (2, 1));
    assert_eq!(out, vec![0.25, 0.5]);
}

#[test]
fn straighten_positive_angle_rotates_clockwise() {
    // A positive straighten angle rotates the framing clockwise, so a marker
    // on the right edge should swing toward the bottom. Use a 90° full-frame
    // straighten on a 5x5 and check the brightest output pixel lands in the
    // bottom half (the exact landing smears half a pixel, so locate the peak
    // rather than assert an exact cell).
    let mut src = vec![0u8; 5 * 5 * 4];
    // Mark source (4,2) (right-middle) red.
    let i = (2 * 5 + 4) * 4;
    src[i] = 200;
    src[i + 3] = 255;
    let crop = Crop {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        angle: 90.0,
    };
    let (out, w, h) = apply_crop_straighten(&src, 5, 5, &crop);
    assert_eq!((w, h), (5, 5));
    let (mut peak_y, mut peak_red) = (0usize, 0u8);
    for y in 0..h {
        for x in 0..w {
            let r = red_at(&out, w, x, y);
            if r > peak_red {
                peak_red = r;
                peak_y = y;
            }
        }
    }
    assert!(peak_red > 100, "marker should survive the rotation");
    assert!(
        peak_y >= 3,
        "right-edge marker should swing to the bottom (y={peak_y})"
    );
}

#[test]
fn then_matches_sequential_apply_for_all_64_pairs() {
    // Ground truth: for every (a, b), apply_orientation(apply_orientation(x,
    // a), b) must equal apply_orientation(x, a.then(b)) on an asymmetric
    // ramp. This is what makes the `then` implementation choice safe.
    let src = ramp(2, 3);
    for &a in &ALL_ORIENTATIONS {
        for &b in &ALL_ORIENTATIONS {
            let (once, w1, h1) = apply_orientation(&src, 2, 3, a);
            let (sequential, w2, h2) = apply_orientation(&once, w1, h1, b);
            let (direct, w3, h3) = apply_orientation(&src, 2, 3, a.then(b));
            assert_eq!((w2, h2), (w3, h3), "dims mismatch for {a:?}.then({b:?})");
            assert_eq!(sequential, direct, "pixels mismatch for {a:?}.then({b:?})");
        }
    }
}

#[test]
fn then_group_sanity() {
    use Orientation::*;
    // Normal is a two-sided identity.
    for &o in &ALL_ORIENTATIONS {
        assert_eq!(Normal.then(o), o);
        assert_eq!(o.then(Normal), o);
    }
    // Each mirror applied twice cancels out.
    assert_eq!(MirrorHorizontal.then(MirrorHorizontal), Normal);
    assert_eq!(MirrorVertical.then(MirrorVertical), Normal);
    // Four quarter-turns is a full turn.
    assert_eq!(
        Rotate90.then(Rotate90).then(Rotate90).then(Rotate90),
        Normal
    );
    assert_eq!(Rotate90.then(Rotate90), Rotate180);
}

#[test]
fn remap_crop_pixel_property_all_deltas_angle_zero() {
    // apply_crop_straighten(apply_orientation(img, d), remap_crop(c, d))
    // must equal apply_orientation(apply_crop_straighten(img, c), d)
    // exactly, for an integer-aligned rect on an 8x4 ramp.
    let src = ramp(8, 4);
    let crop = Crop {
        x: 0.25,
        y: 0.25,
        width: 0.5,
        height: 0.5,
        angle: 0.0,
    };
    for &delta in &ALL_ORIENTATIONS {
        let (oriented, ow, oh) = apply_orientation(&src, 8, 4, delta);
        let remapped = remap_crop(crop, delta);
        let (left, lw, lh) = apply_crop_straighten(&oriented, ow, oh, &remapped);

        let (cropped, cw, ch) = apply_crop_straighten(&src, 8, 4, &crop);
        let (right, rw, rh) = apply_orientation(&cropped, cw, ch, delta);

        assert_eq!((lw, lh), (rw, rh), "dims mismatch for delta {delta:?}");
        assert_eq!(left, right, "pixels mismatch for delta {delta:?}");
    }
}

#[test]
fn remap_crop_angle_sign() {
    use Orientation::*;
    let crop = Crop {
        x: 0.1,
        y: 0.2,
        width: 0.3,
        height: 0.4,
        angle: 7.0,
    };
    let rotations = [Normal, Rotate90, Rotate180, Rotate270];
    let reflections = [
        MirrorHorizontal,
        MirrorVertical,
        MirrorHorizontalRotate90,
        MirrorHorizontalRotate270,
    ];
    for &d in &rotations {
        assert_eq!(remap_crop(crop, d).angle, 7.0, "rotation {d:?}");
    }
    for &d in &reflections {
        assert_eq!(remap_crop(crop, d).angle, -7.0, "reflection {d:?}");
    }
}

#[test]
fn remap_crop_full_frame_stays_full_frame() {
    for &delta in &ALL_ORIENTATIONS {
        let remapped = remap_crop(Crop::default(), delta);
        assert!(
            remapped.is_full_frame(),
            "delta {delta:?} broke full-frame default: {remapped:?}"
        );
    }
}
