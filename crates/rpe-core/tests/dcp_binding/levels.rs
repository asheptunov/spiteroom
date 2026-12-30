use super::{edit, raw, renderer_with_curve, RenderParams, Renderer};
use rpe_core::V2Minor;

#[test]
fn scene_levels_replace_the_positive_display_controls_only_with_v2_2_camera_tone() {
    let raw = raw();
    for embedded in [false, true] {
        let mut cpu = renderer_with_curve(&raw, embedded.then(|| vec![[0., 0.], [1., 1.]]));
        // Disable just the legacy levels. This isolates which stage moves the pixels.
        cpu.calibration.whites_range = [0.; 2];
        cpu.calibration.blacks_range = [0.; 2];
        for minor in [V2Minor::V2_0, V2Minor::V2_1, V2Minor::V2_2] {
            for camera_tone in [false, true] {
                let render = |whites, blacks| {
                    let mut s = edit();
                    s.v2_minor = minor;
                    s.dcp_camera_tone = camera_tone;
                    s.sharpen.amount = 0.;
                    s.color_nr = 0.;
                    s.whites = whites;
                    s.blacks = blacks;
                    cpu.render(&raw, &s, &RenderParams::full())
                        .unwrap()
                        .image
                        .rgba[0]
                };
                let base = render(0., 0.);
                let active = minor == V2Minor::V2_2 && camera_tone && !embedded;
                for (w, b) in [(50., 0.), (0., 50.), (50., 50.)] {
                    let value = render(w, b);
                    if active {
                        assert!(value > base);
                    } else {
                        assert_eq!(value, base);
                    }
                }
                assert_eq!(render(-50., -50.), base);
            }
        }
    }
}
