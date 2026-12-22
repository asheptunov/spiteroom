use super::*;
use crate::{smoke_helpers::app_with_photos, RpeApp};
use egui_kittest::{kittest::Queryable, Harness};
use moxcms::{ColorProfile, ProfileClass};
use std::time::{Duration, Instant};

fn harness(path: Option<PathBuf>, gallery: bool) -> Harness<'static, RpeApp> {
    let (app, _) = app_with_photos(1);
    let mut h = Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            controls(&mut app.preview_state, ui, || path.clone());
            poll(&mut app.preview_state, ui.ctx());
            app.record_history(ui.ctx());
        },
        app,
    );
    v2::enable(&h.ctx, gallery);
    h.set_size(egui::vec2(320., 710.));
    h.run();
    h.get_by_label("Display and soft proof").click();
    h.run();
    h
}

fn settle(h: &mut Harness<'_, RpeApp>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    h.step();
    while h.state().preview_state.screen.pending.is_some() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    h.run();
}

#[test]
fn keyboard_display_and_proof_are_screen_only_in_both_workspaces() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("test.icc");
    std::fs::write(&file, ColorProfile::new_display_p3().encode().unwrap()).unwrap();
    for gallery in [false, true] {
        let mut h = harness(Some(file.clone()), gallery);
        let recipe = h.state().develop.working().to_json().unwrap();
        let history = h.state().develop.develop_history.len();
        let display = h.get_by_label("Display").rect();
        let srgb = h.get_by_label("sRGB (default)").rect();
        assert!(display.right() < srgb.left() && display.y_range().contains(srgb.center().y));
        let proof = h.get_by_label("Soft proof").rect();
        let choose = h.get_by_label("Choose profile…").rect();
        assert!(proof.right() < choose.left() && choose.y_range().contains(proof.center().y));
        assert!(h.query_by_label("Proof intent").is_none());
        h.get_by_label("Manual display conversion").click();
        h.run();
        h.get_by_label("Choose display…").focus();
        h.run();
        h.key_press(egui::Key::Enter);
        settle(&mut h);
        assert!(h.state().preview_state.screen.current.display.is_some());
        h.get_by_label("Choose profile…").click();
        settle(&mut h);
        assert!(h.state().preview_state.screen.current.proof_enabled);
        h.get_by_label("Show soft proof").click();
        settle(&mut h);
        assert!(!h.state().preview_state.screen.current.proof_enabled);
        assert!(h.state().preview_state.screen.active());
        h.get_by_label("Use sRGB").click();
        settle(&mut h);
        assert!(!h.state().preview_state.screen.active());
        h.get_by_label("Show soft proof").click();
        settle(&mut h);
        assert!(h.state().preview_state.screen.active());
        h.get_by_label("Clear proof").click();
        settle(&mut h);
        assert!(!h.state().preview_state.screen.active());
        assert_eq!(h.state().develop.working().to_json().unwrap(), recipe);
        assert_eq!(h.state().develop.develop_history.len(), history);
    }
}

#[test]
fn preselecting_the_proof_intent_keeps_the_idle_preview() {
    let mut screen = Screen::default();
    screen.request(&Context::default(), Change::Perceptual(true));
    assert!(screen.current.perceptual);
    assert!(screen.pending.is_none());
    assert!(!screen.active());
}

#[test]
fn profile_help_and_picker_work_at_two_scales_with_keyboard_and_pointer() {
    for (scale, visuals) in [(0.85, egui::Visuals::dark()), (1.3, egui::Visuals::light())] {
        let mut h = harness(None, true);
        h.ctx.set_visuals(visuals);
        h.ctx.set_zoom_factor(scale);
        h.set_size(egui::vec2(350., 900.));
        h.run();
        h.get_by_label("Manual display conversion").focus();
        h.run();
        h.key_press(egui::Key::Space);
        h.run();
        h.get_by_label("Choose display…").click();
        h.run();
        h.get_by_label("sRGB (default)");
        h.get_by_label("Choose profile…");
        assert!(!h.state().preview_state.screen.active());
    }
}

#[test]
fn cancelled_or_invalid_selection_preserves_the_last_good_profile() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("valid.icc");
    std::fs::write(&path, ColorProfile::new_display_p3().encode().unwrap()).unwrap();
    let mut h = harness(None, false);
    h.get_by_label("Choose profile…").click();
    h.run();
    assert!(!h.state().preview_state.screen.active());
    let ctx = h.ctx.clone();
    h.state_mut()
        .preview_state
        .screen
        .request(&ctx, Change::Proof(path.clone()));
    settle(&mut h);
    let proof = h
        .state()
        .preview_state
        .screen
        .current
        .proof
        .clone()
        .unwrap();
    std::fs::write(&path, b"bad").unwrap();
    h.state_mut()
        .preview_state
        .screen
        .request(&ctx, Change::Proof(path));
    settle(&mut h);
    h.get_by_label("Couldn’t use this file. Choose a valid RGB ICC or ICM profile.");
    assert!(Arc::ptr_eq(
        &proof,
        h.state()
            .preview_state
            .screen
            .current
            .proof
            .as_ref()
            .unwrap()
    ));
    let (tx, rx) = mpsc::channel();
    h.state_mut().preview_state.screen.pending = Some(rx);
    h.step();
    h.get_by_label("Cancel").click();
    h.step();
    h.run();
    assert!(tx
        .send(Ok(Prepared::Ready(Conversion::Replace(
            Choice::default(),
            None
        ))))
        .is_err());
    assert!(h.state().preview_state.screen.active());
}

#[test]
fn proof_to_display_is_one_transform_and_output_profiles_cannot_drive_the_screen() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("screen.icm");
    std::fs::write(&file, ColorProfile::new_display_p3().encode().unwrap()).unwrap();
    let Prepared::Ready(Conversion::Replace(choice, display)) = Choice::default()
        .prepare(Change::Display(file.clone()))
        .unwrap()
    else {
        panic!("expected display conversion")
    };
    let mut printer = ColorProfile::new_srgb();
    printer.cicp = None;
    printer.profile_class = ProfileClass::OutputDevice;
    std::fs::write(&file, printer.encode().unwrap()).unwrap();
    assert!(Choice::default()
        .prepare(Change::Display(file.clone()))
        .is_err());
    let Prepared::Ready(Conversion::Replace(choice, _)) =
        choice.prepare(Change::Proof(file)).unwrap()
    else {
        panic!("expected proof conversion")
    };
    let Prepared::Ready(Conversion::Replace(choice, combined)) =
        choice.prepare(Change::Perceptual(true)).unwrap()
    else {
        panic!("expected proof conversion")
    };
    assert!(choice.perceptual);
    let mut expected = [0.; 3];
    let mut result = [0.; 3];
    display
        .unwrap()
        .apply(&[1., 0., 0.], &mut expected)
        .unwrap();
    combined.unwrap().apply(&[1., 0., 0.], &mut result).unwrap();
    for (a, b) in expected.into_iter().zip(result) {
        assert!((a - b).abs() < 0.002, "{a} vs {b}");
    }
}

#[test]
fn current_display_is_opt_in_and_refreshes_only_on_request_in_both_shells() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("proof.icc");
    let bytes = ColorProfile::new_display_p3().encode().unwrap();
    std::fs::write(&file, &bytes).unwrap();
    let button = "Detect profile";
    for gallery in [false, true] {
        let mut h = harness(Some(file.clone()), gallery);
        let ctx = h.ctx.clone();
        let recipe = h.state().develop.working().clone();
        let history = h.state().develop.develop_history.len();
        assert!(h.query_by_label(button).is_none());
        h.get_by_label("Choose profile…").click();
        settle(&mut h);
        let proof = h.state().preview_state.screen.proof().unwrap().0;
        h.get_by_label("Manual display conversion").focus();
        h.run();
        h.key_press(egui::Key::Space);
        h.run();
        h.get_by_label(button).focus();
        h.run_steps(4);
        h.get_by_label(
            "Check again after moving this window to another display or changing its profile.",
        );
        h.state_mut()
            .preview_state
            .screen
            .detect_if_requested(&ctx, || panic!("automatic lookup"));
        h.key_press(egui::Key::Enter);
        h.run();
        let first = bytes.clone();
        h.state_mut()
            .preview_state
            .screen
            .detect_if_requested(&ctx, || {
                Some(Box::new(move || Some(("First display".into(), first))))
            });
        settle(&mut h);
        h.get_by_label("First display");
        let previous = h
            .state()
            .preview_state
            .screen
            .current
            .display
            .clone()
            .unwrap();
        h.state_mut()
            .preview_state
            .screen
            .detect_if_requested(&ctx, || panic!("unexpected refresh"));
        for error in [None, Some(None), Some(Some(vec![0u8; 16]))] {
            h.get_by_label(button).click();
            h.run();
            h.state_mut()
                .preview_state
                .screen
                .detect_if_requested(&ctx, || {
                    error.map(|bytes| {
                        Box::new(move || bytes.map(|v| ("Invalid".to_owned(), v))) as Lookup
                    })
                });
            settle(&mut h);
            assert!(Arc::ptr_eq(
                &previous,
                h.state()
                    .preview_state
                    .screen
                    .current
                    .display
                    .as_ref()
                    .unwrap()
            ));
        }
        h.get_by_label(button).click();
        h.run();
        let second = ColorProfile::new_srgb().encode().unwrap();
        h.state_mut()
            .preview_state
            .screen
            .detect_if_requested(&ctx, || {
                Some(Box::new(move || Some(("Second display".into(), second))))
            });
        settle(&mut h);
        h.get_by_label("Second display");
        assert!(h.state().preview_state.screen.error.is_none());
        h.get_by_label("Use sRGB").click();
        settle(&mut h);
        h.get_by_label("sRGB (default)");
        assert!(h.query_by_label(button).is_none());
        let screen = &h.state().preview_state.screen;
        assert!(screen.current.proof_enabled);
        assert!(Arc::ptr_eq(&proof, &screen.proof().unwrap().0));
        assert_eq!(h.state().develop.working(), &recipe);
        assert_eq!(h.state().develop.develop_history.len(), history);
    }
}

#[test]
fn confirm_a_new_proof_only_after_the_entire_conversion_succeeds() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("Proof.icc");
    let first = lut::profile(Some(true), true);
    let second = lut::profile(Some(false), true);
    for (gallery, scale, visuals) in [
        (false, 0.85, egui::Visuals::dark()),
        (true, 1.3, egui::Visuals::light()),
    ] {
        let mut h = harness(Some(path.clone()), gallery);
        h.ctx.set_visuals(visuals);
        h.ctx.set_zoom_factor(scale);
        h.set_size(egui::vec2(340., 840.));
        h.run();
        let ctx = h.ctx.clone();
        let recipe = h.state().develop.working().to_json().unwrap();
        let history = h.state().develop.develop_history.len();
        std::fs::write(&path, &first).unwrap();
        lut::click(&h, "Choose profile…");
        settle(&mut h);
        assert!(h.state().preview_state.screen.proof().is_none());
        assert!(!h.state().preview_state.screen.active());
        lut::click(&h, "Keep current profile");
        h.run();
        assert!(h.state().preview_state.screen.offer.is_none());
        lut::click(&h, "Choose profile…");
        settle(&mut h);
        std::fs::write(&path, &second).unwrap();
        h.get_by_label("Use Perceptual").focus();
        h.run();
        h.key_press(egui::Key::Enter);
        settle(&mut h);
        let (selected, mode) = h.state().preview_state.screen.proof().unwrap();
        assert!(mode && selected.bytes == first);
        assert!(h.state().preview_state.screen.active());

        lut::click(&h, "Show soft proof");
        settle(&mut h);
        h.state_mut()
            .preview_state
            .screen
            .request(&ctx, Change::Perceptual(false));
        settle(&mut h);
        let screen = &h.state().preview_state.screen;
        assert!(screen.error.is_some() && screen.offer.is_none());
        assert!(screen.proof().unwrap().1 && !screen.active());
        lut::click(&h, "Show soft proof");
        settle(&mut h);
        assert!(h.state().preview_state.screen.active());

        lut::click(&h, "Choose profile…");
        settle(&mut h);
        assert!(Arc::ptr_eq(
            &selected,
            &h.state().preview_state.screen.proof().unwrap().0
        ));
        lut::click(&h, "Use Relative");
        settle(&mut h);
        let (selected, mode) = h.state().preview_state.screen.proof().unwrap();
        assert!(!mode && selected.bytes == second);
        // A one-way profile can export but cannot simulate its colors.
        std::fs::write(&path, lut::profile(Some(true), false)).unwrap();
        lut::click(&h, "Choose profile…");
        settle(&mut h);
        h.get_by_label("Choose an RGB profile that supports soft proofing.");
        assert!(h.state().preview_state.screen.offer.is_none());
        assert!(Arc::ptr_eq(
            &selected,
            &h.state().preview_state.screen.proof().unwrap().0
        ));
        assert_eq!(h.state().develop.working().to_json().unwrap(), recipe);
        assert_eq!(h.state().develop.develop_history.len(), history);
    }
}
