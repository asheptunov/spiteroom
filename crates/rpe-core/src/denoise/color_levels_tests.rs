use super::{preview::filter_preview_bands, *};
use crate::{
    calibration::Calibration,
    denoise::{ChromaTuning, DenoiseApply, NoiseModel},
    develop::V2Minor,
    DevelopSettings,
};

type Rgb = [f32; 3];

/// Guide planes of a synthetic photo with unit white balance.
fn planes(size: usize, iso: u32, photo: impl Fn(usize, usize) -> Rgb + Sync) -> DenoisePlanes {
    let block = |x: usize, y: usize| {
        let mut mean = [0f32; 3];
        for dy in 0..4 {
            for dx in 0..4 {
                let rgb = photo(x + dx, y + dy);
                (0..3).for_each(|c| mean[c] += rgb[c] / 16.);
            }
        }
        mean
    };
    let calib = Calibration::default();
    let mut p = DenoisePlanes::build((0, 0, size, size), [1.; 2], &calib, block, None).unwrap();
    p.set_noise_model(NoiseModel::from_iso(Some(iso)), Default::default());
    p
}

fn edit() -> DevelopSettings {
    let mut edit = DevelopSettings::default();
    assert!(edit.upgrade_process());
    edit
}

fn pass<'a>(
    p: &'a DenoisePlanes,
    color: f32,
    edit: &DevelopSettings,
    rows: usize,
) -> DenoiseApply<'a> {
    let tuning = ChromaTuning::new(edit, None);
    let calib = Calibration::default();
    DenoiseApply::prepare_scoped(
        p,
        color,
        0.,
        &calib,
        p.scope(false, rows),
        tuning.filter,
        None,
    )
    .unwrap()
    .tune_color(Some(400), tuning, &calib, None)
    .unwrap()
}

/// Gaussian noise that depends only on the position.
fn noise(x: usize, y: usize, channel: usize) -> f32 {
    let mut s = (x as u32).wrapping_mul(73_856_093)
        ^ (y as u32).wrapping_mul(19_349_663)
        ^ (channel as u32).wrapping_mul(83_492_791);
    (0..12).fold(-6., |sum, _| {
        s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        sum + (s >> 8) as f32 / (1u32 << 24) as f32
    })
}

/// `rgb` as a sensor at `iso` would record it.
fn noisy(rgb: Rgb, iso: u32, x: usize, y: usize) -> Rgb {
    let model = NoiseModel::from_iso(Some(iso));
    std::array::from_fn(|c| rgb[c] + model.sigma(rgb[c]) * noise(x, y, c))
}

fn chroma([r, g, b]: Rgb) -> [f32; 2] {
    let y = (r + 2. * g + b) / 4.;
    [r - y, b - y]
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

#[test]
fn color_noise_goes_and_strong_colors_keep_their_saturation() {
    for rgb in [[0.16, 0.10, 0.04], [0.15; 3], [0.02, 0.05, 0.03]] {
        let photo = |x, y| noisy(rgb, 12800, x, y);
        let p = planes(128, 12800, photo);
        let pass = pass(&p, 25., &edit(), 128);
        let (mut before, mut after, mut mean) = (0., 0., [0f32; 2]);
        for y in 32..96 {
            for x in 32..96 {
                let source = photo(x, y);
                let guide = (rgb[0] + 2. * rgb[1] + rgb[2]) / 4.;
                let alone = Surroundings {
                    cam: &[source],
                    width: 1,
                    at: (0, 0),
                };
                let color = chroma(pass.apply_relative_guided(x, y, source, guide, alone));
                before += distance(chroma(source), chroma(rgb)).powi(2);
                after += distance(color, chroma(rgb)).powi(2);
                (0..2).for_each(|c| mean[c] += color[c] / 4096.);
            }
        }
        // What is left on strong colors follows the noise in brightness.
        assert!(after < 0.05 * before, "{rgb:?}: {after} of {before}");
        assert!(distance(mean, chroma(rgb)) < 8e-4, "{rgb:?}: {mean:?}");
    }
}

#[test]
fn wide_blotches_melt_but_equally_bright_colors_stay_apart() {
    // Both sides have a brightness of 0.15. Blotches 24 px wide lie on both.
    let (red, violet) = ([0.36, 0.10, 0.04], [0.15, 0.09, 0.27]);
    let photo = |x: usize, y: usize| {
        let wave = |v: usize| (v as f32 * std::f32::consts::TAU / 48.).sin();
        let blotch = 0.02 * wave(x) * wave(y);
        let [r, g, b] = if x < 96 { red } else { violet };
        [r + blotch, g, b - blotch]
    };
    let p = planes(192, 12800, photo);
    let pass = pass(&p, 25., &edit(), 192);
    let rms = |from: usize, to: usize, clean: Rgb| {
        let mut sums = [0f32; 2];
        for y in 48..144 {
            for x in from..to {
                let source = photo(x, y);
                sums[0] += distance(chroma(source), chroma(clean)).powi(2);
                sums[1] += distance(chroma(pass.apply(x, y, source)), chroma(clean)).powi(2);
            }
        }
        (sums[1] / sums[0]).sqrt()
    };
    assert!(rms(24, 80, red) < 0.4, "{}", rms(24, 80, red));
    assert!(rms(112, 168, violet) < 0.4, "{}", rms(112, 168, violet));
    // Colors four pixels from the boundary stay closer to their own side.
    let apart = distance(chroma(red), chroma(violet));
    for y in 60..130 {
        for (x, own) in [(91, red), (100, violet)] {
            let color = chroma(pass.apply(x, y, photo(x, y)));
            assert!(distance(color, chroma(own)) < 0.2 * apart, "{x} {y}");
        }
    }
}

#[test]
fn small_colored_details_survive_in_clean_photos_only() {
    // A yellow spot 8 px wide on equally bright gray.
    let (gray, yellow) = ([0.2; 3], [0.26, 0.23, 0.08]);
    let photo = |x: usize, y: usize| {
        let inside = (60..68).contains(&x) && (60..68).contains(&y);
        if inside {
            yellow
        } else {
            gray
        }
    };
    let kept = |iso| {
        let p = planes(128, iso, photo);
        let color = chroma(pass(&p, 25., &edit(), 128).apply(64, 64, yellow));
        distance(color, [0.; 2]) / distance(chroma(yellow), [0.; 2])
    };
    assert!(kept(100) > 0.9, "{}", kept(100));
    assert!(kept(25600) < kept(100) - 0.1, "{}", kept(25600));
}

#[test]
fn fringes_and_false_color_on_brightness_edges_go() {
    // A lens adds blue to the last 2 px of a bright area.
    let (dark, bright) = ([0.04; 3], [0.6; 3]);
    let photo = |x: usize, _: usize| match x {
        0..=61 => dark,
        62..=63 => [0.25, 0.3, 0.5],
        _ => bright,
    };
    let p = planes(128, 400, photo);
    let pass = pass(&p, 25., &edit(), 128);
    for y in 40..80 {
        for x in 56..72 {
            let source = photo(x, y);
            let [cr, cb] = chroma(pass.apply(x, y, source));
            assert!(cr.abs() < 0.012 && cb.abs() < 0.012, "{x}: {cr} {cb}");
        }
    }
}

#[test]
fn an_edge_keeps_the_color_of_its_own_side() {
    // Bright yellow against white. Neither may leak into the other.
    let (yellow, white) = ([0.75, 0.62, 0.03], [0.95; 3]);
    let photo = |x: usize, _: usize| if x < 62 { yellow } else { white };
    let p = planes(128, 6400, photo);
    let pass = pass(&p, 60., &edit(), 128);
    for y in 40..80 {
        for x in 50..62 {
            let color = chroma(pass.apply(x, y, yellow));
            let lost = distance(color, chroma(yellow)) / distance(chroma(yellow), [0.; 2]);
            assert!(lost < 0.15, "{x}: {lost}");
        }
        for x in 63..74 {
            let color = chroma(pass.apply(x, y, white));
            assert!(distance(color, [0.; 2]) < 0.05, "{x}: {color:?}");
        }
    }
}

/// All pixels of a square photo.
fn pixels(size: usize, photo: impl Fn(usize, usize) -> Rgb) -> Vec<Rgb> {
    (0..size * size)
        .map(|i| photo(i % size, i / size))
        .collect()
}

/// The filter with the pixels around each one, as in a render.
fn render<'a>(pass: &'a DenoiseApply, cam: &'a [Rgb]) -> impl Fn(usize, usize) -> Rgb + 'a {
    let width = cam.len().isqrt();
    move |x, y| {
        let source = cam[y * width + x];
        let y_pix = (source[0] + 2. * source[1] + source[2]) / 4.;
        let at = (x, y);
        pass.apply_relative_guided(x, y, source, y_pix, Surroundings { cam, width, at })
    }
}

#[test]
fn a_thin_line_keeps_its_own_color() {
    // White, 6 px wide, on green. The lens adds blue on one side and takes it
    // away on the other. No 4x4 block shows the line alone.
    let (green, white) = ([0.03, 0.06, 0.03], [0.6; 3]);
    let photo = |x: usize, y: usize| match (x + y / 2) % 64 {
        30 => [0.27, 0.3, 0.42],
        31..=34 => white,
        35 => [0.33, 0.3, 0.18],
        _ => green,
    };
    let p = planes(128, 1600, photo);
    let pass = pass(&p, 60., &edit(), 128);
    let cam = pixels(128, photo);
    let filtered = render(&pass, &cam);
    let (mut with, mut without, mut count) = (0., 0., 0.);
    for y in 40..80 {
        for x in (16..112).filter(|x| (30..=35).contains(&((x + y / 2) % 64))) {
            with += distance(chroma(filtered(x, y)), [0.; 2]);
            without += distance(chroma(pass.apply(x, y, photo(x, y))), [0.; 2]);
            count += 1.;
        }
    }
    let (with, without) = (with / count, without / count);
    assert!(with < 0.025 && with < 0.4 * without, "{with} {without}");
}

#[test]
fn pixels_halfway_up_an_edge_get_a_color_between_both_sides() {
    let (yellow, gray) = ([0.6, 0.55, 0.06], [0.09; 3]);
    let half: Rgb = std::array::from_fn(|c| 0.5 * (yellow[c] + gray[c]));
    let photo = |x: usize, _: usize| match x {
        0..=61 => yellow,
        62 => half,
        _ => gray,
    };
    let p = planes(128, 400, photo);
    let pass = pass(&p, 60., &edit(), 128);
    let cam = pixels(128, photo);
    let filtered = render(&pass, &cam);
    for y in 40..80 {
        let off = distance(chroma(filtered(62, y)), chroma(half));
        assert!(off < 0.3 * distance(chroma(half), [0.; 2]), "{off}");
    }
}

#[test]
fn false_color_along_an_edge_becomes_a_mix_of_both_sides() {
    // Reconstructing a slanted edge leaves long stretches of teal and magenta
    // on its last pixels. They are too long to average out.
    let (blue, brown) = ([0.40, 0.45, 0.62], [0.03, 0.02, 0.01]);
    let part = |x: usize, y: usize| match (y + x / 24).checked_sub(61) {
        None => 0.,
        Some(0) => 0.3,
        Some(1) => 0.7,
        Some(_) => 1.,
    };
    let clean = |x: usize, y: usize| -> Rgb {
        let t = part(x, y);
        std::array::from_fn(|c| brown[c] + t * (blue[c] - brown[c]))
    };
    let photo = |x: usize, y: usize| {
        let [r, g, b] = clean(x, y);
        let on_edge = (60..64).contains(&(y + x / 24));
        let tint = match (on_edge, x / 24 % 2) {
            (false, _) => 0.,
            (_, 0) => 0.12,
            _ => -0.12,
        };
        [r + tint * g, g, b]
    };
    let p = planes(128, 1600, photo);
    let pass = pass(&p, 25., &edit(), 128);
    let cam = pixels(128, photo);
    let filtered = render(&pass, &cam);
    let (mut before, mut after) = (0., 0.);
    for x in 30..100 {
        for y in 50..70 {
            before += distance(chroma(photo(x, y)), chroma(clean(x, y)));
            after += distance(chroma(filtered(x, y)), chroma(clean(x, y)));
        }
    }
    assert!(after < 0.35 * before, "{after} of {before}");
}

#[test]
fn a_line_near_an_edge_keeps_its_own_color() {
    // An orange line on a dark branch, 5 px away from a blue sky.
    let photo = |x: usize, y: usize| match (x + y / 4).saturating_sub(15) {
        0..=61 => [0.10, 0.20, 0.45],
        67..=69 => [0.12, 0.08, 0.04],
        _ => [0.01; 3],
    };
    let p = planes(128, 1600, photo);
    let pass = pass(&p, 60., &edit(), 128);
    let cam = pixels(128, photo);
    let filtered = render(&pass, &cam);
    let (mut off, mut all) = (0., 0.);
    for y in 60..90 {
        for x in 67..70 {
            let x = x + 15 - y / 4;
            let own = chroma(photo(x, y));
            off += distance(chroma(filtered(x, y)), own);
            all += distance(own, [0.; 2]);
        }
    }
    assert!(off < 0.6 * all, "{off} of {all}");
}

#[test]
fn areas_do_not_depend_on_single_pixels_around() {
    let photo = |x: usize, y: usize| noisy([0.2, 0.15, 0.1], 1600, x, y);
    let p = planes(128, 1600, photo);
    let pass = pass(&p, 25., &edit(), 128);
    let cam = pixels(128, photo);
    let filtered = render(&pass, &cam);
    for y in 40..80 {
        for x in 40..80 {
            assert_eq!(filtered(x, y), pass.apply(x, y, photo(x, y)), "{x} {y}");
        }
    }
}

#[test]
fn shadows_do_not_take_on_the_full_color_of_a_bright_area() {
    let (orange, dark) = ([0.55, 0.36, 0.04], [0.008; 3]);
    let photo = |x: usize, y: usize| {
        let (dx, dy) = (x as f32 - 64., y as f32 - 64.);
        if dx * dx + dy * dy <= 400. {
            orange
        } else {
            dark
        }
    };
    let p = planes(128, 12800, photo);
    let pass = pass(&p, 25., &edit(), 128);
    for x in 86..96 {
        let [r, g, b] = pass.apply(x, 64, dark);
        assert!((r - b).abs().max((r - g).abs()) < 0.006, "{x}: {r} {g} {b}");
    }
}

#[test]
fn moire_from_fine_patterns_counts_as_noise() {
    let photo = |x: usize, y: usize| {
        let wave = (x as f32 * std::f32::consts::TAU / 24.).sin();
        let tint = if (40..88).contains(&y) {
            0.05 * wave
        } else {
            0.
        };
        [0.2 + tint, 0.2, 0.2 - tint]
    };
    let left = |pattern: f32| {
        let mut p = planes(128, 100, photo);
        p.set_nyquist(vec![pattern; 32 * 32]);
        let pass = pass(&p, 25., &edit(), 128);
        (40..88).fold(0f32, |most, x| {
            most.max(distance(chroma(pass.apply(x, 64, photo(x, 64))), [0.; 2]))
        })
    };
    assert!(left(0.02) < 0.7 * left(0.), "{} {}", left(0.02), left(0.));
}

/// A gray background and a colored stripe 24 px wide, equally bright.
fn stripe(x: usize, _: usize) -> Rgb {
    if (52..76).contains(&x) {
        [0.075, 0.053, 0.039]
    } else {
        [0.055; 3]
    }
}

#[test]
fn a_small_colored_area_does_not_fade_into_an_equally_bright_background() {
    let own = chroma(stripe(64, 0));
    for iso in [200, 640] {
        let photo = |x: usize, y: usize| noisy(stripe(x, y), iso, x, y);
        let p = planes(128, iso, photo);
        let pass = pass(&p, 25., &edit(), 128);
        let mean = |xs: std::ops::Range<usize>| {
            let mut sum = [0f32; 2];
            for y in 40..88 {
                for x in xs.clone() {
                    // Without noise in brightness, which scales the color too.
                    let color = chroma(pass.apply(x, y, stripe(x, y)));
                    (0..2).for_each(|c| sum[c] += color[c] / (48 * xs.len()) as f32);
                }
            }
            sum
        };
        let (inside, beside) = (mean(58..70), mean(80..92));
        let strength = distance(own, [0.; 2]);
        assert!(distance(inside, own) < 0.2 * strength, "{iso}: {inside:?}");
        assert!(
            distance(beside, [0.; 2]) < 0.1 * strength,
            "{iso}: {beside:?}"
        );
    }
}

/// A dark gray head below a green background that is almost as bright, with a
/// thin light rim between them.
fn head(_: usize, y: usize) -> Rgb {
    match y {
        0..=95 => [0.046, 0.062, 0.043],
        96..=99 => [0.086, 0.082, 0.092],
        _ => [0.054, 0.048, 0.062],
    }
}

/// How far the color of the top 16 px of the head moves towards the background.
fn bled(iso: u32, version: V2Minor) -> f32 {
    let p = planes(192, iso, |x, y| noisy(head(x, y), iso, x, y));
    let mut edit = edit();
    edit.v2_minor = version;
    let pass = pass(&p, 60., &edit, 192);
    let (own, other) = (chroma(head(0, 104)), chroma(head(0, 40)));
    let mut mean = [0f32; 2];
    for y in 100..116 {
        for x in 48..144 {
            let color = chroma(pass.apply(x, y, head(x, y)));
            (0..2).for_each(|c| mean[c] += color[c] / (16. * 96.));
        }
    }
    distance(mean, own) / distance(other, own)
}

#[test]
fn a_background_does_not_color_the_outline_of_a_subject_as_bright_as_itself() {
    // The simulated sensor at ISO 2400 is as noisy as a real one at about 5000.
    let [before, now] = [V2Minor::V2_1, V2Minor::V2_2].map(|version| bled(2400, version));
    assert!(before > 0.2, "{before}");
    assert!(now < 0.1, "{now}");
}

/// Orange turns blue over 80 px, in patches of 12 px like feathers.
fn feathers(x: usize, y: usize) -> Rgb {
    let (orange, blue) = ([0.17, 0.04, 0.01], [0.02, 0.05, 0.14]);
    let patch = noise(x / 12, y / 12, 7).clamp(-1.5, 1.5);
    let share = ((x as f32 - 56.) / 80. + 0.2 * patch).clamp(0., 1.);
    std::array::from_fn(|c| orange[c] + share * (blue[c] - orange[c]))
}

#[test]
fn soft_transitions_do_not_break_into_patches_at_high_iso() {
    let left = |iso: u32| {
        let photo = |x: usize, y: usize| noisy(feathers(x, y), iso, x, y);
        let p = planes(192, iso, photo);
        let pass = pass(&p, 25., &edit(), 192);
        let spread = |color: &dyn Fn(usize, usize) -> [f32; 2]| {
            let mut sum = 0.;
            for x in 72..120 {
                let column: Vec<_> = (48..144).map(|y| color(x, y)).collect();
                let mean = [0, 1].map(|c| column.iter().map(|v| v[c]).sum::<f32>() / 96.);
                sum += column
                    .iter()
                    .map(|&v| distance(v, mean).powi(2))
                    .sum::<f32>();
            }
            sum.sqrt()
        };
        spread(&|x, y| chroma(pass.apply(x, y, feathers(x, y))))
            / spread(&|x, y| chroma(feathers(x, y)))
    };
    // The simulated sensor at ISO 6400 is as noisy as a real one at about 20000.
    assert!(left(640) > 0.6, "{}", left(640));
    assert!(left(6400) < 0.35, "{}", left(6400));
}

#[test]
fn fine_patterns_do_not_let_a_background_in() {
    // Fine lines allow false color. The green area beside them isn't any.
    let (brown, green) = ([0.27, 0.19, 0.11], [0.17, 0.22, 0.15]);
    let photo = |x: usize, _: usize| if x < 64 { brown } else { green };
    let mut p = planes(128, 200, photo);
    p.set_nyquist(vec![0.008; 32 * 32]);
    let pass = pass(&p, 60., &edit(), 128);
    let apart = distance(chroma(brown), chroma(green));
    for (x, own) in [(40, brown), (54, brown), (73, green), (88, green)] {
        let color = chroma(pass.apply(x, 64, photo(x, 64)));
        assert!(distance(color, chroma(own)) < 0.2 * apart, "{x}: {color:?}");
    }
}

#[test]
fn every_control_moves_the_right_way() {
    let photo = |x: usize, y: usize| {
        let wave = |v: usize| (v as f32 * std::f32::consts::TAU / 64.).sin();
        let tint = 0.12 * wave(x) * wave(y);
        [0.2 + tint, 0.2 - tint / 2., 0.2]
    };
    let p = planes(192, 200, photo);
    let left = |color: f32, detail: f32, smoothness: f32| {
        let mut edit = edit();
        (edit.color_detail, edit.color_smoothness) = (detail, smoothness);
        let pass = pass(&p, color, &edit, 192);
        let mut sum = 0.;
        for y in (64..128).step_by(3) {
            for x in (64..128).step_by(3) {
                sum += distance(chroma(pass.apply(x, y, photo(x, y))), [0.; 2]);
            }
        }
        sum
    };
    let normal = left(25., 50., 50.);
    let above = [left(60., 50., 50.), left(100., 50., 50.)];
    assert!(left(0., 50., 50.) > left(12., 50., 50.) && left(12., 50., 50.) > normal);
    assert!(
        above[0] < normal && above[1] < above[0],
        "{normal} {above:?}"
    );
    assert!(left(25., 100., 50.) > normal && left(25., 0., 50.) < normal);
    assert!(left(25., 50., 0.) > normal && left(25., 50., 100.) < normal);
}

#[test]
fn crops_match_the_whole_photo_and_cancel_stops() {
    let photo = |x: usize, y: usize| {
        let base = if (x + 2 * y) % 90 < 40 {
            [0.5, 0.3, 0.1]
        } else {
            [0.05, 0.07, 0.1]
        };
        noisy(base, 3200, x, y)
    };
    let p = planes(256, 3200, photo);
    let cam = pixels(256, photo);
    for smoothness in [0., 50., 80., 100.] {
        let mut edit = edit();
        edit.color_smoothness = smoothness;
        let full = pass(&p, 60., &edit, 256);
        for rows in [1, 7, 40, 63, 130] {
            let part = pass(&p, 60., &edit, rows);
            for y in rows.saturating_sub(9)..rows {
                for x in 0..256 {
                    let part = render(&part, &cam)(x, y).map(f32::to_bits);
                    let full = render(&full, &cam)(x, y).map(f32::to_bits);
                    assert_eq!(full, part, "{smoothness} {rows} {x} {y}");
                }
            }
        }
    }
    let cancel = AtomicBool::new(true);
    assert!(filter(
        &p,
        Reach::new(25., 0., 0., Limit::Strict),
        64,
        Some(&cancel)
    )
    .is_none());
}

#[test]
fn preview_color_bands_match_the_full_grid() {
    let (width, height) = (43, 547);
    let model = NoiseModel::from_iso(Some(3200));
    let gains = [1.5, 2.];
    let cell = |k: usize| {
        let (x, y) = (k % width, k / width);
        let l = if y < 256 { 0.02 } else { 0.35 };
        [
            l + noise(x, y, 0) * 0.003,
            noise(x, y, 1) * 0.008,
            noise(x, y, 2) * 0.009,
        ]
    };
    for (downsample, areas) in [(2, Limit::V2_1), (4, Limit::Strict), (8, Limit::Strict)] {
        let reach = Reach::new(65., -0.7, 0.8, areas);
        let expected = Grid {
            width,
            height,
            roots: Roots::new(model),
            gains,
            samples: (downsample * downsample) as f32 / 4.,
            first: preview_level(downsample),
            cell,
            pattern: |_| 0.,
        }
        .smooth(reach, height, None)
        .unwrap();
        let mut actual = (0..width * height).map(cell).collect::<Vec<_>>();
        filter_preview_bands(
            &mut actual,
            (width, downsample),
            (gains, model),
            reach,
            cell,
            None,
            256,
        )
        .unwrap();
        for (i, pixel) in actual.iter().enumerate() {
            let y = expected.y[i];
            for (c, color) in pixel[1..].iter().zip(expected.color[i]) {
                assert_eq!(
                    c.to_bits(),
                    ((y + color).max(0.).powi(2) - y * y).to_bits(),
                    "{downsample}: {i}"
                );
            }
        }
    }
}
