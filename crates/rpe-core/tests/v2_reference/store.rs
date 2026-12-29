//! The stored form of a reference: an exact hash of every output pixel and a
//! lossless sample of them, which measures how large a difference is.

use std::path::Path;

use image::RgbImage;
use rpe_core::RenderedImage;
use serde::{Deserialize, Serialize};

/// Every `STEP`th pixel is stored. Three visits all Bayer phases.
const STEP: usize = 3;

#[derive(Serialize, Deserialize)]
pub struct Manifest {
    /// The release that rendered these references.
    pub release: String,
    pub scenes: std::collections::BTreeMap<String, String>,
    pub cases: Vec<Stored>,
}

#[derive(Serialize, Deserialize)]
pub struct Stored {
    pub name: String,
    pub scene: String,
    pub view: String,
    pub width: usize,
    pub height: usize,
    pub hash: String,
    /// Exact hashes of the same code on other systems, whose `powf` rounds the
    /// last bit differently. See `docs/V2_VERSIONS.md`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_systems: Vec<String>,
    /// Exactly what the release saved for this edit.
    pub settings: String,
}

impl Stored {
    pub fn matches(&self, hash: &str) -> bool {
        self.hash == hash || self.other_systems.iter().any(|other| other == hash)
    }
}

/// 64-bit FNV-1a.
pub fn hash(bytes: impl IntoIterator<Item = u8>) -> String {
    let value = bytes.into_iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{value:016x}")
}

pub fn sample(image: &RenderedImage) -> RgbImage {
    let size = |n: usize| (n - 1) / STEP + 1;
    RgbImage::from_fn(
        size(image.width) as u32,
        size(image.height) as u32,
        |x, y| {
            let i = (y as usize * STEP * image.width + x as usize * STEP) * 4;
            image::Rgb([image.rgba[i], image.rgba[i + 1], image.rgba[i + 2]])
        },
    )
}

/// How the sampled pixels differ, in 8-bit levels and CIE76 delta E.
pub fn difference(reference: &Path, image: &RenderedImage) -> String {
    let expected = match image::open(reference) {
        Ok(expected) => expected.into_rgb8(),
        Err(error) => return format!("cannot read {}: {error}", reference.display()),
    };
    let actual = sample(image);
    if expected.dimensions() != actual.dimensions() {
        return "the sampled size changed".into();
    }
    let (mut sum, mut max, mut changed) = (0_u64, 0_u8, 0_u64);
    let (mut de_sum, mut de_max) = (0.0_f64, 0.0_f64);
    for (a, b) in expected.pixels().zip(actual.pixels()) {
        let step = std::array::from_fn::<u8, 3, _>(|c| a.0[c].abs_diff(b.0[c]));
        sum += step.iter().map(|&v| u64::from(v)).sum::<u64>();
        max = max.max(step.into_iter().max().unwrap_or(0));
        changed += u64::from(step != [0; 3]);
        let (a, b) = (
            rpe_core::color::srgb8_to_lab(a.0),
            rpe_core::color::srgb8_to_lab(b.0),
        );
        let de = (0..3)
            .map(|c| f64::from(a[c] - b[c]).powi(2))
            .sum::<f64>()
            .sqrt();
        de_sum += de;
        de_max = de_max.max(de);
    }
    let pixels = f64::from(expected.width() * expected.height());
    format!(
        "mean {:.3} max {max} levels, delta E mean {:.3} max {de_max:.2}, {:.1}% of pixels",
        sum as f64 / (3.0 * pixels),
        de_sum / pixels,
        100.0 * changed as f64 / pixels,
    )
}
