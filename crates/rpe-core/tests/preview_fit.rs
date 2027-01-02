use rpe_core::{
    render::bounded_preview::BoundedPreview, test_support::fixtures_or_skip, CpuRenderer,
    DevelopSettings, Renderer,
};

#[test]
fn bounded_fit_matches_the_regular_preview_on_bayer_and_xtrans() {
    let Some(paths) = fixtures_or_skip(&["canon.CR2", "fuji_xt1.RAF"]) else {
        return;
    };
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.exposure = 0.5;
    settings.highlights = -45.;
    let renderer = CpuRenderer::default();
    let mut preview = BoundedPreview::new(1080, 1080 * 720).unwrap();
    for path in paths {
        let raw = rpe_core::decode(&path).unwrap();
        let params = preview.params(&raw);
        let expected = renderer.render(&raw, &settings, &params).unwrap().image;
        let head = preview.prepare(&renderer, &raw, &settings, None).unwrap();
        let actual = preview
            .render(&renderer, &head, &raw, &settings, None)
            .unwrap()
            .unwrap();
        assert_eq!(expected, actual, "{}", path.display());
    }
}
