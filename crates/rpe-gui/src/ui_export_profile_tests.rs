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
        h.get_by_label("Export…");
        let intent = h.get_by_role(egui::accesskit::Role::ComboBox).rect();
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
        h.get_by_role(egui::accesskit::Role::ComboBox).focus();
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
