//! Native Color Levels use bounded scratch while retaining the exact target.
use super::*;

pub(in crate::denoise) fn filter_banded(
    p: &DenoisePlanes,
    reach: Reach,
    rows: usize,
    cancel: Option<&AtomicBool>,
) -> Option<Targets> {
    if is_cancelled(cancel) {
        return None;
    }
    let rows = target_rows(rows, p.qh);
    let width = p.qw;
    let support = reach.support(0);
    let mut chroma = [0, 1].map(|_| Vec::with_capacity(rows * width));
    let mut mixed = Vec::with_capacity(rows * width);
    // Keep at most 128 useful rows plus the exact filter halo live per band.
    for top in (0..rows).step_by(128) {
        if is_cancelled(cancel) {
            return None;
        }
        let bottom = (top + 128).min(rows);
        let start = top.saturating_sub(support);
        let offset = start * width;
        let smooth = Grid {
            width,
            height: p.qh - start,
            roots: Roots::new(p.noise_model()),
            gains: p.wb,
            samples: 4.,
            first: 0,
            cell: |k| [p.y[offset + k], p.raw_cr[offset + k], p.raw_cb[offset + k]],
            pattern: |k| moire::extra_variance(p, offset + k),
        }
        .smooth(reach, bottom - start, cancel)?;
        let skip = (top - start) * width;
        for (channel, values) in chroma.iter_mut().enumerate() {
            values.extend(smooth.color[skip..].iter().map(|v| v[channel]));
        }
        mixed.extend_from_slice(&smooth.mixed[skip..]);
    }
    Some(Targets::levels(chroma, mixed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calibration::Calibration;

    #[test]
    fn bands_match_whole_native_target_across_seams_and_photo_edges() {
        let mut planes = DenoisePlanes::build(
            (3, 7, 149, 1325),
            [1.3, 1.6],
            &Calibration::default(),
            |x, y| {
                let value = ((x * 19 + y * 31) % 279) as f32 / 512.;
                [
                    value + (x % 17) as f32 / 500.,
                    value,
                    value + (y % 23) as f32 / 300.,
                ]
            },
            None,
        )
        .unwrap();
        planes.set_nyquist(
            (0..planes.qw * planes.qh)
                .map(|k| (k % 19) as f32 / 1500.)
                .collect(),
        );
        for limit in [Limit::V2_1, Limit::Strict] {
            for rows in [128, 260, planes.qh] {
                for smoothness in [-1., 0., 1.] {
                    let reach = Reach::new(50., 0., smoothness, limit);
                    let expected = filter(&planes, reach, rows, None).unwrap();
                    let actual = filter_banded(&planes, reach, rows, None).unwrap();
                    assert_eq!(actual, expected);
                }
            }
        }
        let cancel = AtomicBool::new(true);
        assert!(filter_banded(
            &planes,
            Reach::new(50., 0., 0., Limit::Strict),
            planes.qh,
            Some(&cancel)
        )
        .is_none());
    }
}
