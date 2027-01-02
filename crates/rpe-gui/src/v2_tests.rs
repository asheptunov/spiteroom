use super::*;
use crate::smoke_helpers::{app_with_photos, primary_clicks};
use egui_kittest::{kittest::Queryable, Harness};

fn gallery(mut app: RpeApp) -> Harness<'static, RpeApp> {
    app.session.enter_module(Module::Library);
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            app.sync_working();
            app.handle_keys(ui.ctx());
            if app.overlays.settings.is_none() {
                workspace(app, ui);
            }
            app.settings_overlay_ui(ui.ctx());
        },
        app,
    );
    // Match the eframe startup boundary. The built-in egui zoom would
    // otherwise consume Command+Shift+Plus before the app keymap.
    h.ctx.options_mut(|o| o.zoom_with_keyboard = false);
    enable(&h.ctx, true);
    h.set_size(vec2(1280., 820.));
    h.run();
    h
}

#[test]
fn one_touch_opens_a_photo_while_one_mouse_click_selects() {
    let (app, ids) = app_with_photos(4);
    let mut h = gallery(app);
    primary_clicks(&mut h, pos2(168., 160.), 1);
    assert_eq!(h.state().session.module(), Module::Library);
    let pos = pos2(370., 160.);
    h.input_mut().events.push(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase: if pressed {
                egui::TouchPhase::Start
            } else {
                egui::TouchPhase::End
            },
            pos,
            force: None,
        });
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
        h.step();
    }
    h.run();
    assert_eq!(h.state().session.module(), Module::Develop);
    assert_ne!(h.state().session.active_id(), Some(ids[0]));
}

#[test]
fn switches_use_the_shared_control() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for file in std::fs::read_dir(src).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|s| s != "rs") || path.ends_with("v2_controls.rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        for pattern in [concat!(".check", "box("), concat!("Check", "box::new(")] {
            assert!(
                !source.contains(pattern),
                "Use v2::toggle in {}",
                path.display()
            );
        }
    }
}

#[test]
fn back_restores_grid_and_preserves_edits() {
    let (mut app, _) = app_with_photos(64);
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::Unrated),
        ..Default::default()
    });
    let first = app.visible_asset_ids()[0];
    let mut h = gallery(app);
    let point = pos2(168., 160.);
    h.event(egui::Event::PointerMoved(point));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        phase: egui::TouchPhase::Move,
        delta: vec2(0., -400.),
        modifiers: Default::default(),
    });
    for _ in 0..40 {
        h.step();
    }
    primary_clicks(&mut h, point, 2);
    assert_eq!(h.state().session.module(), Module::Develop);
    let id = h.state().session.active_id().unwrap();
    assert_ne!(id, first);
    let name = h.state().asset(id).unwrap().display_name();
    h.get_by_label(&name);
    h.state_mut().develop.working_mut().shadows = 36.;
    h.state_mut().stage_working(DevelopAction::Auto);
    h.state_mut().set_flag(id, Flag::Pick);
    h.step();
    h.key_press(egui::Key::ArrowRight);
    h.run();
    assert_ne!(h.state().session.active_id(), Some(id));
    h.step();
    assert_eq!(h.state().develop.working().shadows, 0.);
    h.key_press(egui::Key::ArrowLeft);
    h.run();
    assert_eq!(h.state().asset(id).unwrap().cull.flag, Flag::Pick);
    h.step();
    assert_eq!(h.state().develop.working().shadows, 36.);
    h.get_by_label("Back").click();
    // Edited thumbnail completion can schedule another repaint.
    h.run_steps(8);
    assert_eq!(h.state().session.module(), Module::Library);
    h.get_by_label("Library");
    assert_eq!(h.state().session.active_id(), Some(id));
    assert!(h.state().browse.cull_filter().is_active());
    primary_clicks(&mut h, point, 2);
    assert_eq!(h.state().session.active_id(), Some(id));
    assert_eq!(h.state().session.module(), Module::Develop);
}

#[test]
fn file_menu_switches_workspace_without_replacing_the_catalog() {
    let (app, ids) = app_with_photos(2);
    let mut h = gallery(app);
    enable(&h.ctx, false);
    h.run();
    h.get_by_label("File").click();
    h.run();
    h.get_by_label("Try New UI").click();
    h.run();
    assert!(enabled(&h.ctx));
    h.run_steps(15);
    h.get_by_label("File").click();
    h.run_steps(15);
    h.get_by_label("Settings").click();
    h.run();
    h.get_by_label("Switch to Classic UI").click();
    h.run();
    assert!(!enabled(&h.ctx));
    assert_eq!(h.state().session.active_id(), Some(ids[0]));
}

#[test]
fn appearance_controls_change_gallery_style_and_restore_classic() {
    let (app, _) = app_with_photos(2);
    let mut h = gallery(app);
    for label in ["File", "Settings", "Light", "Reduce motion"] {
        h.get_by_label(label).click();
        h.run_steps(16);
    }
    let search = h
        .get_by_role_and_label(egui::accesskit::Role::TextInput, "Search settings")
        .rect();
    crate::a11y_harness::click_at(&mut h, search.center());
    h.event(egui::Event::Text("collapse unpinned".into()));
    h.run_steps(8);
    h.get_by_label("Collapse unpinned panels immediately on exit · Interface")
        .click();
    h.run_steps(16);
    h.get_by_label("Collapse unpinned panels immediately on exit")
        .click();
    h.run_steps(16);
    assert!(light(&h.ctx));
    assert!(!motion(&h.ctx));
    assert!(instant(&h.ctx));
    h.get_by_label("Back").click();
    h.run_steps(10);
    assert!(h.state().overlays.settings.is_none());
}
#[test]
fn larger_interface_keeps_photo_zoom_and_restores_classic_scale() {
    let (app, _) = app_with_photos(2);
    let mut h = gallery(app);
    primary_clicks(&mut h, pos2(160., 175.), 2);
    h.get_by_label("File").click();
    h.run();
    h.get_by_label("Settings").click();
    h.run();
    h.get_by_label("100%").click();
    h.run();
    h.get_by_label("130%").click();
    h.run_steps(14);
    assert_eq!(h.ctx.zoom_factor(), 1.3);
    assert!(h.state().preview_state.zoom().is_fit());
    enable(&h.ctx, false);
    h.run();
    assert_eq!(h.ctx.zoom_factor(), 1.);
}

#[test]
fn side_buttons_restore_the_open_photo_and_branch_on_new_navigation() {
    let (app, _) = app_with_photos(4);
    let mut h = gallery(app);
    primary_clicks(&mut h, pos2(165., 200.), 2);
    let id = h.state().session.active_id();
    let travel = |h: &mut Harness<'static, RpeApp>, button| {
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: pos2(400., 400.),
                button,
                pressed,
                modifiers: Default::default(),
            });
            h.step();
        }
        h.run_steps(12);
    };
    travel(&mut h, egui::PointerButton::Extra1);
    assert_eq!(h.state().session.module(), Module::Library);
    h.get_by_label("Forward");
    travel(&mut h, egui::PointerButton::Extra2);
    assert_eq!(h.state().session.module(), Module::Develop);
    assert_eq!(h.state().session.active_id(), id);
    travel(&mut h, egui::PointerButton::Extra1);
    primary_clicks(&mut h, pos2(390., 200.), 2);
    h.run_steps(12);
    assert_ne!(h.state().session.active_id(), id);
    assert!(!navigation::can_forward(h.state(), &h.ctx));
}

#[test]
fn size_shortcuts_do_not_zoom_the_photo() {
    let (app, _) = app_with_photos(1);
    let mut h = gallery(app);
    primary_clicks(&mut h, pos2(165., 200.), 2);
    let mods = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    for key in [egui::Key::Plus, egui::Key::Equals, egui::Key::Minus] {
        h.key_press_modifiers(mods, key);
        h.run_steps(12);
        assert!(h.state().preview_state.zoom().is_fit());
    }
    assert_eq!(h.ctx.zoom_factor(), 1.15);
    for _ in 0..8 {
        step_size(&h.ctx, true);
        h.step();
    }
    assert_eq!(h.ctx.zoom_factor(), 2.);
}

#[test]
fn empty_library_offers_import() {
    let h = gallery(RpeApp::new(Catalog::open_in_memory().unwrap()));
    h.get_by_label("Your library is empty");
    h.get_by_label("Import photos…");
}

#[test]
fn full_screen_and_original_hold_preserve_the_working_edit() {
    let (app, _) = app_with_photos(2);
    let mut h = gallery(app);
    primary_clicks(&mut h, pos2(160., 175.), 2);
    h.state_mut().develop.working_mut().shadows = 36.;
    h.state_mut().stage_working(DevelopAction::Auto);
    h.step();
    h.key_press(egui::Key::F);
    h.run();
    assert!(h.state().preview_state.filmstrip().fullscreen());
    h.key_down(egui::Key::Backslash);
    h.step();
    assert!(h.state().comparison().holding_before);
    h.key_up(egui::Key::Backslash);
    h.step();
    assert_eq!(h.state().comparison().display(), DisplayImage::After);
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(!h.state().preview_state.filmstrip().fullscreen());
    assert_eq!(h.state().develop.working().shadows, 36.);
    h.get_by_label("Back");
}

#[test]
fn zoom_pan_and_fit_on_the_inset_canvas() {
    let (app, _) = app_with_photos(1);
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.handle_keys(&ctx);
            let texture = ctx.load_texture(
                "zoom source",
                egui::ColorImage::filled([64, 64], Color32::GRAY),
                egui::TextureOptions::default(),
            );
            let rect = v2_glass::inset(ui.max_rect(), true);
            let mut inner = ui.new_child(UiBuilder::new().max_rect(rect));
            inner.set_clip_rect(rect);
            app.paint_photo(
                true,
                &mut inner,
                &ctx,
                PreviewFrame {
                    full: vec2(4000., 3000.),
                    after_tex: &texture,
                    before_tex: None,
                    compare: app.comparison(),
                    clip_source: None,
                    clip_generation: 0,
                },
            );
        },
        app,
    );
    h.set_size(vec2(1000., 800.));
    h.run();
    let photo = crate::ui_preview::photo_rect(&h.ctx).unwrap();
    let table = pos2(photo.left() - 12., photo.center().y);
    assert!(table.x > v2_glass::inset(h.ctx.content_rect(), true).left());
    primary_clicks(&mut h, table, 1);
    assert!(h.state().preview_state.zoom().is_fit());
    h.key_press(egui::Key::Space);
    h.run();
    let percent = |app: &RpeApp| app.preview_state.zoom().percent().unwrap();
    assert_eq!(percent(h.state()), 100.);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Equals);
    h.run();
    assert!(percent(h.state()) > 100.);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Minus);
    h.run();
    assert_eq!(percent(h.state()), 100.);
    for sign in [1., -1.] {
        for _ in 0..10 {
            crate::smoke_helpers::drag_pointer(
                &mut h,
                pos2(500., 400.),
                pos2(500., 400.) + vec2(490., 390.) * sign,
            );
        }
        let center = h.state().preview_state.zoom().center();
        assert!((0.5 - center.x) * sign > 0.3 && (0.5 - center.y) * sign > 0.3);
        assert!(!h.ctx.input(|i| i.pointer.any_down()));
    }
    h.key_press(egui::Key::Space);
    h.run();
    assert!(h.state().preview_state.zoom().is_fit());
    assert_eq!(
        h.state().preview_state.zoom().center(),
        egui::Vec2::splat(0.5)
    );
}

#[test]
fn real_lens_drags_shadows_without_moving_the_active_rail() {
    let (app, _) = app_with_photos(2);
    let mut h = gallery(app);
    primary_clicks(&mut h, pos2(160., 175.), 2);
    primary_clicks(&mut h, pos2(1225., 410.), 1);
    h.run_steps(30);
    let rail = |h: &Harness<'static, RpeApp>| {
        h.get_by_role_and_label(egui::accesskit::Role::Slider, "Shadows")
            .rect()
    };
    let rect = rail(&h);
    assert!(rect.right() < 1280. && rect.left() > 710.);
    let from = rect.center();
    let to = from + vec2(rect.width() * 0.2, 0.);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Default::default(),
    };
    for event in [
        egui::Event::PointerMoved(from),
        press(from, true),
        egui::Event::PointerMoved(from.lerp(to, 0.5)),
        egui::Event::PointerMoved(to),
    ] {
        h.event(event);
        h.step();
    }
    h.run_steps(3);
    assert_eq!(rail(&h), rect);
    assert!(h.state().develop.working().shadows > 0.);
    h.event(press(to, false));
    h.run_steps(3);
    assert_eq!(h.state().develop.history.undo.len(), 1);
}

#[test]
fn gallery_uses_monitor_scale_once_and_restores_classic() {
    let ctx = egui::Context::default();
    ctx.set_theme(egui::Theme::Light);
    let old = ctx.global_style();
    enable(&ctx, true);
    enable(&ctx, true);
    for scale in [1., 1.25, 1.5, 2., 1.] {
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&input.viewport_id)
            .unwrap()
            .native_pixels_per_point = Some(scale);
        let output = ctx.run_ui(input, |ui| {
            let body = egui::TextStyle::Body.resolve(ui.style());
            assert_eq!(body.size, 16.);
            assert!(ui.heading("Library").rect.height() > ui.label("Photo").rect.height());
            assert!(ui.button("Open photo(s)").rect.height() >= 34.);
            #[cfg(windows)]
            if std::path::Path::new("C:/Windows/Fonts/segoeui.ttf").exists() {
                ui.fonts(|f| assert_eq!(f.definitions().families[&body.family][0], "system"));
            }
        });
        assert_eq!(output.pixels_per_point, scale);
        #[cfg(windows)]
        if std::path::Path::new("C:/Windows/Fonts/seguisb.ttf").exists() {
            for role in [egui::TextStyle::Heading, egui::TextStyle::Button] {
                assert_eq!(
                    role.resolve(&ctx.global_style()).family,
                    egui::FontFamily::Name("semibold".into())
                );
            }
        }
    }
    enable(&ctx, false);
    assert_eq!(ctx.theme(), egui::Theme::Light);
    assert_eq!(ctx.global_style(), old);
}

#[test]
fn arcs_enter_crop_directly_from_masking() {
    let (app, _) = app_with_photos(2);
    let mut h = gallery(app);
    primary_clicks(&mut h, pos2(160., 175.), 2);
    let click = |h: &mut Harness<'static, RpeApp>, pos| {
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
            h.step();
        }
        h.run_steps(24);
    };
    // Lenses move aside for an open panel, so look for them by name.
    let lens = |h: &mut Harness<'static, RpeApp>, name: &str| {
        let at = h.get_by_role_and_label(egui::accesskit::Role::Button, name);
        let at = at.rect().center();
        click(h, at);
    };
    lens(&mut h, "Masks");
    assert!(h.state().mask_edit().is_none());
    h.get_by_label("Add mask");
    h.state_mut().enter_mask_mode();
    h.run_steps(5);
    lens(&mut h, "Adjust");
    assert!(h.state().mask_edit().is_some());
    lens(&mut h, "Crop & Rotate · Whole image");
    assert!(h.state().crop_edit().is_some());
    assert!(h.state().mask_edit().is_none());
    h.state_mut().crop_edit_mut().unwrap().crop.width = 0.68;
    lens(&mut h, "Adjust");
    assert!(h.state().crop_edit().is_none());
    assert_eq!(h.state().develop.working().crop.unwrap().width, 0.68);
}

#[test]
fn back_button_fades_with_the_photo_title() {
    let (mut app, _) = app_with_photos(1);
    let ctx = egui::Context::default();
    enable(&ctx, true);
    for visible in [true, false] {
        let output = ctx.run_ui(Default::default(), |ui| {
            ui.set_opacity(f32::from(visible));
            header(&mut app, ui, true);
        });
        let back = output.shapes.iter().any(|entry| {
            matches!(&entry.shape, egui::Shape::Circle(c) if c.center.x < 90. && c.radius >= 15. && c.fill.a() > 0)
        });
        assert_eq!(back, visible);
    }
}

#[test]
fn dropdown_hover_keeps_the_same_width() {
    let mut h = Harness::new_ui(|ui| {
        dropdown("proof")
            .selected_text("Open list")
            .show_ui(ui, |ui| {
                let mut current = 0;
                ui.selectable_value(&mut current, 1, "First choice");
                ui.selectable_value(&mut current, 2, "Another choice");
            });
    });
    enable(&h.ctx, true);
    h.run_steps(4);
    h.get_by_role(egui::accesskit::Role::ComboBox).click();
    h.run_steps(12);
    let width = h.get_by_label("Another choice").rect().width();
    for name in ["First choice", "Another choice"]
        .into_iter()
        .cycle()
        .take(10)
    {
        let pos = h.get_by_label(name).rect().center();
        h.event(egui::Event::PointerMoved(pos));
        h.run_steps(4);
        assert!((h.get_by_label("Another choice").rect().width() - width).abs() < 1.);
    }
}

#[test]
fn light_interface_has_visible_idle_rails_and_buttons() {
    let ctx = egui::Context::default();
    enable(&ctx, true);
    let style = ctx.style_of(egui::Theme::Light);
    let idle = &style.visuals.widgets.inactive;
    assert!(idle.bg_fill.r() < 160);
    assert!(idle.weak_bg_fill.a() >= 20 && idle.weak_bg_fill.r() < 20);
    assert!(idle.bg_stroke.color.a() >= 40);
}

#[test]
fn scroll_end_stays_put_across_small_hover_reflows() {
    let ctx = egui::Context::default();
    let id = Id::new("scroll edge");
    for (limit, expected) in [(100., 100.), (102., 100.), (100., 100.), (125., 125.)] {
        let mut state = egui::scroll_area::State::default();
        state.offset.y = limit;
        state.store(&ctx, id);
        settle_scroll(
            &ctx,
            egui::scroll_area::ScrollAreaOutput {
                inner: (),
                id,
                state,
                content_size: vec2(100., 100. + limit),
                inner_rect: Rect::from_min_size(egui::Pos2::ZERO, vec2(100., 100.)),
            },
        );
        assert_eq!(
            egui::scroll_area::State::load(&ctx, id).unwrap().offset.y,
            expected
        );
    }
}

#[test]
fn gallery_to_import_does_not_reuse_lens_ids_across_layers() {
    let (mut app, _) = app_with_photos(1);
    app.session.enter_module(Module::Library);
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            if !enabled(ui.ctx()) {
                enable(ui.ctx(), true);
            }
            if app.import_flow.overlay.is_none() {
                workspace(app, ui);
            }
            app.import_overlay_ui(ui.ctx());
        },
        app,
    );
    h.set_size(vec2(1280., 820.));
    h.run_steps(5);
    h.get_by_label("Add").click();
    h.run_steps(6);
    h.get_by_label("Import photos…").click();
    h.run_steps(5);
    h.get_by_label("Folders");
    h.get_by_label("Import options");
}

#[test]
fn gallery_arrows_range_and_open() {
    let (mut app, ids) = app_with_photos(8);
    app.session.select_single(ids[0]);
    let mut h = gallery(app);
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(5);
    assert_eq!(h.state().session.cursor(), Some(ids[1]));
    assert_eq!(h.state().session.selection(), &ids[..1]);
    h.input_mut().modifiers = egui::Modifiers::SHIFT;
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(5);
    assert_eq!(h.state().session.selection(), &ids[1..3]);
    h.key_press(egui::Key::ArrowLeft);
    h.run_steps(5);
    assert_eq!(h.state().session.selection(), &ids[1..2]);
    h.input_mut().modifiers = egui::Modifiers::NONE;
    h.key_press(egui::Key::Enter);
    h.run_steps(5);
    assert_eq!(h.state().session.module(), Module::Develop);
}
