//! Profiles are generated in memory. No files or installed profiles required.
use moxcms::{
    ColorProfile, LutDataType, LutStore, LutType, LutWarehouse, Matrix3d, ProfileClass,
    ToneReprCurve, Xyzd,
};
use rpe_icc::{Error, Intent::*, Profile, Transform, MAX_PROFILE_BYTES};

fn parse(profile: ColorProfile) -> Profile {
    Profile::from_bytes(&profile.encode().unwrap()).unwrap()
}

fn run(transform: &Transform, input: &[f32]) -> Vec<f32> {
    let mut out = vec![f32::NAN; input.len()];
    transform.apply(input, &mut out).unwrap();
    assert!(out.iter().all(|x| (0.0..=1.0).contains(x)));
    out
}

fn close(actual: &[f32], expected: &[f32], tolerance: f32) {
    assert_eq!(actual.len(), expected.len());
    for (x, reference) in actual.iter().zip(expected) {
        assert!((x - reference).abs() < tolerance, "{x} vs {reference}");
    }
}

#[test]
fn matrix_profiles_preserve_neutrals_and_the_sub_byte_ramp() {
    fn shareable<T: Send + Sync>() {}
    shareable::<Transform>();
    let srgb = parse(ColorProfile::new_srgb());
    let input: Vec<_> = (0..=1024).flat_map(|i| [i as f32 / 1024.; 3]).collect();
    let transform = Transform::output(&srgb, RelativeColorimetric).unwrap();
    let out = run(&transform, &input);
    close(&out, &input, 0.0006);
    assert!(out
        .chunks_exact(3)
        .zip(out[3..].chunks_exact(3))
        .all(|(a, b)| b[0] > a[0]));
    let display = Transform::display(&srgb, Perceptual).unwrap();
    close(&run(&display, &input), &out, 1e-6);
}

#[test]
fn known_srgb_red_matches_display_p3_and_proofs_back_to_srgb() {
    let p3 = parse(ColorProfile::new_display_p3());
    let display = Transform::display(&p3, RelativeColorimetric).unwrap();
    let red = [1., 0., 0.];
    close(&run(&display, &red), &[0.9175, 0.2003, 0.1386], 0.002);
    let proof = Transform::proof(&p3, None, Perceptual).unwrap();
    close(&run(&proof, &red), &red, 0.002);
    let proof_display = Transform::proof(&p3, Some(&p3), RelativeColorimetric).unwrap();
    let input = [0.1, 0.3, 0.7, 0.54, 0.46, 0.13].repeat(267);
    close(&run(&proof_display, &input), &run(&display, &input), 0.0005);
}

#[test]
fn linear_output_decodes_exactly_once() {
    let mut p = ColorProfile::new_srgb();
    let linear = Some(ToneReprCurve::Parametric(vec![1.]));
    p.red_trc = linear.clone();
    p.green_trc = linear.clone();
    p.blue_trc = linear;
    let profile = parse(p);
    let out = Transform::output(&profile, RelativeColorimetric).unwrap();
    close(&run(&out, &[0., 0.5, 1.]), &[0., 0.21404, 1.], 0.0006);
}

#[test]
fn proof_shows_the_effect_of_a_smaller_device_gamut() {
    // Pull red and green toward each other, retaining the original white.
    let mut p = ColorProfile::new_srgb();
    p.profile_class = ProfileClass::OutputDevice;
    p.cicp = None; // Display CICP does not apply to an output profile.
    let mix = |a: Xyzd, b: Xyzd| Xyzd {
        x: 0.8 * a.x + 0.2 * b.x,
        y: 0.8 * a.y + 0.2 * b.y,
        z: 0.8 * a.z + 0.2 * b.z,
    };
    (p.red_colorant, p.green_colorant) = (
        mix(p.red_colorant, p.green_colorant),
        mix(p.green_colorant, p.red_colorant),
    );
    let profile = parse(p);
    assert!(matches!(
        Transform::display(&profile, Perceptual),
        Err(Error::WrongDisplayClass)
    ));
    assert!(matches!(
        Transform::proof(&profile, Some(&profile), Perceptual),
        Err(Error::WrongDisplayClass)
    ));
    let proof = Transform::proof(&profile, None, RelativeColorimetric).unwrap();
    let output = run(&proof, &[1., 0., 0., 0.5, 0.5, 0.5]);
    close(&output, &[0.90633, 0.48453, 0., 0.5, 0.5, 0.5], 0.002);
}

// A synthetic constant-color 2 x 2 x 2 RGB LUT makes intent selection
// observable without any proprietary profile or monitor assumptions.
fn table(color: [u16; 3]) -> LutWarehouse {
    let curve = LutStore::Store16([0, u16::MAX].repeat(3));
    LutWarehouse::Lut(LutDataType {
        num_input_channels: 3,
        num_output_channels: 3,
        num_clut_grid_points: 2,
        matrix: Matrix3d::IDENTITY,
        num_input_table_entries: 2,
        num_output_table_entries: 2,
        input_table: curve.clone(),
        clut_table: LutStore::Store16(color.repeat(8)),
        output_table: curve,
        lut_type: LutType::Lut16,
    })
}

#[test]
fn lut_intent_and_missing_direction_are_explicit() {
    let mut p = ColorProfile::new_srgb();
    p.lut_b_to_a_colorimetric = Some(table([16384, 32768, 49152]));
    let bytes = p.encode().unwrap();
    let tag = bytes[132..]
        .chunks_exact(12)
        .find(|tag| &tag[..4] == b"B2A1")
        .unwrap();
    let start = u32::from_be_bytes(tag[4..8].try_into().unwrap()) as usize;
    for (at, value) in [(8, 4), (9, 0), (10, 1)] {
        let mut invalid = bytes.clone();
        invalid[start + at] = value;
        assert!(Profile::from_bytes(&invalid).is_err());
    }
    let relative_only = parse(p.clone());
    assert!(matches!(
        Transform::output(&relative_only, Perceptual),
        Err(Error::MissingTable("B2A0"))
    ));
    assert!(matches!(
        Transform::proof(&relative_only, None, RelativeColorimetric),
        Err(Error::MissingTable("A2B1"))
    ));
    p.lut_b_to_a_perceptual = Some(table([49152, 32768, 16384]));
    p.lut_a_to_b_colorimetric = Some(table([0; 3]));
    let both = parse(p.clone());
    let input = [0.3, 0.2, 0.5];
    close(
        &run(
            &Transform::output(&both, RelativeColorimetric).unwrap(),
            &input,
        ),
        &[0.25, 0.5, 0.75],
        0.001,
    );
    close(
        &run(&Transform::output(&both, Perceptual).unwrap(), &input),
        &[0.75, 0.5, 0.25],
        0.001,
    );
    close(
        &run(&Transform::proof(&both, None, Perceptual).unwrap(), &input),
        &[0.; 3],
        0.001,
    );
    p.lut_b_to_a_colorimetric = None;
    assert!(matches!(
        Transform::output(&parse(p), RelativeColorimetric),
        Err(Error::MissingTable("B2A1"))
    ));
}

#[test]
fn malformed_or_unsupported_profiles_fail_without_fallback() {
    let bytes = ColorProfile::new_srgb().encode().unwrap();
    for i in 0..bytes.len() {
        assert!(Profile::from_bytes(&bytes[..i]).is_err());
    }
    assert!(matches!(
        Profile::from_bytes(&vec![0; MAX_PROFILE_BYTES + 1]),
        Err(Error::TooLarge)
    ));
    for (offset, replacement) in [
        (36, *b"bad!"),
        (16, *b"CMYK"),
        (12, *b"scnr"),
        (20, *b"RGB "),
        (128, 129u32.to_be_bytes()),
        (132, *b"D2B0"),
        (136, 0u32.to_be_bytes()),
        (140, u32::MAX.to_be_bytes()),
    ] {
        let mut invalid = bytes.clone();
        invalid[offset..offset + 4].copy_from_slice(&replacement);
        assert!(Profile::from_bytes(&invalid).is_err(), "offset {offset}");
    }
    let mut singular = ColorProfile::new_srgb();
    singular.green_colorant = singular.red_colorant;
    assert!(Profile::from_bytes(&singular.encode().unwrap()).is_err());
}

#[test]
fn row_validation_happens_before_writing() {
    let transform =
        Transform::output(&parse(ColorProfile::new_srgb()), RelativeColorimetric).unwrap();
    transform.apply(&[], &mut []).unwrap();
    assert!(matches!(
        transform.apply(&[0.; 3], &mut [0.; 6]),
        Err(Error::RowLength)
    ));
    assert!(matches!(
        transform.apply(&[0.; 4], &mut [0.; 4]),
        Err(Error::RowLength)
    ));
    for value in [f32::NAN, f32::INFINITY, -0.01, 1.1] {
        let mut dst = [0.25; 3];
        assert!(matches!(
            transform.apply(&[0., 0., value], &mut dst),
            Err(Error::InvalidSample)
        ));
        assert_eq!(dst, [0.25; 3]);
    }
}
