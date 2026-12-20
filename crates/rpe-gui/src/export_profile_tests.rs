use super::*;
use crate::ui_screen::load;
use moxcms::ColorProfile;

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
    };
    let cpu = rpe_core::CpuRenderer::default();
    for quality in [68, 98] {
        job.settings.exposure = f32::from(quality) / 100.;
        run_export(&job, ExportFormat::Jpeg { quality }, Some(&profile), |_| {}).unwrap();
        let full = RenderParams::full();
        let expected = cpu
            .render_with_output(
                &decoded,
                &job.settings,
                &full,
                None,
                Some(&|src, dst| profile.convert(src, dst)),
            )
            .unwrap();
        let actual = std::fs::read(&job.dest).unwrap();
        assert_eq!(
            actual,
            export::encode_profiled_jpeg(&expected.image, quality, bytes.clone()).unwrap()
        );
        let plain = cpu.render(&decoded, &job.settings, &full).unwrap();
        assert_ne!(
            actual,
            export::encode_profiled_jpeg(&plain.image, quality, bytes.clone()).unwrap()
        );
    }
}
