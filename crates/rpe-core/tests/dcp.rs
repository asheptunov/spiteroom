//! End-to-end checks against entirely synthetic, camera-independent DCPs.
use rpe_core::dcp::{CameraProfile, Encoding, HsvTable};

#[derive(Clone, Copy)]
struct Fixture {
    big: bool,
}

type Tags = Vec<(u16, u16, Vec<u8>)>;

const LE: Fixture = Fixture { big: false };
const BE: Fixture = Fixture { big: true };

impl Fixture {
    fn short(self, n: u16) -> [u8; 2] {
        if self.big {
            n.to_be_bytes()
        } else {
            n.to_le_bytes()
        }
    }

    fn long(self, n: u32) -> [u8; 4] {
        if self.big {
            n.to_be_bytes()
        } else {
            n.to_le_bytes()
        }
    }

    fn words(self, words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|&w| self.long(w)).collect()
    }

    fn floats(self, values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|f| self.long(f.to_bits())).collect()
    }

    fn matrix(self, scale: i32) -> Vec<u8> {
        [scale, -1, 0, 0, 2, 0, 0, 0, 2]
            .into_iter()
            .flat_map(|n| self.words(&[n as u32, 2]))
            .collect()
    }

    fn base(self) -> Tags {
        vec![
            (50708, 2, b"Example Camera\0".to_vec()),
            (50721, 10, self.matrix(2)),
            (50778, 3, self.short(17).to_vec()),
            (50936, 1, b"RGB\0".to_vec()),
        ]
    }

    fn full(self) -> Tags {
        let mut fields = self.base();
        fields.extend([
            (50722, 10, self.matrix(4)),
            (50779, 3, self.short(21).to_vec()),
            (50932, 2, b"lab\0".to_vec()),
            (50937, 4, self.words(&[1, 2, 1])),
            (50938, 11, self.floats(&[0., 1., 1., -5., 0.5, 1.])),
            (50939, 11, self.floats(&[0., 1., 1., 10., 1., 1.1])),
            (50940, 11, self.floats(&[0., 0., 0.4, 0.6, 1., 1.])),
            (50941, 4, self.words(&[2])),
            (50942, 2, "© Synthetic\0".as_bytes().to_vec()),
            (50964, 10, self.matrix(6)),
            (50965, 10, self.matrix(8)),
            (50981, 4, self.words(&[1, 2, 2])),
            (
                50982,
                11,
                self.floats(&[0., 1., 1., 2., 1., 1., 0., 1., 1., 3., 1., 1.2]),
            ),
            (51108, 4, self.words(&[1])),
            (51109, 10, self.words(&[u32::MAX, 4])),
        ]);
        fields
    }

    fn encode(self, fields: Tags) -> Vec<u8> {
        let mut bytes = if self.big { b"MMCR" } else { b"IIRC" }.to_vec();
        bytes.extend(self.long(8));
        bytes.extend(self.short(fields.len() as u16));
        let start = 14 + fields.len() * 12;
        let mut tail = vec![];
        for (tag, ty, data) in fields {
            let width = match ty {
                3 => 2,
                4 | 11 => 4,
                10 => 8,
                _ => 1,
            };
            bytes.extend(self.short(tag));
            bytes.extend(self.short(ty));
            bytes.extend(self.long((data.len() / width) as u32));
            if data.len() <= 4 {
                bytes.extend(data.iter().copied());
                bytes.extend(vec![0; 4 - data.len()]);
            } else {
                bytes.extend(self.long((start + tail.len()) as u32));
                tail.extend(data);
            }
        }
        bytes.extend(self.long(0));
        bytes.extend(tail);
        bytes
    }
}

#[test]
fn single_illuminant_file_is_read_without_installation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.dcp");
    let bytes = LE.encode(LE.base());
    std::fs::write(&path, &bytes).unwrap();
    let profile = CameraProfile::read(&path).unwrap();
    assert!(profile.matches_camera(" example CAMERA "));
    assert!(!profile.matches_camera("Camera"));
    assert!(!profile.matches_camera("Example Camera II"));
    assert_eq!(profile.name, "RGB");
    assert!(profile.secondary.is_none());
    assert!(profile.look_table.is_none());
    assert!(profile.tone_curve.is_none());
    assert!(profile.baseline_exposure_offset.is_none());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert!(CameraProfile::read(&dir.path().join("missing.dcp")).is_err());
}

#[test]
fn dynamic_range_recognizes_the_payload_byte_order_and_explicit_flag() {
    for (f, payload) in [(LE, BE), (BE, BE), (LE, LE)] {
        let tagged = |version, range, hint| {
            let mut data = payload.short(version).to_vec();
            data.extend(payload.short(range));
            data.extend(payload.floats(&[hint]));
            let mut tags = f.full();
            tags.push((52551, 7, data));
            f.encode(tags)
        };
        let untagged = f.encode(f.full());
        assert!(!CameraProfile::requires_hdr(&untagged).unwrap());
        let render = |bytes: &[u8]| {
            let p = CameraProfile::parse(bytes).unwrap();
            let t = p.prepare(4000.).unwrap();
            t.apply_look(t.apply_hue_sat([0.8, 0.43, 0.12]))
        };
        let original = render(&untagged);
        for hint in [-1., 0., 0.5, 1.] {
            let bytes = tagged(1, 0, hint);
            assert!(!CameraProfile::requires_hdr(&bytes).unwrap());
            assert_eq!(render(&bytes), original);
        }
        for hint in [0., 1., 8.] {
            let bytes = tagged(1, 1, hint);
            assert!(CameraProfile::requires_hdr(&bytes).unwrap());
            // The replay path must retain a previously saved transform.
            assert_eq!(render(&bytes), original);
        }
        for bad in [
            tagged(0, 1, 0.),
            tagged(2, 0, 0.),
            tagged(1, 2, 0.),
            tagged(1, 0, 2.),
            tagged(1, 1, f32::NAN),
        ] {
            assert!(CameraProfile::requires_hdr(&bad).is_err());
        }
        for (ty, size) in [(1, 8), (7, 4), (7, 9)] {
            let mut tags = f.base();
            let mut data = vec![0; size];
            data[..2].copy_from_slice(&payload.short(1));
            tags.push((52551, ty, data));
            assert!(CameraProfile::requires_hdr(&f.encode(tags)).is_err());
        }
    }
}

#[test]
fn spatial_gain_tags_are_detected_independently_of_ordinary_look_tables() {
    for f in [LE, BE] {
        let plain = f.encode(f.full());
        assert!(!CameraProfile::import_requirements(&plain).unwrap().gain_map);
        for tags in [&[52525][..], &[52544], &[52525, 52544]] {
            let mut fields = f.full();
            // Presence is sufficient, even for a truncated map payload.
            fields.extend(tags.iter().map(|&tag| (tag, 7, vec![0; 8])));
            let bytes = f.encode(fields);
            let required = CameraProfile::import_requirements(&bytes).unwrap();
            assert!(required.gain_map && !required.hdr);
            assert!(CameraProfile::parse(&bytes).unwrap().prepare(4000.).is_ok());
        }
    }
}

#[test]
fn both_endian_orders_retain_matrices_maps_curve_and_metadata() {
    for fixture in [LE, BE] {
        let p = CameraProfile::parse(&fixture.encode(fixture.full())).unwrap();
        let second = p.secondary.unwrap();
        assert_eq!((p.primary.illuminant, second.illuminant), (17, 21));
        assert_eq!(p.primary.color_matrix[0], [1., -0.5, 0.]);
        assert_eq!(second.color_matrix[0][0], 2.);
        assert_eq!(p.primary.forward_matrix.unwrap()[0][0], 3.);
        assert_eq!(second.forward_matrix.unwrap()[0][0], 4.);
        let h = p.primary.hue_sat_map.unwrap();
        assert_eq!(h.encoding, Encoding::Linear);
        assert_eq!(h.cells[1], [-5., 0.5, 1.]);
        assert_eq!(second.hue_sat_map.unwrap().cells[1], [10., 1., 1.1]);
        let look = p.look_table.unwrap();
        assert_eq!(look.dimensions, [1, 2, 2]);
        assert_eq!(look.encoding, Encoding::Srgb);
        assert_eq!(look.cells[3], [3., 1., 1.2]);
        assert_eq!(p.tone_curve.unwrap()[1], [0.4, 0.6]);
        assert_eq!(p.embed_policy, Some(2));
        assert_eq!(p.copyright.as_deref(), Some("© Synthetic"));
        assert_eq!(p.calibration_signature.as_deref(), Some("lab"));
        assert_eq!(p.baseline_exposure_offset, Some(-0.25));
    }
}

#[test]
fn invalid_offsets_counts_and_truncation_do_not_panic() {
    let source = LE.encode(LE.full());
    for len in 0..source.len() {
        assert!(
            CameraProfile::parse(&source[..len]).is_err(),
            "prefix {len}"
        );
    }
    for (offset, value) in [
        (4, u32::MAX),
        (14, u32::MAX),
        (18, 2),
        (18, 10),
        (18, u32::MAX),
    ] {
        let mut bytes = source.clone();
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        assert!(CameraProfile::parse(&bytes).is_err());
    }
    let mut tiff = source;
    tiff[2..4].copy_from_slice(&42u16.to_le_bytes());
    assert!(CameraProfile::parse(&tiff).is_err());
    let mut duplicate = LE.base();
    duplicate.push(duplicate[0].clone());
    assert!(CameraProfile::parse(&LE.encode(duplicate)).is_err());
    let mut large = LE.encode(LE.base());
    large.resize(16 * 1024 * 1024 + 1, 0);
    assert!(CameraProfile::parse(&large).is_err());
}

#[test]
fn malformed_color_data_is_rejected() {
    for (tag, ty, data) in [
        (50708, 2, b"\xff\0".to_vec()),
        (50936, 2, b"Missing NUL".to_vec()),
        (50721, 10, LE.matrix(0)),
        (50722, 10, LE.words(&[1, 1])),
        (50779, 3, LE.short(17).to_vec()),
        (51109, 10, LE.words(&[1, 0])),
        (50937, 4, LE.words(&[u32::MAX, u32::MAX, u32::MAX])),
        (50937, 4, LE.words(&[1, 1, 2])),
        (50938, 11, LE.floats(&[0., 1., 1.])),
        (50938, 11, LE.floats(&[0., 1., 0.7, 0., 1., 1.])),
        (50938, 11, LE.floats(&[0., 1., 1., 0., -1., 1.])),
        (50939, 11, LE.floats(&[0., 1., 1., f32::NAN, 1., 1.])),
        (50940, 11, LE.floats(&[0., 0., 0., 0.5, 1., 1.])),
        (50940, 11, LE.floats(&[0., 0., 1., 0.9])),
        (50940, 11, LE.floats(&[0., 0., 0.5, 1.1, 1., 1.])),
        (50940, 11, LE.floats(&[0., 0., 0.5, 1., 1.])),
        (51108, 4, LE.words(&[99])),
    ] {
        let mut tags = LE.full();
        *tags.iter_mut().find(|row| row.0 == tag).unwrap() = (tag, ty, data);
        assert!(CameraProfile::parse(&LE.encode(tags)).is_err(), "tag {tag}");
    }
}

#[test]
fn missing_pairs_and_unsupported_illuminants_fail_closed() {
    for tag in [
        50708, 50936, 50721, 50722, 50778, 50779, 50937, 50938, 50981, 50982,
    ] {
        let mut tags = LE.full();
        tags.retain(|row| row.0 != tag);
        assert!(
            CameraProfile::parse(&LE.encode(tags)).is_err(),
            "missing {tag}"
        );
    }
    let mut tags = LE.full();
    tags.push((52529, 3, LE.short(22).to_vec()));
    assert!(CameraProfile::parse(&LE.encode(tags)).is_err());
}

fn close(actual: [f32; 3], expected: [f32; 3]) {
    for (a, b) in actual.into_iter().zip(expected) {
        assert!((a - b).abs() < 2e-6, "{actual:?} vs {expected:?}");
    }
}

#[test]
fn dual_interpolation_uses_reciprocal_temperature_in_file_order() {
    let mut profile = CameraProfile::parse(&LE.encode(LE.full())).unwrap();
    let mid = 2. / (1. / 2856. + 1. / 6504.);
    let prepared = profile.prepare(mid).unwrap();
    assert!((prepared.secondary_weight - 0.5).abs() < 1e-6);
    close(prepared.color_matrix[0], [1.5, -0.5, 0.]);
    close(prepared.forward_matrix.unwrap()[0], [3.5, -0.5, 0.]);
    // At red the blended table gives +2.5 degrees, 0.75 S and 1.05 V.
    close(prepared.apply_hue_sat([0.8, 0., 0.]), [0.84, 0.23625, 0.21]);
    for (k, weight) in [(1500., 0.), (2856., 0.), (6504., 1.), (12000., 1.)] {
        assert_eq!(profile.prepare(k).unwrap().secondary_weight, weight);
    }
    let warm = profile.prepare(2000.).unwrap().apply_hue_sat([0.8, 0., 0.]);
    std::mem::swap(&mut profile.primary, profile.secondary.as_mut().unwrap());
    let reversed = profile.prepare(2000.).unwrap();
    assert_eq!(reversed.secondary_weight, 1.);
    close(reversed.apply_hue_sat([0.8, 0., 0.]), warm);
}

#[test]
fn one_camera_map_is_shared_and_absent_stages_pass_through() {
    let mut profile = CameraProfile::parse(&BE.encode(BE.full())).unwrap();
    profile.secondary.as_mut().unwrap().hue_sat_map = None;
    let red = [0.8, 0., 0.];
    let warm = profile.prepare(2856.).unwrap().apply_hue_sat(red);
    close(warm, [0.8, 0.4, 0.43333334]);
    close(profile.prepare(6504.).unwrap().apply_hue_sat(red), warm);
    let minimal = CameraProfile::parse(&BE.encode(BE.base())).unwrap();
    let p = minimal.prepare(4000.).unwrap();
    let extended = [1.3, 0.4, -0.2];
    assert_eq!(p.apply_hue_sat(extended), extended);
    assert_eq!(p.apply_look(extended), extended);
    assert_eq!(p.apply_tone(extended), extended);
}

#[test]
fn trilinear_lookup_wraps_hue_and_clips_saturation_and_value() {
    let mut profile = CameraProfile::parse(&LE.encode(LE.base())).unwrap();
    // Linear table with two hue planes at red and cyan. At saturation
    // 0.5 and value 0.5, hue 270 lies half way across the wrap seam.
    let n = [0., 1., 1.];
    profile.look_table = Some(HsvTable {
        dimensions: [2, 2, 2],
        encoding: Encoding::Linear,
        cells: vec![n, n, n, n, n, n, n, [240., 3., 3.]],
    });
    let p = profile.prepare(5000.).unwrap();
    // Exactly 1/8 of the last cell. Hue becomes 300°, S and V become 0.625.
    close(p.apply_look([0.375, 0.25, 0.5]), [0.625, 0.234375, 0.625]);
    close(p.apply_look([0., 1., 1.]), [1., 1., 0.]);
    close(p.apply_look([1., 0., 0.]), [1., 0., 0.]);
    close(p.apply_look([0.3; 3]), [0.3; 3]);
    close(p.apply_look([0.; 3]), [0.; 3]);
    close(p.apply_look([f32::NAN, 0., 0.]), [0.; 3]);
}

#[test]
fn red_sector_matches_euclidean_wrap_bit_for_bit() {
    use rpe_core::color::hsv_to_rgb;
    let mut profile = CameraProfile::parse(&LE.encode(LE.base())).unwrap();
    // A constant power-of-two shift stays exact through interpolation.
    let levels = [
        -0.0_f32,
        0.0,
        0.0_f32.next_up(),
        0.37,
        0.37_f32.next_up(),
        1.0,
    ];
    for shift in [-512., 0., 1024.] {
        profile.look_table = Some(HsvTable {
            dimensions: [1, 2, 1],
            encoding: Encoding::Linear,
            cells: vec![[shift, 1., 1.]; 2],
        });
        let p = profile.prepare(5000.).unwrap();
        for g in levels {
            for b in levels {
                let delta = 1. - g.min(b);
                let hue = if delta == 0. {
                    0.
                } else {
                    60. * ((g - b) / delta).rem_euclid(6.)
                };
                let expected = hsv_to_rgb(hue + shift, delta, 1.);
                let actual = p.apply_look([1., g, b]);
                assert_eq!(
                    actual.map(f32::to_bits),
                    expected.map(f32::to_bits),
                    "{g}, {b}, {shift}"
                );
            }
        }
    }
}

#[test]
fn srgb_tables_change_only_value_domain_and_only_for_3d() {
    use rpe_core::color::srgb_linearize;
    let mut profile = CameraProfile::parse(&LE.encode(LE.base())).unwrap();
    let gray = [0., 1., 1.];
    profile.look_table = Some(HsvTable {
        dimensions: [1, 2, 2],
        encoding: Encoding::Srgb,
        cells: vec![gray, [0., 1., 0.5], gray, [120., 1., 1.]],
    });
    let red = [srgb_linearize(0.5), 0., 0.];
    // Encoded value 0.5 interpolates +60° and 0.75 gain in encoded space.
    let y = srgb_linearize(0.375);
    close(profile.prepare(5000.).unwrap().apply_look(red), [y, y, 0.]);
    let table = profile.look_table.as_mut().unwrap();
    table.dimensions[2] = 1;
    table.cells.truncate(2);
    close(
        profile.prepare(5000.).unwrap().apply_look(red),
        [red[0] * 0.5, 0., 0.],
    );
}

#[test]
fn natural_spline_preserves_middle_channel_ratio_and_neutrals() {
    let mut profile = CameraProfile::parse(&LE.encode(LE.base())).unwrap();
    profile.tone_curve = Some(vec![[0., 0.], [0.5, 0.75], [1., 1.]]);
    let p = profile.prepare(5000.).unwrap();
    close(p.apply_tone([0.; 3]), [0.; 3]);
    close(p.apply_tone([0.5; 3]), [0.75; 3]);
    close(p.apply_tone([1.; 3]), [1.; 3]);
    // Interior second derivative -3. Natural boundary derivatives are zero.
    close(p.apply_tone([0.25; 3]), [0.421875; 3]);
    close(
        p.apply_tone([0.25, 0.5, 0.75]),
        [0.421875, 0.671875, 0.921875],
    );
    close(
        p.apply_tone([0.75, 0.25, 0.5]),
        [0.921875, 0.421875, 0.671875],
    );
    close(p.apply_tone([0., f32::NAN, 1.]), [0.; 3]);
}

#[test]
fn preparation_rejects_invalid_inputs_before_sampling() {
    let mut profile = CameraProfile::parse(&LE.encode(LE.full())).unwrap();
    for k in [-1., 0., f32::NAN, f32::INFINITY] {
        assert!(profile.prepare(k).is_err());
    }
    profile.secondary.as_mut().unwrap().illuminant = 255;
    assert!(profile.prepare(5000.).is_err());
    profile.secondary.as_mut().unwrap().illuminant = 21;
    profile.look_table.as_mut().unwrap().cells.pop();
    assert!(profile.prepare(5000.).is_err());
    profile.look_table = None;
    profile.tone_curve = Some(vec![[0., 0.], [f32::NAN, 0.5], [1., 1.]]);
    assert!(profile.prepare(5000.).is_err());
}
