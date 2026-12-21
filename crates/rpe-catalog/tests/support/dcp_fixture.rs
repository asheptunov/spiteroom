//! Minimal standalone DCP and metadata-only DNG shared by catalog and GUI tests.
pub fn fixture(dcp: bool, model: &str) -> Vec<u8> {
    build(dcp, model, false, None, None)
}

pub fn with_curve(model: &str) -> Vec<u8> {
    build(true, model, true, None, None)
}

pub fn build(
    dcp: bool,
    model: &str,
    curve: bool,
    dynamic_range: Option<u16>,
    gain_map: Option<u16>,
) -> Vec<u8> {
    let mut tags: Vec<(u16, u16, Vec<u8>)> = vec![(50708, 2, format!("{model}\0").into_bytes())];
    let rationals = |n: &[u32]| {
        n.iter()
            .flat_map(|&x| [x, 1])
            .flat_map(u32::to_le_bytes)
            .collect()
    };
    if dcp {
        tags.extend([
            (50721, 10, rationals(&[1, 0, 0, 0, 1, 0, 0, 0, 1])),
            (50778, 3, 21u16.to_le_bytes().to_vec()),
            (50936, 2, b"Test Profile\0".to_vec()),
        ]);
        if let Some(range) = dynamic_range {
            let mut bytes = 1u16.to_be_bytes().to_vec();
            bytes.extend(range.to_be_bytes());
            bytes.extend(1f32.to_be_bytes());
            tags.push((52551, 7, bytes));
        }
        if let Some(tag) = gain_map {
            // A 2×2 grid with two input levels per cell and non-unit gains.
            let mut bytes = [2u32, 2]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>();
            bytes.extend([1., 1., 0., 0.].into_iter().flat_map(f64::to_le_bytes));
            bytes.extend(2u32.to_le_bytes());
            bytes.extend(
                [0.25, 0.5, 0.25, 0., 0.]
                    .into_iter()
                    .flat_map(f32::to_le_bytes),
            );
            if tag == 52544 {
                bytes.extend(3u32.to_le_bytes()); // FLOAT
                bytes.extend([1., 0., 1.].into_iter().flat_map(f32::to_le_bytes));
            }
            bytes.extend(
                [2., 1., 3., 1., 3., 1., 2., 1.]
                    .into_iter()
                    .flat_map(f32::to_le_bytes),
            );
            tags.push((tag, 7, bytes));
        }
        if curve {
            tags.push((
                50940,
                11,
                [0., 0., 1., 1.]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect(),
            ));
        }
    } else {
        tags.extend([
            (50706, 1, vec![1, 4, 0, 0]),
            (50728, 5, rationals(&[1, 1, 1])),
        ]);
    }
    tags.sort_by_key(|(k, _, _)| *k);
    let mut bytes = if dcp { *b"IIRC" } else { *b"II*\0" }.to_vec();
    bytes.extend(8u32.to_le_bytes());
    bytes.extend((tags.len() as u16).to_le_bytes());
    let start = 14 + tags.len() * 12;
    let mut tail = Vec::new();
    for (tag, ty, mut data) in tags {
        let size = match ty {
            3 => 2,
            11 => 4,
            5 | 10 => 8,
            _ => 1,
        };
        bytes.extend(tag.to_le_bytes());
        bytes.extend(ty.to_le_bytes());
        bytes.extend(((data.len() / size) as u32).to_le_bytes());
        if data.len() <= 4 {
            data.resize(4, 0);
            bytes.extend(data);
        } else {
            bytes.extend(((start + tail.len()) as u32).to_le_bytes());
            tail.extend(data);
        }
    }
    bytes.extend([0; 4]);
    bytes.extend(tail);
    bytes
}
