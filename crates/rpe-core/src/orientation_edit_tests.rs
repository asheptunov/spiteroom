use super::*;
use crate::{
    geometry::apply_orientation_scalar, BrushStroke, CombineOp, Mask, MaskComponent, StrokePoint,
};

fn assert_coverage_preserved(geometry: MaskGeometry) {
    let anchor = Crop {
        x: 0.1,
        y: 0.2,
        width: 0.6,
        height: 0.5,
        angle: 8.0,
    };
    let current = Crop {
        x: 0.15,
        y: 0.2,
        width: 0.5,
        height: 0.6,
        angle: -5.0,
    };
    let mut settings = DevelopSettings {
        crop: Some(current),
        ..Default::default()
    };
    settings.masks.push(Mask {
        components: vec![MaskComponent::anchored(geometry, CombineOp::Add, anchor)],
        ..Mask::from_geometry(MaskGeometry::Brush { strokes: vec![] })
    });
    let before = crate::mask::coverage_in_frame(&settings.masks[0], 40, 36, (80, 60), current);
    for delta in [
        Orientation::Rotate90,
        Orientation::Rotate270,
        Orientation::MirrorHorizontal,
        Orientation::MirrorVertical,
        Orientation::Rotate180,
        Orientation::MirrorHorizontalRotate90,
        Orientation::MirrorHorizontalRotate270,
    ] {
        let mut edited = settings.clone();
        orient_recipe(&mut edited, delta);
        let (expected, w, h) = apply_orientation_scalar(&before, 40, 36, delta);
        let full = if delta.swaps_dimensions() {
            (60, 80)
        } else {
            (80, 60)
        };
        let after =
            crate::mask::coverage_in_frame(&edited.masks[0], w, h, full, edited.crop.unwrap());
        let error = expected
            .iter()
            .zip(&after)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(error < 2e-4, "{delta:?} coverage changed by {error}");
    }
}

#[test]
fn raster_coverage_rotates_with_content() {
    assert_coverage_preserved(MaskGeometry::Raster {
        width: 3,
        height: 2,
        data: vec![0, 32, 64, 128, 200, 255],
        source: None,
        frame: None,
    });
}

#[test]
fn brush_coverage_rotates_with_content() {
    assert_coverage_preserved(MaskGeometry::Brush {
        strokes: vec![BrushStroke {
            points: vec![StrokePoint {
                pos: [0.3, 0.6],
                pressure: 1.0,
            }],
            size: 0.1,
            feather: 0.5,
            flow: 1.0,
            density: 1.0,
            erase: false,
            auto_mask: false,
        }],
    });
}

#[test]
fn analytic_masks_rotate_with_content() {
    assert_coverage_preserved(MaskGeometry::Linear {
        start: [0.1, 0.2],
        end: [0.7, 0.5],
    });
    assert_coverage_preserved(MaskGeometry::Radial {
        center: [0.3, 0.6],
        radius: [0.3, 0.15],
        feather: 0.5,
        angle: 37.0,
    });
    assert_coverage_preserved(MaskGeometry::Rect {
        min: [0.2, 0.3],
        max: [0.6, 0.8],
        feather: 0.5,
    });
}

#[test]
fn user_rotation_composes_on_top_of_mirrored_exif_and_legacy_anchor() {
    let camera = Orientation::MirrorHorizontalRotate270;
    let mut settings = DevelopSettings {
        crop: Some(Crop {
            x: 0.1,
            y: 0.2,
            width: 0.5,
            height: 0.6,
            angle: 8.0,
        }),
        orientation: Some(Orientation::MirrorVertical),
        ..Default::default()
    };
    settings
        .masks
        .push(Mask::from_geometry(MaskGeometry::Raster {
            width: 3,
            height: 2,
            data: vec![0, 1, 2, 3, 4, 5],
            source: None,
            frame: None,
        }));
    let source = (0..12).map(|value| value as f32).collect::<Vec<_>>();
    let (before, w, h) =
        apply_orientation_scalar(&source, 4, 3, camera.then(settings.orientation.unwrap()));
    let delta = Orientation::Rotate90;
    let expected_anchor = remap_crop(settings.crop.unwrap(), delta);
    orient_recipe(&mut settings, delta);
    let (expected, w, h) = apply_orientation_scalar(&before, w, h, delta);
    let (actual, aw, ah) =
        apply_orientation_scalar(&source, 4, 3, camera.then(settings.orientation.unwrap()));
    assert_eq!((actual, aw, ah), (expected, w, h));
    assert_eq!(
        settings.masks[0].components[0].anchor,
        Some(expected_anchor)
    );
    assert_eq!(
        settings.masks[0].components[0].geometry,
        MaskGeometry::Raster {
            width: 2,
            height: 3,
            data: vec![3, 0, 4, 1, 5, 2],
            source: None,
            frame: None
        }
    );
}

#[test]
fn legacy_raster_padding_is_preserved_and_inverse_is_exact() {
    let original = MaskGeometry::Raster {
        width: 3,
        height: 2,
        data: vec![0, 1, 2, 3, 4, 5, 80, 90],
        source: None,
        frame: None,
    };
    let mut settings = DevelopSettings::default();
    settings.masks.push(Mask::from_geometry(original.clone()));
    orient_recipe(&mut settings, Orientation::Rotate90);
    assert_eq!(
        settings.masks[0].components[0].geometry,
        MaskGeometry::Raster {
            width: 2,
            height: 3,
            data: vec![3, 0, 4, 1, 5, 2, 80, 90],
            source: None,
            frame: None
        }
    );
    reset_geometry(&mut settings);
    assert_eq!(settings.orientation, None);
    assert_eq!(settings.masks[0].components[0].geometry, original);
}

#[test]
fn changing_crop_pins_legacy_mask_anchor() {
    let original = Crop {
        x: 0.1,
        y: 0.2,
        width: 0.6,
        height: 0.5,
        angle: 5.0,
    };
    let mut settings = DevelopSettings {
        crop: Some(original),
        ..Default::default()
    };
    settings
        .masks
        .push(Mask::from_geometry(MaskGeometry::Linear {
            start: [0.1, 0.1],
            end: [0.5, 0.5],
        }));
    set_recipe_crop(&mut settings, Some(original));
    assert_eq!(settings.masks[0].components[0].anchor, None);
    reset_geometry(&mut settings);
    assert_eq!(settings.crop, None);
    assert_eq!(settings.masks[0].components[0].anchor, Some(original));
}
