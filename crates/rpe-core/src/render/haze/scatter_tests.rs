use super::*;
use crate::color::WorkingSpace;

const Y: Rgb = WorkingSpace::LinearSrgb.to_xyz_matrix()[1];
const SIZE: (usize, usize) = (96, 64);

/// Gray haze that thickens towards the top, above a clear foreground of dark
/// ground with a little texture, and one bright twig.
fn cells() -> Vec<Rgb> {
    let (width, height) = SIZE;
    (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            let haze = (1. - 1.5 * y as f32 / height as f32).max(0.);
            let ground = if (x + y) % 2 == 0 { 0.01 } else { 0.08 };
            if x == 48 && y > 8 {
                return [1.3, 1.3, 1.3];
            }
            [0.5, 0.52, 0.6].map(|c| ground + haze * (c - ground))
        })
        .collect()
}

fn fit(cells: &[Rgb], unit: f32) -> Scatter {
    Scatter::fit(SIZE.0, SIZE.1, Y, cells, unit, None).unwrap()
}

#[test]
fn decay_matches_the_exponential_function() {
    for i in 0..=1200 {
        let t = i as f32 * 0.01;
        assert!((decay(t) - (-t).exp()).abs() < 2e-5, "{t}");
    }
}

#[test]
fn a_thin_bright_twig_does_not_set_the_haze_color() {
    let scatter = fit(&cells(), 1.);
    for (found, haze) in scatter.color.iter().zip([0.5, 0.52, 0.6]) {
        assert!((found - haze).abs() < 0.03, "{:?}", scatter.color);
    }
}

#[test]
fn a_broad_hazy_patch_outweighs_narrow_sunlit_stripes() {
    let (width, height) = SIZE;
    let sky = [0.42, 0.48, 0.56];
    let mut scene = vec![[0.04; 3]; width * height];
    for (y, row) in scene.chunks_exact_mut(width).enumerate() {
        // A four-cell glint survives a 3×3 minimum but is too narrow to
        // represent a hazy sky.
        row[20..24].fill([1.2; 3]);
        if (20..40).contains(&y) {
            row[50..70].fill(sky);
        }
    }
    let found = fit(&scene, 1.).color;
    for (actual, expected) in found.into_iter().zip(sky) {
        assert!((actual - expected).abs() < 1e-5, "{found:?}");
    }
}

#[test]
fn tied_scores_do_not_favor_the_last_scanline() {
    let (width, height) = SIZE;
    let mut scene = vec![[0.25; 3]; width * height];
    scene[..width].fill([1.4; 3]);
    let top = fit(&scene, 1.).color;
    scene.reverse();
    assert_eq!(top, fit(&scene, 1.).color);
    assert!((top[0] - 0.25).abs() < 0.03, "{top:?}");
}

#[test]
fn adding_haze_keeps_near_blacks_dark_and_fades_distance_to_the_haze_color() {
    let scatter = fit(&cells(), 1.);
    let ground = scatter.apply([0.2, 0.97], [0.01; 3], -100.);
    for (v, haze) in ground.iter().zip(scatter.color) {
        assert!(*v < haze / 8., "{ground:?}");
    }
    let distance = scatter.apply([0.2, 0.05], [0.3; 3], -100.);
    for (v, haze) in distance.iter().zip(scatter.color) {
        assert!((v - haze).abs() < 0.03, "{distance:?}");
    }
}

#[test]
fn both_directions_are_continuous_and_ordered_at_every_amount() {
    let scatter = fit(&cells(), 1.);
    let uv = [0.3, 0.4];
    for rgb in [[0.05; 3], [0.02, 0.2, 0.4], [0.3, 0.1, 0.001]] {
        assert_eq!(scatter.apply(uv, rgb, 0.), rgb);
        let mut previous = scatter.apply(uv, rgb, -100.);
        for step in -999..=1000 {
            let now = scatter.apply(uv, rgb, step as f32 * 0.1);
            for c in 0..3 {
                assert!(now[c] >= 0. && now[c] <= previous[c] + 1e-6);
                assert!(previous[c] - now[c] < 0.004);
            }
            previous = now;
        }
    }
    for amount in [-100., -50., 50., 100.] {
        let mut previous = 0.;
        for i in 0..=1000 {
            let v = scatter.apply(uv, [i as f32 * 0.001; 3], amount)[1];
            assert!(v >= previous - 1e-6, "{amount} {i}");
            previous = v;
        }
    }
}

#[test]
fn a_brighter_exposure_scales_the_result_instead_of_changing_the_haze() {
    let normal = fit(&cells(), 1.);
    let doubled: Vec<_> = cells().iter().map(|c| c.map(|v| v * 2.)).collect();
    let doubled = fit(&doubled, 0.5);
    for amount in [-60., 60.] {
        let a = normal.apply([0.6, 0.3], [0.2, 0.3, 0.4], amount);
        let b = doubled.apply([0.6, 0.3], [0.4, 0.6, 0.8], amount);
        assert!((0..3).all(|c| (2. * a[c] - b[c]).abs() < 1e-5));
    }
}

#[test]
fn flat_dark_tiny_and_invalid_photos_are_safe() {
    let flat = Scatter::fit(4, 4, Y, &[[0.3; 3]; 16], 1., None).unwrap();
    for amount in [-100., 100.] {
        let v = flat.apply([0.5; 2], [0.3; 3], amount);
        assert!(v.iter().all(|v| (v - 0.3).abs() < 1e-4));
    }
    let black = Scatter::fit(1, 1, Y, &[[0.; 3]], 1., None).unwrap();
    assert_eq!(black.apply([1.; 2], [0.; 3], 100.), [0.; 3]);
    let added = black.apply([1.; 2], [0.; 3], -100.);
    assert!(added.iter().all(|v| (0. ..0.001).contains(v)));
    // Clipped or invalid input never reaches the map.
    let nan = black.apply([0.; 2], [f32::NAN; 3], 0.);
    assert!(nan.iter().all(|v| v.is_nan()));
    assert!(Scatter::fit(1, 1, Y, &[[f32::NAN; 3]], 1., None).is_none());
    assert!(Scatter::fit(0, 0, Y, &[], 1., None).is_none());
    assert!(Scatter::fit(1, 1, Y, &[[0.1; 3]], 0., None).is_none());
    let stop = AtomicBool::new(true);
    assert!(Scatter::fit(1, 1, Y, &[[0.1; 3]], 1., Some(&stop)).is_none());
}

#[test]
fn bright_haze_preserves_channels_above_it() {
    let scatter = fit(&cells(), 1.);
    for amount in [-100., -20., 20., 100.] {
        let white = scatter.apply([0.5, 0.1], [1.2, 0.9, 0.2], amount);
        assert_eq!(white[..2], [1.2, 0.9]);
        assert!((white[2] - 0.2) * amount < 0.);
    }
}

#[test]
fn dim_sky_fades_even_a_bright_branch_when_adding_haze() {
    let sky = [0.04, 0.08, 0.14];
    let twig = [0.45, 0.29, 0.18];
    let mut scene = vec![sky; SIZE.0 * SIZE.1];
    for row in scene.chunks_exact_mut(SIZE.0) {
        row[SIZE.0 / 2] = twig;
    }
    let scatter = fit(&scene, 1.);
    let uv = [0.5; 2];
    for amount in [0., 25., 100.] {
        assert_eq!(scatter.apply(uv, twig, amount), twig);
    }
    let mut previous = twig;
    for amount in [-25., -50., -100.] {
        let faded = scatter.apply(uv, twig, amount);
        for i in 0..3 {
            assert!(faded[i] < previous[i] && faded[i] >= sky[i], "{faded:?}");
        }
        previous = faded;
    }
    assert!(previous[0] < previous[2], "{previous:?}");
}

#[test]
fn softer_guidance_only_lifts_the_dark_side_when_adding_haze() {
    let mut scene = vec![[0.04, 0.08, 0.14]; SIZE.0 * SIZE.1];
    for row in scene.chunks_exact_mut(SIZE.0) {
        row[..SIZE.0 / 2].fill([0.002; 3]);
    }
    let mut scatter = fit(&scene, 1.);
    let sample = |s: &Scatter, amount| s.apply([0.49, 0.5], [0.002; 3], amount);
    let added = sample(&scatter, -100.);
    let cleared = sample(&scatter, 100.);
    for cell in &mut scatter.map {
        cell[2..].fill(0.);
    }
    assert_eq!(cleared, sample(&scatter, 100.));
    assert!(added[2] > sample(&scatter, -100.)[2]);
}

#[test]
fn a_glint_near_a_dark_edge_fades_monotonically() {
    let (width, height) = (256, 128);
    let mut scene = vec![[0.; 3]; width * height];
    for row in scene.chunks_exact_mut(width) {
        row[128..192].fill([0.01; 3]);
        row[192..].fill([0.08; 3]);
    }
    let glint = [0.2; 3];
    scene[64 * width + 119] = glint;
    let uv = [119.5 / width as f32, 64.5 / height as f32];
    let scatter = Scatter::fit(width, height, Y, &scene, 1., None).unwrap();
    let mut last = glint[0];
    for step in 1..=100 {
        let value = scatter.apply(uv, glint, -(step as f32))[0];
        assert!(
            value <= last && value >= 0.08,
            "{step}: {value} after {last}"
        );
        last = value;
    }
    assert!(last < glint[0]);
}

#[test]
fn scene_variation_changes_only_clearing() {
    let flat = fit(&vec![[0.4; 3]; SIZE.0 * SIZE.1], 1.);
    let mut varied = fit(&cells(), 1.);
    assert!(flat.clear_bias < 0.);
    assert!(varied.clear_bias > flat.clear_bias);
    // Keep the pixel, air color and depth map identical while changing
    // only the scene statistic. A flat scene needs less clearing.
    let pixel = [0.32; 3];
    let apply = |s: &Scatter, amount| s.apply([0.3, 0.35], pixel, amount);
    let cleared = apply(&varied, 50.);
    let hazed = apply(&varied, -100.);
    varied.clear_bias = flat.clear_bias;
    assert!(apply(&varied, 50.)[0] > cleared[0]);
    assert_eq!(apply(&varied, -100.), hazed);
}
