use super::*;
use crate::{color, test_support::XTRANS, CpuRenderer, RenderParams};

const WB: Rgb = [1.85, 1., 2.05];

fn mosaic(
    pattern: &str,
    width: usize,
    height: usize,
    pixel: impl Fn(usize, usize) -> Rgb,
) -> DecodedRaw {
    let side = if pattern == XTRANS { 6 } else { 2 };
    let black: Vec<_> = (0..side * side)
        .map(|i| 64. + (i % 7) as f32 * 1.375)
        .collect();
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"synthetic","model":"highlight grid","orientation":"Normal",
        "width":width,"height":height,"bits_per_sample":14,"white_level":16383,
        "black_levels":black,"cfa_pattern":pattern,"wb_coeffs":[WB[0],WB[1],WB[2],1.],
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap(),
    }))
    .unwrap();
    let samples = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            let phase = y % side * side + x % side;
            let channel = match pattern.as_bytes()[phase] {
                b'R' => 0,
                b'G' => 1,
                _ => 2,
            };
            let level = pixel(x, y)[channel].clamp(0., 1.);
            (black[phase] + (16383. - black[phase]) * level).round() as u16
        })
        .collect();
    DecodedRaw {
        width,
        height,
        samples,
        metadata,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn head(raw: &DecodedRaw, params: RenderParams) -> WorkingImage {
    CpuRenderer::default()
        .working_image(raw, &params, None)
        .unwrap()
}

#[test]
fn sparse_interpolation_keeps_the_four_corners_including_the_last_column() {
    let mut nodes = vec![Estimate::default(); NODES * NODES];
    assert!(Tile::pack(&nodes).is_none());
    let last = nodes.len() - 1;
    nodes[last] = Estimate {
        color: [1., 0., 0.],
        lift: [0., 0.5, 0.],
    };
    nodes[last - 1].color = [0., 1., 0.];
    nodes[last - NODES].color = [0., 0., 1.];
    nodes[last - NODES - 1].color = [1., 1., 1.];
    // A disjoint run on the same line changes the rank of the last cell.
    nodes[last - SIDE].lift = [1., 0., 0.];
    let tile = Tile::pack(&nodes).unwrap();
    assert!(tile.interpolate(1, SIDE - 1, (0., 0.)).is_none());
    let edge = tile.interpolate(SIDE - 1, SIDE - 1, (1., 1.)).unwrap();
    assert_eq!(edge.color, nodes[last].color);
    assert_eq!(edge.lift, nodes[last].lift);
    let mid = tile.interpolate(SIDE - 1, SIDE - 1, (0.5, 0.5)).unwrap();
    assert_eq!(mid.color, [0.5; 3]);
    assert_eq!(mid.lift, [0., 0.125, 0.]);
    assert_eq!(
        tile.interpolate(0, SIDE - 1, (0., 1.)).unwrap().lift,
        [1., 0., 0.]
    );
}

#[test]
fn bounds_include_interpolation_neighbors_but_ignore_halo_only_corners() {
    let tile = Region {
        x: 7,
        y: 13,
        end_x: 7 + NODES,
        end_y: 13 + NODES,
    };
    assert!(Bounds::default().footprint(tile).is_none());
    for x in [tile.x, tile.end_x - 1] {
        for y in [tile.y, tile.end_y - 1] {
            let mut inside = Bounds::default();
            inside.include(x, y);
            let area = inside.footprint(tile).unwrap();
            assert_eq!((area.width(), area.height()), (2, 2));
            assert_eq!(area.x, tile.x.max(x - 1));
            assert_eq!(area.y, tile.y.max(y - 1));
            let mut outside = Bounds::default();
            outside.include(
                if x == tile.x { x - 1 } else { x + 1 },
                if y == tile.y { y - 1 } else { y + 1 },
            );
            assert!(outside.footprint(tile).is_none());
        }
    }
}

fn assert_same_corners(actual: Option<&Tile>, expected: Option<&Tile>, context: &str) {
    for y in 0..SIDE {
        for x in 0..SIDE {
            for uv in [(0., 0.), (0., 1.), (1., 0.), (1., 1.)] {
                let bits = |tile: Option<&Tile>| {
                    tile?
                        .interpolate(x, y, uv)
                        .map(|e| [e.color.map(f32::to_bits), e.lift.map(f32::to_bits)])
                };
                assert_eq!(bits(actual), bits(expected), "{context}, {x},{y}, {uv:?}");
            }
        }
    }
}

#[test]
fn clustered_fit_matches_full_analysis_at_every_interpolation_corner() {
    // Four tiles meet at the first highlight. The second falls in a
    // partial tile. Both have intact donors outside the clipped bounds.
    for pattern in ["RGGB", XTRANS] {
        let mut raw = mosaic(pattern, 851, 479, |x, y| {
            let distance = |cx, cy| x.abs_diff(cx).max(y.abs_diff(cy));
            let d = distance(SIDE * CELL + 6, SIDE * CELL + 8).min(distance(813, 437));
            let value = 1.6 - 0.85 * ((d as f32 - 10.) / 18.).clamp(0., 1.);
            let blue = 0.6 + 0.01 * ((x / CELL + y / CELL) % 3) as f32;
            [value, 0.91 * value, blue * value]
        });
        raw.metadata.crop_area = Some([3, 5, 840, 468]);
        let image = head(
            &raw,
            RenderParams {
                downsample: 4,
                region: None,
            },
        );
        let frame = Frame::new(&raw);
        let quantum = frame.inv_range.iter().copied().fold(0., f32::max);
        let sensor = GridSensor::new(
            &frame,
            Region {
                x: 3,
                y: 5,
                end_x: 843,
                end_y: 473,
            },
            WB,
            quantum,
        );
        let (width, height) = sensor.dimensions();
        let mut reference = Vec::new();
        let mut scratch = Scratch::default();
        for y in (0..height - 1).step_by(SIDE) {
            for x in (0..width - 1).step_by(SIDE) {
                let tile = Region {
                    x,
                    y,
                    end_x: (x + NODES).min(width),
                    end_y: (y + NODES).min(height),
                };
                let full = analysis::window(&sensor, tile);
                if x == 0 && y == 0 {
                    let hot = sensor
                        .candidates(full, None)
                        .unwrap()
                        .footprint(tile)
                        .unwrap();
                    let narrow = analysis::window(&sensor, hot);
                    assert!(narrow.width() < full.width() && narrow.height() < full.height());
                }
                // Bypass the raw candidate scan and normalize the entire
                // original tile and halo, including entirely cold regions.
                reference.push(scratch.analyze(&sensor, tile, full, None).unwrap());
            }
        }
        assert_eq!(reference.len(), 6);
        assert_eq!(reference.iter().filter(|t| t.is_some()).count(), 5);
        for threads in [1, 4] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let grid = pool.install(|| Grid::build(&image, &raw, WB, None).unwrap());
            assert_eq!(grid.tiles.len(), reference.len());
            for (i, (actual, expected)) in grid.tiles.iter().zip(&reference).enumerate() {
                let context = format!("{pattern}, {threads} threads, tile {i}");
                assert_same_corners(actual.as_deref(), expected.as_deref(), &context);
            }
            let (last, _) = grid.location(image.width - 1, image.height - 1);
            let compact = preview::Estimates::build(&grid, &sensor, &image, last, None).unwrap();
            let bits = |value: Option<Estimate>| {
                value.map(|e| [e.color.map(f32::to_bits), e.lift.map(f32::to_bits)])
            };
            for y in 0..image.height {
                for x in 0..image.width {
                    assert_eq!(
                        bits(grid.estimate(x, y)),
                        bits(compact.get(x, y)),
                        "{pattern}: {x},{y}"
                    );
                }
            }
        }

        let coarse = head(
            &raw,
            RenderParams {
                downsample: 128,
                region: None,
            },
        );
        let coarse_grid = Grid::build(&coarse, &raw, WB, None).unwrap();
        assert!(coarse_grid.preview.is_some());
        assert!(coarse_grid.tiles.is_empty());
        let (first_x, first_y) = coarse_grid.first;
        let ((last_x, last_y), _) = coarse_grid.location(coarse.width - 1, coarse.height - 1);
        let bits = |value: Option<Estimate>| {
            value.map(|e| [e.color.map(f32::to_bits), e.lift.map(f32::to_bits)])
        };
        for y in 0..coarse.height {
            for x in 0..coarse.width {
                let ((i, j), fraction) = coarse_grid.location(x, y);
                let tx = first_x + (i - first_x) / SIDE * SIDE;
                let ty = first_y + (j - first_y) / SIDE * SIDE;
                let region = Region {
                    x: tx,
                    y: ty,
                    end_x: (tx + NODES).min(last_x + 2),
                    end_y: (ty + NODES).min(last_y + 2),
                };
                let reference = scratch.build(&sensor, region, None).unwrap();
                let expected =
                    reference.and_then(|tile| tile.interpolate(i - tx, j - ty, fraction));
                assert_eq!(
                    bits(coarse_grid.estimate(x, y)),
                    bits(expected),
                    "coarse {pattern}: {x},{y}"
                );
            }
        }
    }
}

#[test]
fn cancellation_does_not_return_a_partial_grid() {
    let raw = mosaic("RGGB", 48, 48, |_, _| [1.; 3]);
    let image = head(&raw, RenderParams::full());
    let cancel = AtomicBool::new(true);
    assert!(Grid::build(&image, &raw, WB, Some(&cancel)).is_none());
    let frame = Frame::new(&raw);
    let region = Region {
        x: 0,
        y: 0,
        end_x: 48,
        end_y: 48,
    };
    let sensor = GridSensor::new(&frame, region, WB, 1. / 16383.);
    let mut scratch = Scratch::default();
    let tile = Region {
        x: 0,
        y: 0,
        end_x: 8,
        end_y: 8,
    };
    assert!(scratch.build(&sensor, tile, Some(&cancel)).is_none());
    cancel.store(false, std::sync::atomic::Ordering::Relaxed);
    assert!(scratch
        .build(&sensor, tile, Some(&cancel))
        .unwrap()
        .is_none());
}

#[test]
fn small_and_uniform_inputs_need_no_tiles_but_keep_neutral_white() {
    for (pattern, w, h, level) in [
        ("RGGB", 5, 9, 1.),
        (XTRANS, 11, 17, 1.),
        (XTRANS, 19, 23, 0.96),
        ("BGGR", 73, 39, 1.),
    ] {
        let raw = mosaic(pattern, w, h, |_, _| [level; 3]);
        let image = head(
            &raw,
            RenderParams {
                downsample: 2,
                region: None,
            },
        );
        let grid = Grid::build(&image, &raw, WB, None).unwrap();
        assert!(grid.tiles.is_empty());
        assert_eq!(grid.recover(0, 0, [0.96; 3], None), [0.96; 3]);
        let white = grid.recover(0, 0, [1.; 3], None);
        for (v, gain) in white.into_iter().zip(WB) {
            assert!((v * gain - 2.05).abs() < 1e-5);
        }
    }
}

#[test]
fn clipped_ramp_spans_tile_boundaries_and_matches_a_small_window() {
    let seam = SIDE * CELL + 3;
    for (pattern, horizontal) in [("RGGB", true), (XTRANS, false)] {
        let (w, h, cx, cy) = if horizontal {
            (815, 155, seam, 72)
        } else {
            (155, 815, 72, seam)
        };
        let mut raw = mosaic(pattern, w, h, |x, y| {
            let d = x.abs_diff(cx + 3).max(y.abs_diff(cy + 5)) as f32;
            let value = 1.6 - 0.85 * ((d - 10.) / 18.).clamp(0., 1.);
            [value, 0.91 * value, 0.6 * value]
        });
        raw.metadata.crop_area = Some([3, 5, (w - 9) as u32, (h - 11) as u32]);
        let full = head(&raw, RenderParams::full());
        let grid = Grid::build(&full, &raw, [1.; 3], None).unwrap();
        assert!(grid.tiles.iter().filter(|t| t.is_some()).count() >= 2);
        let center = grid.recover(cx, cy, [1., 1., 0.96], None);
        assert!((center[0] - 1.6).abs() < 0.04, "{pattern}: {center:?}");
        assert!((center[1] - 1.456).abs() < 0.04);
        assert!((center[2] - 0.96).abs() <= f32::EPSILON);

        let (left, top) = (cx - 19, cy - 18);
        let crop = head(&raw, RenderParams::for_region(left, top, 39, 37));
        let local = Grid::build(&crop, &raw, [1.; 3], None).unwrap();
        for y in 0..crop.height {
            for x in 0..crop.width {
                let pixel = full.cam[(y + top) * full.width + x + left];
                assert_eq!(
                    local.recover(x, y, pixel, None),
                    grid.recover(x + left, y + top, pixel, None),
                    "{pattern} at {x},{y}"
                );
            }
        }
    }
}

#[test]
fn color_estimate_keeps_measured_values_as_the_last_channel_saturates() {
    let estimate = Estimate {
        color: [0.75, 0.6825, 0.45],
        lift: [1., 0., 0.],
    };
    let mut previous = 0.;
    for code in 900..=1000 {
        let blue = code as f32 / 1000.;
        let camera = [1., 1., blue];
        let result = estimate.recover(camera, [1., 2., blue]);
        assert!((result[0] - blue / 0.6).abs() < 1e-5);
        assert!((result[1] - 0.91 * result[0]).abs() < 1e-5);
        assert!((result[2] - blue).abs() <= f32::EPSILON);
        assert!(result[0] >= previous);
        previous = result[0];
    }
    let signed = [1., -0.03, 0.1];
    assert_eq!(estimate.recover(signed, signed), signed);
}
