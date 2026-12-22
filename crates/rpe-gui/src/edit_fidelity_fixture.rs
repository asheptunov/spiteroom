//! The standard-suite photo and edits for #528, and how a surface's pixels are
//! compared with a full render. Tolerances: `documentation/edit-fidelity.md`.

use std::path::{Path, PathBuf};

use rpe_core::{
    Crop, DevelopSettings, Mask, MaskGeometry, Orientation, RenderParams, RenderedImage, Renderer,
};

pub(crate) const WIDTH: u32 = 768;
pub(crate) const HEIGHT: u32 = 512;
/// Allowed per-channel difference of a landmark mean, out of 255.
pub(crate) const REDUCED: f32 = 16.;
pub(crate) const FULL: f32 = 8.;

/// Gray, with a red, a green and a blue block of different sizes placed so that
/// no rotation or mirroring of the frame looks like another.
pub(crate) fn photo(dir: &Path) -> PathBuf {
    enlarged_photo(dir, 1)
}

/// The same picture at `scale` times the size, for Develop's 1:1 window, which
/// only photos larger than the interaction proxy have.
pub(crate) fn enlarged_photo(dir: &Path, scale: u32) -> PathBuf {
    let (width, height) = (WIDTH * scale, HEIGHT * scale);
    let mut samples = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let inside =
                |x0, x1, y0, y1| (x0..x1).contains(&(x / scale)) && (y0..y1).contains(&(y / scale));
            let rgb: [u16; 3] = if inside(96, 320, 64, 224) {
                [20000, 4000, 4000]
            } else if inside(480, 704, 64, 352) {
                [4000, 20000, 4000]
            } else if inside(160, 480, 320, 448) {
                [4000, 4000, 20000]
            } else {
                [9000, 9000, 9000]
            };
            samples.push(rgb[((x % 2) + (y % 2)) as usize]);
        }
    }
    let path = dir.join("landmarks.dng");
    let bytes = rpe_core::test_support::mosaic_dng(width, height, &samples);
    std::fs::write(&path, bytes).unwrap();
    path
}

/// Off-center crop, rotation, a strong color edit and a local mask.
pub(crate) fn first_version() -> DevelopSettings {
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0., 0.],
        max: [0.55, 0.45],
        feather: 0.,
    });
    mask.adjustments.exposure = -1.5;
    let mut settings = DevelopSettings {
        crop: Some(Crop {
            x: 0.05,
            y: 0.1,
            width: 0.75,
            height: 0.75,
            angle: 0.,
        }),
        orientation: Some(Orientation::Rotate90),
        exposure: 0.8,
        saturation: 60.,
        masks: vec![mask],
        ..Default::default()
    };
    settings.upgrade_process();
    settings
}

/// The second version differs in geometry and color, so neither version's image
/// can pass for the other's.
pub(crate) fn second_version() -> DevelopSettings {
    let mut settings = first_version();
    settings.orientation = Some(Orientation::Rotate180);
    settings.exposure = -0.3;
    settings.saturation = -100.;
    settings
}

/// The full-size render every surface is compared with.
pub(crate) fn reference(path: &Path, settings: &DevelopSettings) -> RenderedImage {
    let raw = rpe_core::decode(path).unwrap();
    rpe_catalog::dcp::renderer_for(None, &raw, path, settings)
        .unwrap()
        .render(&raw, settings, &RenderParams::full())
        .unwrap()
        .image
}

/// Box-reduce RGBA pixels to `to` (never enlarging).
fn reduce(image: &RenderedImage, to: (usize, usize)) -> Vec<[f32; 3]> {
    let span = |i: usize, from: usize, to: usize| i * from / to..((i + 1) * from / to).max(1);
    let mut out = Vec::with_capacity(to.0 * to.1);
    for y in 0..to.1 {
        for x in 0..to.0 {
            let (mut sum, mut n) = ([0.; 3], 0.);
            for sy in span(y, image.height, to.1) {
                for sx in span(x, image.width, to.0) {
                    let p = &image.rgba[(sy * image.width + sx) * 4..][..3];
                    (0..3).for_each(|c| sum[c] += f32::from(p[c]));
                    n += 1.;
                }
            }
            out.push(sum.map(|s| s / n));
        }
    }
    out
}

/// The largest channel difference between landmark means, comparing only the
/// cells of an 8x8 grid that are flat in the reference (away from edges).
pub(crate) fn landmark_error(size: (usize, usize), rgb: &[[f32; 3]], full: &RenderedImage) -> f32 {
    let expected = reduce(full, size);
    let (mut worst, mut flat) = (0_f32, 0);
    for cell in 0..64 {
        // The middle half of the cell, so resampling at its border is ignored.
        let range = |i: usize, len: usize| (i * 4 + 1) * len / 32..(i * 4 + 3) * len / 32;
        let pixels: Vec<usize> = range(cell / 8, size.1)
            .flat_map(|y| range(cell % 8, size.0).map(move |x| y * size.0 + x))
            .collect();
        let mean = |from: &[[f32; 3]], c: usize| {
            pixels.iter().map(|&i| from[i][c]).sum::<f32>() / pixels.len() as f32
        };
        let uniform = (0..3).all(|c| {
            let m = mean(&expected, c);
            pixels.iter().all(|&i| (expected[i][c] - m).abs() < 12.)
        });
        if !uniform {
            continue;
        }
        flat += 1;
        for c in 0..3 {
            worst = worst.max((mean(rgb, c) - mean(&expected, c)).abs());
        }
    }
    assert!(flat >= 20, "only {flat} flat landmark cells");
    worst
}

pub(crate) fn rgb(rgba: &[u8]) -> Vec<[f32; 3]> {
    rgba.chunks_exact(4)
        .map(|p| [p[0], p[1], p[2]].map(f32::from))
        .collect()
}

/// Exact dimensions, then landmarks and colors within `tolerance`.
#[track_caller]
pub(crate) fn assert_shows(
    size: (usize, usize),
    rgba: &[u8],
    dims: (usize, usize),
    full: &RenderedImage,
    tolerance: f32,
) {
    assert_eq!(size, dims, "geometry");
    let error = landmark_error(size, &rgb(rgba), full);
    assert!(error <= tolerance, "landmarks differ by {error}");
}
