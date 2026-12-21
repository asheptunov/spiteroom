use super::*;

fn coverage(w: usize, h: usize, opacity: f32) -> RenderedMaskCoverage {
    RenderedMaskCoverage {
        width: w,
        height: h,
        coverage: vec![opacity; w * h],
    }
}

#[test]
fn mask_overlay_follows_the_painted_patch_and_a_pan_preserves_base_coverage() {
    for gallery in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("masked.dng");
        std::fs::write(&path, rpe_core::test_support::dcp_pair().0).unwrap();
        let (mut app, id) = crate::smoke_helpers::app_with_asset_path(&path);
        let version = app.develop.working_version.unwrap();
        app.enter_mask_mode();
        app.add_geometry_mask(rpe_core::MaskGeometry::Linear {
            start: [0.2, 0.],
            end: [0.8, 0.],
        });
        app.mask_edit_mut().unwrap().show_overlay = true;
        let undo = app.develop.history.undo.len();
        let (preview, rx, tx) = headless();
        *app.preview_state.preview_mut() = preview;
        let mut h = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut crate::RpeApp| {
                crate::v2::enable(ui.ctx(), gallery);
                app.photo_surface(ui, &ui.ctx().clone(), id, gallery);
            },
            app,
        );
        h.set_size(vec2(800., 600.));
        h.step();
        let base = rx.try_iter().last().unwrap();
        assert_eq!(base.mask_overlay, Some(0));
        let img = solid(800, 600, 25);
        let hist = img.histogram(HISTOGRAM_BINS);
        deliver(
            &tx,
            base.generation,
            Frame::Whole(
                (
                    img,
                    hist.clone(),
                    8,
                    Some((0, coverage(800, 600, 1.))),
                    None,
                ),
                (6400, 4800),
            ),
            true,
        );
        h.step();
        h.state_mut().preview_state.zoom_mut().toggle(None);
        h.step();
        let req = rx.try_iter().last().unwrap();
        let window = req.window.expect("native mask zoom");
        assert_eq!(req.reuse_base, Some(base.generation));
        let patch = |(x, y, w, h)| {
            Frame::Patch(
                solid(w, h, 145),
                (x, y, w, h),
                None,
                Some((0, coverage(w, h, 0.))),
            )
        };
        deliver(&tx, req.generation, patch(window), true);
        h.step();
        let p = h.state().preview_state.preview();
        let tile = p.native.patch.as_ref().unwrap();
        let overlay = tile.coverage.as_ref().unwrap();
        let find = |tex| {
            h.output()
                .shapes
                .iter()
                .find(|s| s.shape.texture_id() == tex)
        };
        let bounds = |tex| {
            find(tex)
                .expect("native layer painted")
                .shape
                .visual_bounding_rect()
        };
        assert_eq!(bounds(tile.texture.id()), bounds(overlay.1.id()));
        let base_layer = &h.state().mask_edit().unwrap().overlay.as_ref().unwrap().tex;
        assert!(
            find(base_layer.id()).is_none(),
            "no proxy tint below a fully covering patch"
        );
        assert_eq!(p.histogram(id, version, &path), Some(&hist));
        h.state_mut().preview_state.zoom_mut().pan(vec2(450., 0.));
        h.step();
        let pan = rx.try_iter().last().unwrap();
        assert_ne!(pan.window, Some(window));
        assert_eq!(pan.reuse_base, Some(base.generation));
        let p = h.state().preview_state.preview();
        assert!(p.mask_coverage_for(id, version, &path, 0).is_some());
        let tex = h
            .state()
            .mask_edit()
            .unwrap()
            .overlay
            .as_ref()
            .unwrap()
            .tex
            .id();
        assert!(
            h.output()
                .shapes
                .iter()
                .any(|s| s.shape.texture_id() == tex),
            "base tint fills newly exposed area"
        );
        let tile = p.native.patch.as_ref().unwrap();
        let native_id = tile.coverage.as_ref().unwrap().1.id();
        let painted = h
            .output()
            .shapes
            .iter()
            .find(|s| s.shape.texture_id() == native_id)
            .unwrap();
        let egui::Shape::Rect(inner) = &painted.shape else {
            panic!("expected native tint")
        };
        for shape in h
            .output()
            .shapes
            .iter()
            .filter(|s| s.shape.texture_id() == tex)
        {
            assert!(!inner.rect.intersect(shape.clip_rect).is_positive());
        }
        deliver(&tx, pan.generation, patch(pan.window.unwrap()), true);
        h.step();
        assert_eq!(h.state().develop.history.undo.len(), undo);
        let p = h.state().preview_state.preview();
        assert_eq!(p.native.patch.as_ref().unwrap().window, pan.window.unwrap());
        assert!(p.mask_coverage_for(id, version, &path, 0).is_some());

        h.state_mut().mask_edit_mut().unwrap().show_overlay = false;
        h.step();
        let hidden = rx.try_iter().last().unwrap();
        assert!(hidden.window.is_some());
        assert!(hidden.mask_overlay.is_none() && hidden.reuse_base.is_none());
        deliver(&tx, pan.generation, patch(pan.window.unwrap()), true);
        h.step();
        let p = h.state().preview_state.preview();
        assert!(p.native.patch.is_none());
        assert!(p.mask_coverage_for(id, version, &path, 0).is_none());
    }
}

#[test]
fn worker_returns_managed_mask_patch_at_export_coordinates() {
    let mut cached = caches(1101, true);
    let renderer = CpuRenderer::default();
    let mut req = request(DevelopSettings::default());
    req.settings.upgrade_process();
    req.settings.luma_nr = 80.;
    let mut m = rpe_core::Mask::from_geometry(rpe_core::MaskGeometry::Linear {
        start: [0.2, 0.],
        end: [0.75, 0.],
    });
    m.adjustments.noise = 25.;
    m.adjustments.blend_noise = true;
    m.components[0].range = Some(rpe_core::RangeMask {
        low: 0.02,
        high: 0.9,
        ..Default::default()
    });
    req.settings.masks.push(m);
    req.mask_overlay = Some(0);
    let profile =
        rpe_icc::Profile::from_bytes(&moxcms::ColorProfile::new_display_p3().encode().unwrap())
            .unwrap();
    req.screen =
        Some(rpe_icc::Transform::display(&profile, rpe_icc::Intent::RelativeColorimetric).unwrap());
    let (full, _, _, coverage, display) = render_pass(&renderer, &mut cached, &req, 1)
        .unwrap()
        .unwrap();
    let window = (401, 4, 128, 24);
    req.window = Some(window);
    let raw = &cached.decoded.as_ref().unwrap().2;
    let mut cache = Cache::default();
    let Frame::Patch(img, _, Some(screen), Some((0, mask))) = cache
        .render(&renderer, raw, &req, target(&req, raw, 1, 3).unwrap())
        .unwrap()
        .unwrap()
    else {
        panic!("expected photo, screen and mask")
    };
    let (_, base) = coverage.unwrap();
    let display = display.unwrap();
    let (x, y, w, h) = window;
    for row in 0..h {
        let pos = (row + y) * full.width + x;
        let i = row * w;
        assert_eq!(img.rgba[4 * i..][..4 * w], full.rgba[4 * pos..][..4 * w]);
        assert_eq!(screen[4 * i..][..4 * w], display[4 * pos..][..4 * w]);
        assert_eq!(mask.coverage[i..][..w], base.coverage[pos..][..w]);
    }
    req.mask_overlay = Some(2);
    assert!(target(&req, raw, 1, 3).is_none());
}
