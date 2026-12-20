//! Exercise real Alt drags through the two Develop canvases and the preview worker.
use super::smoke_helpers::app_with_asset_path;
use super::*;
use egui::{Event, Modifiers, PointerButton};
use egui_kittest::{kittest::Queryable, Harness};
use rpe_catalog::Module;
use rpe_core::{decode, CpuRenderer, RenderParams};

fn painted_clipping(h: &Harness<'_, RpeApp>) -> bool {
    let textures = h.ctx.tex_manager();
    let manager = textures.read();
    h.output().shapes.iter().any(|shape| {
        manager
            .meta(shape.shape.texture_id())
            .is_some_and(|m| m.name == "clip_overlay")
    })
}

#[test]
fn precision_sharpen_overlay_in_both_shells() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("synthetic.dng");
    std::fs::write(&path, rpe_core::test_support::dcp_pair().0).unwrap();
    let raw = decode(&path).unwrap();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    for (gallery, fullscreen) in [(false, false), (true, false), (false, true)] {
        let (mut app, id) = app_with_asset_path(&path);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        let version = app.develop.working_version.unwrap();
        app.develop.working_mut().upgrade_process();
        app.develop.working_mut().float_sharpen = true;
        app.commit_edit();
        app.preview_state.clip_mut().toggle_sticky_low();
        let mut h = Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                if gallery != v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), gallery);
                }
                if gallery {
                    ui.columns(2, |cols| {
                        crate::v2_develop::canvas(app, &mut cols[0]);
                        crate::v2_develop::panel(app, crate::v2_glass::Side::Detail, &mut cols[1]);
                    });
                    crate::v2_develop::finish(app, ui.ctx());
                } else {
                    app.develop_view(ui, &ui.ctx().clone());
                }
            },
            app,
        );
        // Expose the full Classic sidebar, including the Masking slider.
        h.set_size(egui::vec2(1100., 4400.));
        let check = |h: &mut Harness<'_, RpeApp>, mask: bool| {
            for _ in 0..300 {
                h.step();
                let preview = h.state().preview_state.preview();
                assert!(preview.error().is_none(), "{:?}", preview.error());
                if !preview.is_rendering() && preview.rgba_for(id, version, &path).is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let preview = h.state().preview_state.preview();
            assert!(!preview.is_rendering());
            assert_eq!(h.state().preview_state.sharpen_mask_view(), mask);
            let set = h.state().develop.working();
            assert!(set.uses_float_sharpen());
            let expected = if mask {
                cpu.render_sharpen_mask(&head, &raw, set, None)
            } else {
                cpu.render_working(&head, &raw, set, None)
            }
            .unwrap();
            let (w, ht, actual) = preview.rgba_for(id, version, &path).unwrap();
            assert_eq!((w, ht), (expected.width, expected.height));
            assert_eq!(actual, expected.rgba);
            let texture = preview.texture_for(id, version, &path).unwrap().id();
            assert!(h
                .output()
                .shapes
                .iter()
                .any(|s| s.shape.texture_id() == texture));
            assert!(h.state().preview_state.clip().sticky_low());
            assert_eq!(painted_clipping(h), !mask);
            if mask {
                assert!(set.sharpen.masking > 0.);
                assert!(actual.chunks_exact(4).all(|p| p == [p[0], p[0], p[0], 255]));
                assert!(actual.chunks_exact(4).any(|p| p[0] == 0));
            }
        };
        check(&mut h, false);
        let rail = h
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Masking")
            .rect();
        let pos = |f: f32| egui::pos2(rail.left() + rail.width() * f, rail.center().y);
        let modifiers = Modifiers::ALT;
        let pointer = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        for event in [
            Event::PointerMoved(pos(0.2)),
            pointer(pos(0.2), true),
            Event::PointerMoved(pos(0.29)),
            Event::PointerMoved(pos(0.37)),
        ] {
            h.input_mut().modifiers = modifiers;
            h.event(event);
            h.step();
        }
        check(&mut h, true);
        if fullscreen {
            h.state_mut()
                .preview_state
                .filmstrip_mut()
                .set_fullscreen(true);
            h.step();
        }
        h.event(pointer(pos(0.37), false));
        h.input_mut().modifiers = Modifiers::default();
        h.step();
        // A replacement photo arrives asynchronously. The last mask texture
        // must stay neutral even if the pointer has already been released.
        if crate::develop_preview::native::showing_sharpening_mask(
            h.state().preview_state.preview(),
        ) {
            assert!(!painted_clipping(&h));
        }
        check(&mut h, false);
    }
}
