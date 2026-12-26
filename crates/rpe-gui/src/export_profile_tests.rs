use super::*;

use crate::ui_screen::load;
use moxcms::ColorProfile;
use rpe_core::decode;

#[test]
fn jpeg_matches_float_conversion_and_embeds_exact_profile_for_the_whole_batch() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("sample.dng");
    let path = dir.path().join("local.icc");
    let (raw, _) = rpe_core::test_support::dcp_pair();
    std::fs::write(&src, raw).unwrap();
    let bytes = ColorProfile::new_display_p3().encode().unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let profile = Output::prepare(load(path.clone()).unwrap(), true).unwrap();
    std::fs::remove_file(path).unwrap();
    let decoded = decode(&src).unwrap();
    let mut job = ExportJob {
        catalog: None,
        src,
        settings: Default::default(),
        dest: dir.path().join("test.jpg"),
        replace: true,
        ..Default::default()
    };
    let cpu = rpe_core::CpuRenderer::default();
    job.settings.upgrade_process();
    job.settings.edge_demosaic = true;
    for quality in [68, 98] {
        job.settings.ai_denoise.enabled = quality == 98;
        job.settings.ai_denoise.amount = 60.;
        let plate = job.settings.ai_denoise.enabled.then(|| {
            AiPlate::new(
                decoded.width,
                decoded.height,
                vec![[14000, 30000, 9000]; decoded.width * decoded.height],
            )
            .unwrap()
        });
        job.settings.exposure = f32::from(quality) / 100.;
        run_export(
            &job,
            ExportFormat::Jpeg { quality },
            Some(&profile),
            |_| {},
            |_, _, _| Ok(plate.clone().unwrap()),
        )
        .unwrap();
        let full = RenderParams::full();
        let expected = cpu
            .render_with_output(
                &decoded,
                &job.settings,
                &full,
                plate.clone(),
                Some(&|src, dst| profile.convert(src, dst)),
            )
            .unwrap();
        let actual = std::fs::read(&job.dest).unwrap();
        assert_eq!(
            actual,
            export::encode_profiled_jpeg(&expected.image, quality, bytes.clone()).unwrap()
        );
        let plain = cpu
            .render_with_ai_plate(&decoded, &job.settings, &full, plate)
            .unwrap();
        assert_ne!(
            actual,
            export::encode_profiled_jpeg(&plain.image, quality, bytes.clone()).unwrap()
        );
    }
}
