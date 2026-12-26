use super::*;
use crate::calibration::Calibration;
use crate::denoise::chroma_pyramid::cell_purity;

/// Hard edges, a colored patch and noise, cut to `rows` rendered rows.
fn planes() -> DenoisePlanes {
    DenoisePlanes::build(
        (0, 0, 96, 80),
        [1.4, 1.2],
        &Calibration::default(),
        |x, y| {
            let n = ((x * 31 + y * 17) % 13) as f32 * 0.002;
            match (x > 40, y > 36) {
                (true, true) => [0.6 + n, 0.55, 0.5 - n],
                (true, false) => [0.40, 0.55 + n, 0.45],
                (false, true) => [0.30 + n, 0.05, 0.02],
                (false, false) => [0.02, 0.03 + n, 0.025],
            }
        },
        None,
    )
    .unwrap()
}

#[test]
fn stored_cells_match_working_them_out_per_pixel() {
    let p = planes();
    for rows in [p.qh, 7] {
        let targets = [&p.default_cr[..rows * p.qw], &p.default_cb[..rows * p.qw]];
        let cells = Cells::build(&p, targets, None, None).unwrap();
        let mut fringes = 0;
        for j in 0..p.qh {
            for i in 0..p.qw {
                let k = j * p.qw + i;
                assert_eq!(cells.straddle(k).is_some(), j < rows + 3);
                assert_eq!(straddle_at(Some(&cells), &p, i, j), straddle(&p, i, j));
                let stored = crate::denoise::chroma_pyramid::purity(
                    straddle_at(Some(&cells), &p, i, j),
                    300.,
                    80.,
                );
                assert_eq!(stored, cell_purity(&p, i, j, 300., 80.));
                let direct = defringe::cell(&p, targets, None, i, j).filter(|_| j < rows);
                assert_eq!(cells.fringe(k).is_some(), direct.is_some());
                if let (Some(a), Some(b)) = (cells.fringe(k), direct) {
                    fringes += 1;
                    for l in [-0.1, 0.03, 0.4, 2.0] {
                        assert_eq!(a.clamp(l, [0.2, -0.3]), b.clamp(l, [0.2, -0.3]));
                    }
                }
            }
        }
        assert!(fringes > 0, "the test needs cells on an edge");
    }
}

#[test]
fn building_cells_stops_when_cancelled() {
    let p = planes();
    let stop = AtomicBool::new(true);
    assert!(Cells::build(&p, [&p.default_cr, &p.default_cb], None, Some(&stop)).is_none());
}
