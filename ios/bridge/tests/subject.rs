use rpe_core::{Crop, DevelopSettings, Mask, MaskGeometry, RasterSource, RenderedImage};
use spiteroom_ios_bridge::subject::{select, Foreground, SelectionError, Target};
use std::sync::atomic::{AtomicBool, Ordering};

struct Model(Vec<f32>);
impl Foreground for Model {
    fn coverage(&self, _: &RenderedImage, _: &AtomicBool) -> Result<Vec<f32>, SelectionError> {
        Ok(self.0.clone())
    }
}

fn image() -> RenderedImage {
    RenderedImage {
        width: 3,
        height: 2,
        rgba: vec![255; 24],
    }
}

#[test]
fn subject_and_background_round_trip_with_exact_inverse_and_anchor() {
    let mut settings = DevelopSettings::default();
    settings.crop = Some(Crop {
        x: 0.1,
        y: 0.2,
        width: 0.7,
        height: 0.6,
        angle: 4.0,
    });
    let model = Model(vec![0.0, 0.25, 1.0, 0.1, 0.5, 0.9]);
    let cancel = AtomicBool::new(false);
    for (target, source, expected) in [
        (
            Target::Subject,
            RasterSource::Subject,
            vec![0, 64, 255, 26, 128, 230],
        ),
        (
            Target::Background,
            RasterSource::Background,
            vec![255, 191, 0, 229, 127, 25],
        ),
    ] {
        let component = select(&model, &image(), &settings, 3, target, &cancel).unwrap();
        assert_eq!(component.anchor, settings.crop);
        assert!(!component.invert);
        assert_eq!(
            component.geometry,
            MaskGeometry::Raster {
                width: 3,
                height: 2,
                data: expected,
                source: Some(source),
                frame: Some(3),
            }
        );
        let mut mask = Mask::from_geometry(component.geometry.clone());
        mask.components[0] = component;
        settings.masks.push(mask);
    }
    let restored = DevelopSettings::from_json(&settings.to_json().unwrap()).unwrap();
    assert_eq!(restored.masks, settings.masks);
}

#[test]
fn no_subject_and_invalid_output_do_not_create_a_mask() {
    for (coverage, expected) in [
        (vec![0.0; 6], SelectionError::NoSubject),
        (vec![1.0; 5], SelectionError::InvalidCoverage),
        (vec![f32::NAN; 6], SelectionError::InvalidCoverage),
    ] {
        assert_eq!(
            select(
                &Model(coverage),
                &image(),
                &DevelopSettings::default(),
                0,
                Target::Background,
                &AtomicBool::new(false)
            ),
            Err(expected)
        );
    }
}

#[test]
fn cancellation_before_and_during_inference_discards_output() {
    struct Cancels<'a>(&'a AtomicBool);
    impl Foreground for Cancels<'_> {
        fn coverage(&self, _: &RenderedImage, _: &AtomicBool) -> Result<Vec<f32>, SelectionError> {
            self.0.store(true, Ordering::Relaxed);
            Ok(vec![1.0; 6])
        }
    }
    let flag = AtomicBool::new(false);
    let settings = DevelopSettings::default();
    assert_eq!(
        select(
            &Cancels(&flag),
            &image(),
            &settings,
            0,
            Target::Subject,
            &flag
        ),
        Err(SelectionError::Cancelled)
    );
    assert_eq!(
        select(
            &Model(vec![1.0; 6]),
            &image(),
            &settings,
            0,
            Target::Subject,
            &flag
        ),
        Err(SelectionError::Cancelled)
    );
}

#[test]
#[ignore = "requires samples/DSC00121.ARW from scripts/fetch-sample.sh"]
fn final_frame_selection_uses_shared_orientation_crop_and_rendering() {
    use rpe_core::{raw::decode_editable, CpuRenderer, Orientation, RenderParams, Renderer};
    use spiteroom_ios_bridge::subject::render_input;

    let path =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/DSC00121.ARW");
    let mut raw = decode_editable(&path, 0).unwrap();
    raw.metadata.orientation = Orientation::Rotate90;
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.crop = Some(Crop {
        x: 0.15,
        y: 0.05,
        width: 0.5,
        height: 0.7,
        angle: 7.0,
    });
    let renderer = CpuRenderer::default();
    let cancel = AtomicBool::new(false);
    let params = RenderParams::for_max_dim(&raw, 1024);
    let input = render_input(&renderer, &raw, &settings, &cancel).unwrap();
    let reference = renderer.render(&raw, &settings, &params).unwrap().image;
    assert_eq!(input, reference);
    assert!(input.height > input.width);

    // A fake foreground occupies only the upper-left quarter of the final
    // raster. Verify this reaches the shared render and remains after reload.
    let coverage = (0..input.height)
        .flat_map(|y| {
            (0..input.width).map(move |x| {
                if x < input.width / 2 && y < input.height / 2 {
                    1.0
                } else {
                    0.0
                }
            })
        })
        .collect();
    let component = select(
        &Model(coverage),
        &input,
        &settings,
        0,
        Target::Subject,
        &cancel,
    )
    .unwrap();
    let mut mask = Mask::from_geometry(component.geometry.clone());
    mask.components[0] = component;
    mask.adjustments.exposure = 1.0;
    settings.masks.push(mask);
    let adjusted = renderer.render(&raw, &settings, &params).unwrap().image;
    let restored = DevelopSettings::from_json(&settings.to_json().unwrap()).unwrap();
    assert_eq!(
        adjusted,
        renderer.render(&raw, &restored, &params).unwrap().image
    );
    let quarter = ((adjusted.height / 4) * adjusted.width + adjusted.width / 4) * 4;
    let opposite = ((adjusted.height * 3 / 4) * adjusted.width + adjusted.width * 3 / 4) * 4;
    assert_ne!(
        &adjusted.rgba[quarter..quarter + 3],
        &input.rgba[quarter..quarter + 3]
    );
    assert_eq!(
        &adjusted.rgba[opposite..opposite + 3],
        &input.rgba[opposite..opposite + 3]
    );
}
