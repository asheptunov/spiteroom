//! A synthetic matrix profile with a deliberately narrow RGB gamut.
use moxcms::{ColorProfile, ProfileClass, Xyzd};
use std::path::{Path, PathBuf};

pub fn narrow_profile() -> Vec<u8> {
    let mut profile = ColorProfile::new_srgb();
    profile.profile_class = ProfileClass::OutputDevice;
    profile.cicp = None;
    let mix = |a: Xyzd, b: Xyzd| Xyzd {
        x: 0.55 * a.x + 0.45 * b.x,
        y: 0.55 * a.y + 0.45 * b.y,
        z: 0.55 * a.z + 0.45 * b.z,
    };
    (profile.red_colorant, profile.green_colorant) = (
        mix(profile.red_colorant, profile.green_colorant),
        mix(profile.green_colorant, profile.red_colorant),
    );
    profile.encode().unwrap()
}

pub fn write_photo(directory: &Path) -> PathBuf {
    let path = directory.join("proof.dng");
    let (width, height) = (256, 192);
    let pixels: Vec<u16> = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            let red = x % 2 == 0 && y % 2 == 0;
            let green = x % 2 != y % 2;
            if red && x < width / 2 || green && x >= width / 2 {
                40_000
            } else {
                3000 + ((x * 13 + y * 11) % 1000) as u16
            }
        })
        .collect();
    std::fs::write(
        &path,
        rpe_core::test_support::mosaic_dng(width, height, &pixels),
    )
    .unwrap();
    path
}
