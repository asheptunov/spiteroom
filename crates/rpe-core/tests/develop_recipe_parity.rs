//! Replay a tablet-generated Develop recipe on the desktop using the same
//! bounded renderer and a perceptual tolerance of 0.1 ΔE.
use rpe_core::{
    develop::controls::Adjustment, raw::decode_editable, render::bounded_preview::BoundedPreview,
    CpuRenderer, DevelopSettings, ParityOptions,
};
use std::path::PathBuf;

#[test]
#[cfg_attr(
    not(all(target_os = "ios", target_abi = "sim")),
    ignore = "requires verified RAW fixture; simulator result can be replayed on desktop"
)]
fn replays_tablet_develop_recipe() {
    let Some(paths) = rpe_core::test_support::fixtures_or_skip(&["DSC00121.ARW"]) else {
        return;
    };
    let raw = decode_editable(&paths[0], 0).unwrap();
    let renderer = CpuRenderer::default();
    let replay = std::env::var_os("RPE_IOS_PARITY_RESULT").map(PathBuf::from);
    let json = if let Some(directory) = &replay {
        std::fs::read_to_string(directory.join("develop.json")).unwrap()
    } else {
        let mut edit = DevelopSettings::default();
        edit.upgrade_process();
        let as_shot = raw.as_shot_wb_label(&edit);
        for (control, value) in [
            (Adjustment::Exposure, 0.75),
            (Adjustment::Contrast, -20.0),
            (Adjustment::Highlights, -25.0),
            (Adjustment::Shadows, 30.0),
            (Adjustment::Whites, 15.0),
            (Adjustment::Blacks, -10.0),
            (Adjustment::Temperature, as_shot.0 + 320.0),
            (Adjustment::Tint, as_shot.1 + 8.0),
            (Adjustment::Vibrance, 20.0),
            (Adjustment::Saturation, -5.0),
            (Adjustment::Dehaze, 7.0),
        ] {
            control.set(&mut edit, value, as_shot);
        }
        edit.to_json().unwrap()
    };
    let settings = DevelopSettings::from_json(&json).unwrap();
    let mut renderer_fit = BoundedPreview::new(2160, 2160 * 1440).unwrap();
    let head = renderer_fit
        .prepare(&renderer, &raw, &settings, None)
        .unwrap();
    let rendered = renderer_fit
        .render(&renderer, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    assert_eq!((rendered.width, rendered.height), (2160, 1440));
    if let Some(directory) = replay {
        let reference = image::open(directory.join("render.png")).unwrap().to_rgb8();
        assert_eq!((reference.width(), reference.height()), (2160, 1440));
        let report = rpe_core::parity_compare(&rendered, &reference, &ParityOptions::default());
        eprintln!("Tablet recipe replay: {report:?}");
        assert!(report.delta_e_mean <= 0.1 && report.luma_rms <= 0.1 && report.chroma_rms <= 0.1);
    } else if cfg!(all(target_os = "ios", target_abi = "sim")) {
        let directory = PathBuf::from(std::env::var_os("HOME").unwrap()).join("Documents");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("develop.json"), json).unwrap();
        image::save_buffer(
            directory.join("render.png"),
            &rendered.rgba,
            rendered.width as u32,
            rendered.height as u32,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}
