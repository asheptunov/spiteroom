//! End-to-end checks against entirely synthetic, camera-independent DCPs.
use rpe_core::dcp::{CameraProfile, Encoding};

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
