//! Embedded previews must come out in the photo's EXIF orientation, matching
//! the render pipeline — issue #80: portrait shots showed sideways in the
//! import/library thumbnails and in the develop-preview flash, because the
//! camera stores the embedded JPEG unrotated and `image`'s loader ignores the
//! EXIF Orientation tag.
//!
//! No public CC0 RAW sample is a portrait/rotated shot, so we *construct* one:
//! copy a real TIFF-based RAW fixture (Canon CR2) and flip its IFD0 Orientation
//! tag to 6 (Rotate90), then assert `embedded_preview` swaps the preview's
//! aspect relative to the unrotated original. This drives the real decode
//! through `rawler` with a known, injected orientation — proving the metadata
//! read and the reorient are wired together, not just the isolated math (that's
//! unit-tested in preview.rs / geometry.rs).

use std::fs;

use rpe_core::embedded_preview;
use rpe_core::test_support::fixtures_or_skip;

/// Overwrite IFD0's Orientation tag (0x0112, a SHORT) with `value` in a TIFF
/// container, returning the patched bytes. The value sits inline in the entry's
/// value field, so this is a two-byte poke — no offset rewrites needed. Handles
/// both byte orders. Panics if the fixture has no IFD0 Orientation tag.
fn patch_tiff_orientation(raw: &[u8], value: u16) -> Vec<u8> {
    let mut data = raw.to_vec();
    assert!(data.len() > 8, "not a TIFF-based RAW");
    let le = match &data[0..2] {
        b"II" => true,
        b"MM" => false,
        other => panic!("unexpected TIFF byte order marker: {other:?}"),
    };
    let u16at = |d: &[u8], o: usize| {
        let b = [d[o], d[o + 1]];
        if le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    };
    let u32at = |d: &[u8], o: usize| {
        let b = [d[o], d[o + 1], d[o + 2], d[o + 3]];
        if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };

    let ifd0 = u32at(&data, 4) as usize;
    let count = u16at(&data, ifd0) as usize;
    for i in 0..count {
        let entry = ifd0 + 2 + i * 12;
        if u16at(&data, entry) == 0x0112 {
            // SHORT value lives in the first 2 bytes of the 4-byte value field.
            let bytes = if le {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            };
            data[entry + 8] = bytes[0];
            data[entry + 9] = bytes[1];
            return data;
        }
    }
    panic!("fixture has no IFD0 Orientation tag to patch");
}

#[test]
fn embedded_preview_applies_exif_orientation() {
    let Some(paths) = fixtures_or_skip(&["canon.CR2"]) else {
        return;
    };
    let src = &paths[0];
    let tmp = tempfile::tempdir().unwrap();

    // Baseline: the fixture is a landscape (Orientation::Normal) shot.
    let original = embedded_preview(src)
        .expect("decode ok")
        .expect("fixture has an embedded preview");
    assert!(
        original.width > original.height,
        "sanity: fixture is landscape"
    );

    // Construct a Rotate90 (EXIF 6) copy and re-extract its preview.
    let rotated_path = tmp.path().join("rot90.CR2");
    let patched = patch_tiff_orientation(&fs::read(src).unwrap(), 6);
    fs::write(&rotated_path, &patched).unwrap();
    let rotated = embedded_preview(&rotated_path)
        .expect("decode ok")
        .expect("preview still present after the orientation poke");

    // A 90° turn swaps the aspect and preserves every pixel.
    assert_eq!(rotated.width, original.height, "width becomes old height");
    assert_eq!(rotated.height, original.width, "height becomes old width");
    assert_eq!(
        rotated.rgba.len(),
        original.rgba.len(),
        "same pixel count, just reoriented"
    );
    assert_ne!(rotated.rgba, original.rgba, "pixels actually moved");
}

#[test]
fn gallery_thumbnail_fits_both_axes_and_applies_orientation() {
    let Some(paths) = fixtures_or_skip(&["canon.CR2"]) else {
        return;
    };
    let src = &paths[0];
    let tmp = tempfile::tempdir().unwrap();
    let rotated_path = tmp.path().join("rot90.CR2");
    fs::write(
        &rotated_path,
        patch_tiff_orientation(&fs::read(src).unwrap(), 6),
    )
    .unwrap();
    let max = 128;
    let original = rpe_core::embedded_thumbnail(src, max).unwrap().unwrap();
    let rotated = rpe_core::embedded_thumbnail(&rotated_path, max)
        .unwrap()
        .unwrap();
    assert!(original.width <= max && original.height <= max);
    assert!(original.width > original.height);
    assert_eq!(
        (rotated.width, rotated.height),
        (original.height, original.width)
    );
    assert_eq!(rotated.rgba.len(), original.rgba.len());
    assert_ne!(rotated.rgba, original.rgba);
}
