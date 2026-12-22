//! Partially clipped green against a darker surface. Only red and blue
//! remain usable for judging whether the intact color is relevant.
use super::*;

const WB: Rgb = [1.85, 1., 2.05];

fn cloud(x: usize, y: usize) -> Rgb {
    let n = noise(x, y);
    let green = if x % 24 >= 18 {
        1.
    } else {
        (0.996 + 0.006 * n).min(1.)
    };
    [0.875 + 0.001 * n, green, 0.79 + 0.001 * n]
}

fn render(
    plate: &DecodedRaw,
    ds: usize,
    region: Option<(usize, usize, usize, usize)>,
    rev: Rev,
) -> RenderedImage {
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(
            plate,
            &RenderParams {
                downsample: ds,
                region,
            },
            None,
        )
        .unwrap();
    cpu.render_working(&head, plate, &edit(rev), None).unwrap()
}

fn green(out: &RenderedImage, ds: usize, x: usize) -> u8 {
    // Center of a 6x6 native cell or the reduced sample at its origin.
    let offset = if ds == 1 { 3 } else { 0 };
    out.rgba[4 * ((36 + offset) / ds * out.width + (x + offset) / ds) + 1]
}

#[test]
fn sparse_contacts_do_not_switch_the_whole_block_to_the_donor_color() {
    let rays: [(isize, isize); 8] = [
        (0, -1),
        (1, 0),
        (0, 1),
        (-1, 0),
        (1, -1),
        (1, 1),
        (-1, 1),
        (-1, -1),
    ];
    // Nine independent centers have zero through eight matching donors.
    for distance in [1, 3, 5] {
        let plate = raw(WB, 15360, |x, y| {
            let n = x / 126;
            let dx = (x as isize - (126 * n + 60) as isize).div_euclid(6);
            let dy = (y as isize - 36).div_euclid(6);
            if rays
                .iter()
                .take(n)
                .any(|&(i, j)| (dx, dy) == (i * distance, j * distance))
            {
                [0.4375, 0.505, 0.395]
            } else {
                cloud(x, y)
            }
        });
        for ds in [1, 3] {
            let out = render(&plate, ds, None, Rev::LocalContrastV3);
            assert_eq!(out, render(&plate, ds, None, Rev::LocalContrastV4));
            assert_eq!(out, render(&plate, ds, None, Rev::LocalContrastV5));
            assert_eq!(out, render(&plate, ds, None, Rev::LocalContrastV6));
            assert_eq!(out, render(&plate, ds, None, Rev::LocalContrastV7));
            // Saved V2 recipes keep the original two-donor transition.
            let old = render(&plate, ds, None, Rev::LocalContrastV2);
            assert!(green(&old, ds, 186).abs_diff(green(&old, ds, 312)) >= 20);
            // V8 adjusts the gain at conflicting edges but uses the same donors.
            for image in [out, render(&plate, ds, None, Rev::LocalContrastV8)] {
                let value = |n: usize| green(&image, ds, 126 * n + 60);
                assert!(value(1).abs_diff(value(2)) <= 4);
                assert!(value(0) > value(8) + 16);
                assert!((1..=8).all(|n| value(n - 1).abs_diff(value(n)) <= 10));
            }
        }
    }
}

#[test]
fn tiny_ratio_differences_near_the_hue_limit_cannot_create_a_cast() {
    // For B=.79 the residual tolerance is .0782. Quantization and noise
    // take individual donors to both sides of that acceptance boundary.
    for ds in [1, 3] {
        let mut samples = Vec::new();
        for residual in [0.0776, 0.0782, 0.0788] {
            let plate = raw(WB, 15360, |x, y| {
                if (12..60).contains(&y) {
                    cloud(x, y)
                } else {
                    [0.4375, 0.505, (0.79 + residual) * 0.5]
                }
            });
            let out = render(&plate, ds, None, Rev::LocalContrastV3);
            samples.extend((120 / ds..1010 / ds).map(|i| green(&out, ds, i * ds)));
        }
        assert!(samples.iter().max().unwrap() - samples.iter().min().unwrap() <= 2);
    }
}

#[test]
fn real_color_fades_with_distance_and_uses_support_outside_the_crop() {
    for donor_green in [0.505, 0.65] {
        let plate = raw(WB, 15360, |x, y| {
            if x >= 576 {
                [0.4375, donor_green, 0.395]
            } else {
                cloud(x, y)
            }
        });
        for ds in [1, 3] {
            let out = render(&plate, ds, None, Rev::LocalContrastV3);
            let value = |x| green(&out, ds, x);
            assert!(value(570) + 15 < value(510));
            assert!((456 / ds..568 / ds).all(|x| value(x * ds).abs_diff(value((x - 1) * ds)) <= 6));
            if donor_green == 0.65 {
                let old = render(&plate, ds, None, Rev::LocalContrast);
                assert_eq!(value(570), green(&old, ds, 570));
            }
            // End the crop immediately before the entire donor area.
            let crop = render(&plate, ds, Some((519, 27, 57, 24)), Rev::LocalContrastV3);
            let width = crop.width * 4;
            for row in 0..crop.height {
                let k = ((27 / ds + row) * out.width + 519 / ds) * 4;
                assert_eq!(
                    &crop.rgba[row * width..(row + 1) * width],
                    &out.rgba[k..k + width]
                );
            }
        }
    }
}
