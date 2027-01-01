use super::*;
use egui_kittest::{kittest::Queryable, Harness};
use moxcms::ColorProfile;
use std::time::{Duration, Instant};

#[test]
fn escape_closes_intent_before_export_and_reopening_resets_color() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("custom.icc");
    std::fs::write(&path, ColorProfile::new_display_p3().encode().unwrap()).unwrap();
    for (preview, scale, theme) in [
        (false, 0.85, egui::Theme::Dark),
        (true, 1.3, egui::Theme::Light),
    ] {
        let (mut app, ids) = crate::smoke_helpers::app_with_photos(2);
        app.open_export_dialog_for(ids.clone());
        let profile = Output::prepare(load(path.clone()).unwrap(), false).unwrap();
        app.export_flow.dialog.as_mut().unwrap().output.selected = Some(profile);
        let mut h = Harness::builder()
            .with_size(egui::vec2(480., 500.))
            .with_pixels_per_point(scale)
            .with_theme(theme)
            .build_ui_state(
                |ui, app: &mut crate::RpeApp| app.export_overlay(ui.ctx()),
                app,
            );
        crate::v2::enable(&h.ctx, preview);
        h.run();
        h.get_by_label("custom.icc");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Export");
        let intent = h
            .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Output intent")
            .rect();
        // AccessKit bounds are physical pixels. Pointer input uses points.
        let center = (intent.center().to_vec2() / h.ctx.pixels_per_point()).to_pos2();
        h.hover_at(center);
        h.run();
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run();
        assert!(
            egui::Popup::is_any_open(&h.ctx),
            "preview={preview} scale={scale}"
        );
        h.key_press(egui::Key::Escape);
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Output intent")
            .focus();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(
            egui::Popup::is_any_open(&h.ctx),
            "preview={preview}, scale={scale}"
        );
        h.get_by_label("Perceptual");
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.query_by_label("Perceptual").is_none());
        h.get_by_label("custom.icc");
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().export_flow.dialog.is_none());
        h.state_mut().open_export_dialog_for(ids);
        h.run();
        h.get_by_label("sRGB");
        assert!(h.query_by_label("custom.icc").is_none());
    }
}

#[test]
fn export_header_stays_visible_when_the_viewport_grows() {
    let (mut app, ids) = crate::smoke_helpers::app_with_photos(1);
    app.open_export_dialog_for(ids);
    let mut h = Harness::builder()
        .with_size(egui::vec2(300., 560.))
        .with_pixels_per_point(2.)
        .build_ui_state(
            |ui, app: &mut crate::RpeApp| app.export_overlay(ui.ctx()),
            app,
        );
    crate::v2::enable(&h.ctx, false);
    h.run();

    h.set_size(egui::vec2(1736., 974.));
    // Check the first frame. The window can settle in subsequent frames,
    // masking a mismatch between its painting bounds and content width.
    h.step();
    let close = h.get_by_label("Close export").rect();
    let scale = h.ctx.pixels_per_point();
    let center = (close.center().to_vec2() / scale).to_pos2();
    let panel = h
        .output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect)
                if rect.fill == crate::v2::workspace_frame(&h.ctx).fill
                    && rect.rect.contains(center)
                    && rect.rect.width() > 400. =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .expect("the export panel surrounds the header at Retina scale");
    assert!(
        panel.right() - close.max.x / scale >= 15.,
        "the close control needs visible right padding"
    );
    let cross = h
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::LineSegment { points, .. }
                if points[0].lerp(points[1], 0.5).distance(center) < 1. =>
            {
                Some((clipped.clip_rect, points))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(cross.len(), 2, "expected the close icon to be painted");
    assert!(
        cross
            .iter()
            .all(|(clip, points)| points.iter().all(|point| clip.contains(*point))),
        "the close icon was clipped on resize"
    );
}

fn settle(h: &mut Harness<'_, Selection>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    h.step();
    while h.state().pending.is_some() {
        assert!(Instant::now() < deadline);
        assert!(!h.state().ready());
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    h.run();
}

#[test]
fn proof_is_opt_in_and_invalid_replacements_require_confirmation() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("proof.icc");
    std::fs::write(&path, ColorProfile::new_display_p3().encode().unwrap()).unwrap();
    let proof = load(path.clone()).unwrap();
    std::fs::write(&path, b"bad").unwrap();
    for gallery in [false, true] {
        let current = proof.clone();
        let invalid = path.clone();
        let mut h = Harness::new_ui_state(
            move |ui, selection: &mut Selection| {
                selection.controls(ui, Some((current.clone(), true)), || Some(invalid.clone()));
            },
            Selection::default(),
        );
        crate::v2::enable(&h.ctx, gallery);
        h.set_size(egui::vec2(320., 370.));
        h.run();
        assert!(h.state().ready() && h.state().selected.is_none());
        h.get_by_label("Use proof profile").focus();
        h.run();
        h.key_press(egui::Key::Enter);
        settle(&mut h);
        let selected = h.state().selected.as_ref().unwrap();
        assert!(Arc::ptr_eq(&selected.profile, &proof) && selected.perceptual);
        h.get_by_label("Choose profile…").click();
        settle(&mut h);
        assert!(!h.state().ready());
        h.get_by_label("Keep current profile").click();
        h.run();
        assert!(h.state().ready());
        assert_eq!(h.state().selected.as_ref().unwrap().bytes(), proof.bytes);
        h.get_by_label("Use sRGB").click();
        h.run();
        assert!(h.state().ready() && h.state().selected.is_none());
    }
}

#[test]
fn export_waits_for_a_supported_intent_and_never_reopens_the_file() {
    use crate::ui_screen::lut;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("Output.icc");
    let first = lut::profile(Some(true), false);
    let second = lut::profile(Some(false), true);
    for (preview, scale, theme) in [
        (false, 0.85, egui::Theme::Dark),
        (true, 1.3, egui::Theme::Light),
    ] {
        let file = path.clone();
        let mut h = Harness::builder()
            .with_size(egui::vec2(320., 370.))
            .with_pixels_per_point(scale)
            .with_theme(theme)
            .build_ui_state(
                move |ui, state: &mut Selection| state.controls(ui, None, || Some(file.clone())),
                Selection::default(),
            );
        crate::v2::enable(&h.ctx, preview);
        h.run();
        std::fs::write(&path, &first).unwrap();
        lut::click(&h, "Choose profile…");
        settle(&mut h);
        assert!(!h.state().ready() && h.state().selected.is_none());
        lut::click(&h, "Keep current profile");
        h.run();
        assert!(h.state().ready() && h.state().selected.is_none());
        lut::click(&h, "Choose profile…");
        settle(&mut h);
        std::fs::write(&path, &second).unwrap();
        h.get_by_label("Use Perceptual").focus();
        h.run();
        h.key_press(egui::Key::Enter);
        settle(&mut h);
        let selected = h.state().selected.as_ref().unwrap();
        assert!(h.state().ready() && selected.perceptual);
        assert_eq!(selected.bytes(), first);
        let mut pixel = [0.; 3];
        selected.convert(&[0.1, 0.2, 0.3], &mut pixel).unwrap();
        assert!((pixel[0] - 0.25).abs() < 0.001);

        lut::click(&h, "Choose profile…");
        settle(&mut h);
        assert!(!h.state().ready());
        assert_eq!(h.state().selected.as_ref().unwrap().bytes(), first);
        lut::click(&h, "Use Relative");
        settle(&mut h);
        assert!(h.state().ready());
        assert_eq!(h.state().selected.as_ref().unwrap().bytes(), second);
        assert!(!h.state().selected.as_ref().unwrap().perceptual);
        std::fs::write(&path, &first).unwrap();
        lut::click(&h, "Choose profile…");
        settle(&mut h);
        assert!(h.state().offer.is_some());
        std::fs::write(&path, lut::profile(None, true)).unwrap();
        lut::click(&h, "Choose profile…");
        settle(&mut h);
        assert!(h.state().offer.is_none() && h.state().error.is_some());
        assert!(h.query_by_label("Use Perceptual").is_none());
        lut::click(&h, "Keep current profile");
        h.run();
        assert_eq!(h.state().selected.as_ref().unwrap().bytes(), second);
    }
}
