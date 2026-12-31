use super::smoke_helpers::*;
use super::*;
use rpe_catalog::{Catalog, Module};
use rpe_core::test_support::saved_in_v2_0;
use rpe_core::DevelopSettings;

/// #427: entering Develop used to decode a thumbnail for every visible photo
/// in one filmstrip pass — synchronously, on the UI thread — freezing the app
/// for 5-10s on a folder of ~126 RAWs.
///
/// Decode now runs on the thumbnail pool (#345), so a pass can no longer block
/// the UI however many thumbnails it asks for. What still matters, and what
/// these tests pin, is that the strip only asks for cells it is actually going
/// to show: the pool is small, so a pass that requested all 40 would make the
/// visible cells queue behind offscreen ones.
///
/// No single pass may request more than the cells on screen (plus the exempt
/// active photo).
#[test]
fn filmstrip_never_requests_more_than_the_viewport_in_one_pass() {
    let (app, ids) = app_with_photos(40);
    let per_call = filmstrip_requests_per_call(app, &ids);

    assert!(!per_call.is_empty(), "the filmstrip should have rendered");
    // A 640pt strip of ~308pt cells shows a couple at a time; the bound is
    // generous but far below the 40 an ungated pass would request.
    let ceiling = FILMSTRIP_VIEWPORT_CELLS;
    assert!(
        per_call.iter().all(|n| *n <= ceiling),
        "no pass may request beyond the viewport: per_call={per_call:?} ceiling={ceiling}"
    );
    assert!(
        per_call.iter().any(|n| *n > 0),
        "the strip should load something: per_call={per_call:?}"
    );
}

/// The lazy strip must still converge on its own: it keeps requesting the
/// visible cells until they are all resolved — and then stops, rather than
/// walking the whole folder. Without that it would stall permanently
/// half-loaded, or never settle.
#[test]
fn filmstrip_settles_on_the_visible_cells() {
    let (app, ids) = app_with_photos(40);
    let total = ids.len();
    let per_call = filmstrip_requests_per_call(app, &ids);

    let requested: usize = per_call.iter().sum();
    assert!(requested > 0, "the strip should load something");
    assert!(
        requested < total,
        "should settle on the visible cells only: requested={requested} total={total}"
    );
    assert_eq!(
        per_call.last(),
        Some(&0),
        "requesting should stop once the visible cells are covered: per_call={per_call:?}"
    );
}

/// The strip drives the one repaint the pool cannot: the frame a deferred
/// scroll settles on. Progress after that is driven by the workers themselves
/// (#345), so unlike the budgeted version this must *not* ask for a repaint
/// merely because work is outstanding — that would spin the UI at full rate for
/// the whole fill, and would make `Harness::run` never terminate.
#[test]
fn filmstrip_does_not_spin_once_the_visible_cells_are_requested() {
    let (app, ids) = app_with_photos(40);
    let requested = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = requested.clone();
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.filmstrip(ui);
            // Attribute the request to *this* file: the scroll-into-view
            // animation also asks for repaints, so a bare
            // `has_requested_repaint` would stay true with the strip's own
            // request deleted and prove nothing.
            sink.borrow_mut().push(
                ctx.repaint_causes()
                    .iter()
                    .any(|c| c.file.ends_with("ui_filmstrip.rs")),
            );
        },
        app,
    );
    harness.set_size(egui::vec2(640.0, 220.0));
    harness.run();

    let asks = requested.borrow();
    assert!(!ids.is_empty());
    assert_eq!(
        asks.last(),
        Some(&false),
        "the strip must stop asking for repaints, or it would spin forever: {asks:?}"
    );
}

/// Switching photos scrolls the active cell into view, and egui animates that
/// over several frames. Requesting mid-animation spends the pool's few threads
/// on cells the strip slides straight past and never shows — which left a real
/// part of the #427 problem in place, since opening a photo in the middle of a
/// folder pulled thumbnails from the start of it ahead of the visible ones.
/// Until the scroll settles, only the active photo may be requested.
#[test]
fn filmstrip_defers_bulk_requests_until_the_scroll_settles() {
    let (mut app, ids) = app_with_photos(40);
    // Far enough along that scrolling to it crosses many cells the viewport
    // never ends up showing.
    app.session.set_active(ids[35]);
    let per_call = filmstrip_requests_per_call(app, &ids);

    assert_eq!(
        per_call.first(),
        Some(&1),
        "the first pass should request the active photo and nothing else: per_call={per_call:?}"
    );
}

/// On a slow machine, cells that scroll away are still queued and get dropped.
#[test]
fn filmstrip_requests_stay_measurable_while_decoding_is_stalled() {
    let (mut app, ids) = app_with_photos(40);
    app.session.set_active(ids[35]);
    let (pool, _requests, _replies) = crate::thumb_pool::Pool::manual();
    app.thumbs.set_pool_for_test(pool);
    let per_call = filmstrip_requests_per_call(app, &ids);
    assert_eq!(per_call.first(), Some(&1), "{per_call:?}");
    assert!(per_call.iter().all(|n| *n <= FILMSTRIP_VIEWPORT_CELLS));
}

#[test]
fn f_toggles_develop_fullscreen_and_esc_exits() {
    let (mut app, ids) = app_with_photos(1);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    assert!(!app.preview_state.filmstrip().fullscreen());

    // Drive the real key-handling path so the keymap binding, dispatch, and
    // state flip are all exercised end to end.
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.handle_keys(&ctx);
        },
        app,
    );

    // F enters fullscreen; pressing it again exits.
    harness.key_press(egui::Key::F);
    harness.step();
    assert!(
        harness.state().preview_state.filmstrip().fullscreen(),
        "F enters fullscreen"
    );
    harness.key_press(egui::Key::F);
    harness.step();
    assert!(
        !harness.state().preview_state.filmstrip().fullscreen(),
        "F again exits fullscreen"
    );

    // Esc dismisses fullscreen too.
    harness.key_press(egui::Key::F);
    harness.step();
    assert!(harness.state().preview_state.filmstrip().fullscreen());
    harness.key_press(egui::Key::Escape);
    harness.step();
    assert!(
        !harness.state().preview_state.filmstrip().fullscreen(),
        "Esc exits fullscreen"
    );
}

#[test]
fn fine_adjust_scales_cursor_travel() {
    let range = 0.0..=100.0;
    // Cursor travelled +50 value-units from anchor 50; at FINE_ADJUST_SCALE
    // (0.2) that's +10, so 60.
    assert_eq!(fine_adjust(50.0, 50.0, &range), 60.0);
    // Travel the other way, and the result clamps to the range.
    assert_eq!(fine_adjust(5.0, -500.0, &range), 0.0);
    assert_eq!(fine_adjust(95.0, 500.0, &range), 100.0);
}

#[test]
fn shift_drag_moves_the_slider_less_than_a_coarse_drag() {
    let mut harness = slider_harness(0.0..=100.0);
    let rail = slider_rail(&harness);

    // A press with no movement lands at the same spot regardless of Shift; use
    // it as the baseline so we measure only the drag, not the initial jump.
    let press_only = drag_slider(&mut harness, rail, 50.0, 0.0, false);
    let coarse = drag_slider(&mut harness, rail, 50.0, 60.0, false);
    let fine = drag_slider(&mut harness, rail, 50.0, 60.0, true);

    let coarse_move = coarse - press_only;
    let fine_move = fine - press_only;
    assert!(coarse_move > 1.0, "coarse drag should move: {coarse_move}");
    assert!(fine_move > 0.0, "fine drag should still move: {fine_move}");
    assert!(
        fine_move < coarse_move * 0.5,
        "Shift should slow the drag: fine={fine_move} coarse={coarse_move}"
    );
}

#[test]
fn fine_drag_paints_the_scaled_value_live_not_only_on_release() {
    use egui::{Event, Modifiers, PointerButton};
    use egui_kittest::kittest::Queryable;
    let mut harness = slider_harness(0.0..=100.0);
    let rail = slider_rail(&harness);
    let y = rail.center().y;
    let x0 = rail.left() + rail.width() * 0.35;
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };

    // Settle the pointer on the rail first so the press frame sees no delta,
    // then start from a known value and drag right by 60px *without releasing*.
    harness.event(Event::PointerMoved(egui::pos2(x0, y)));
    harness.step();
    *harness.state_mut() = 50.0;
    harness.input_mut().modifiers = shift;
    harness.event(Event::PointerButton {
        pos: egui::pos2(x0, y),
        button: PointerButton::Primary,
        pressed: true,
        modifiers: shift,
    });
    for i in 1..=8 {
        harness.event(Event::PointerMoved(egui::pos2(
            x0 + 60.0 * (i as f32 / 8.0),
            y,
        )));
    }
    harness.step(); // mid-drag: button still held, no release

    // What egui paints (the accessibility value drives both handle and number)
    // must equal the stored, scaled value — the old code diverged here and only
    // reconciled on release (the visible "snap-back").
    // The numeric readout (a SpinButton, role distinct from the rail) renders
    // from the same `get_value()` as the handle, so its text is what the user
    // sees painted.
    let shown: f32 = harness
        .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Test")
        .value()
        .expect("slider exposes a value")
        .trim_start_matches('+')
        .parse()
        .expect("numeric slider value");
    let stored = *harness.state();
    assert!(
        (shown - stored).abs() <= 1.0,
        "painted value {shown} should track stored {stored} mid-drag"
    );
    // ...and it's the *scaled* value (~+6 for a 0.2x 60px drag), nowhere near
    // the +30 the cursor travelled in absolute terms.
    assert!(
        stored < 60.0,
        "fine drag should stay slow mid-drag, got {stored}"
    );
}

#[test]
fn positive_values_show_a_plus_sign_on_bipolar_sliders_only() {
    use egui_kittest::kittest::Queryable;
    let readout = |h: &egui_kittest::Harness<f32>| {
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Test")
            .value()
            .expect("slider exposes a value")
    };

    // Bipolar slider (±100): '+' on positives, '-' on negatives, neither at 0.
    let mut bipolar = slider_harness(-100.0..=100.0);
    *bipolar.state_mut() = 40.0;
    bipolar.run();
    assert!(
        readout(&bipolar).starts_with('+'),
        "bipolar positive should show '+': {}",
        readout(&bipolar)
    );
    *bipolar.state_mut() = -40.0;
    bipolar.run();
    assert!(
        readout(&bipolar).starts_with('-'),
        "negative should show '-'"
    );
    *bipolar.state_mut() = 0.0;
    bipolar.run();
    let zero = readout(&bipolar);
    assert!(
        !zero.starts_with('+') && !zero.starts_with('-'),
        "zero should be unsigned: {zero}"
    );

    // Unipolar slider (e.g. Temp in Kelvin): no '+' even when positive.
    let mut unipolar = slider_harness(2000.0..=12000.0);
    *unipolar.state_mut() = 5500.0;
    unipolar.run();
    assert!(
        !readout(&unipolar).starts_with('+'),
        "unipolar should not show '+': {}",
        readout(&unipolar)
    );
}

#[test]
fn incremental_import_merge_matches_all_assets_ordering() {
    // Capture-time order (with some missing) deliberately disagrees with
    // filename order, and two rows tie on capture time so filename breaks
    // the tie — a naive append would misorder these.
    let rows: &[(&str, Option<&str>)] = &[
        ("zebra.arw", Some("2026-06-13T08:00:00")),
        ("alpha.arw", Some("2026-06-13T09:30:00")),
        ("mike.arw", None),
        ("bravo.arw", Some("2026-06-13T08:00:00")),
        ("delta.arw", None),
        ("echo.arw", Some("2026-06-13T07:00:00")),
    ];
    let cat = Catalog::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for (name, cap) in rows {
        let mut a = fake_asset();
        a.path = format!("/photos/{name}").into();
        a.filename = (*name).to_string();
        a.content_hash = format!("hash-{name}");
        a.captured_at = cap.map(str::to_string);
        a.metadata.captured_at = a.captured_at.clone();
        ids.push(cat.insert_asset(&a).unwrap());
    }

    let canonical: Vec<AssetId> = cat.all_assets().unwrap().iter().map(|a| a.id).collect();

    // Simulate the live import fill: rows arrive in INSERTION order (not
    // sorted), and pump_import merges each frame's committed rows.
    let mut merged = AssetSnapshot::default();
    for batch in ids.chunks(2) {
        merged.extend_sorted(
            batch
                .iter()
                .map(|&id| cat.get(id).unwrap().unwrap())
                .collect(),
        );
    }
    let merged_ids: Vec<AssetId> = merged.iter().map(|a| a.id).collect();

    assert_eq!(
        merged_ids, canonical,
        "incremental import merge must match Catalog::all_assets() ordering"
    );
}

#[test]
fn select_develop_edit_and_cull_persist() {
    let cat = Catalog::open_in_memory().unwrap();
    let id = cat.insert_asset(&fake_asset()).unwrap();

    let mut app = RpeApp::new(cat);
    assert_eq!(app.assets.len(), 1, "app loads the catalog");

    // Library -> select -> Develop (what a thumbnail click does).
    app.session.set_active(id);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    assert_eq!(app.session.module(), Module::Develop);

    // Edit a slider value and save (what a slider drag does).
    app.develop.working_mut().exposure = 0.75;
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    assert_eq!(
        app.session
            .catalog
            .get(id)
            .unwrap()
            .unwrap()
            .develop
            .exposure,
        0.75
    );

    // Cull actions persist.
    app.set_rating(id, 4);
    app.set_flag(id, rpe_catalog::Flag::Pick);
    let a = app.session.catalog.get(id).unwrap().unwrap();
    assert_eq!(a.cull.rating, 4);
    assert_eq!(a.cull.flag, rpe_catalog::Flag::Pick);

    // In-memory snapshot stays in sync with the catalog.
    assert!(app.asset(id).unwrap().is_edited());
}

#[test]
fn rating_toggles_off_when_repeating_the_current_value() {
    let cat = Catalog::open_in_memory().unwrap();
    let id = cat.insert_asset(&fake_asset()).unwrap();
    let mut app = RpeApp::new(cat);

    // First press sets the rating.
    app.toggle_rating(id, 3);
    assert_eq!(app.asset(id).unwrap().cull.rating, 3);

    // Pressing the same value again clears it (toggle off).
    app.toggle_rating(id, 3);
    assert_eq!(app.asset(id).unwrap().cull.rating, 0);

    // A different value replaces rather than toggles.
    app.toggle_rating(id, 3);
    app.toggle_rating(id, 5);
    assert_eq!(app.asset(id).unwrap().cull.rating, 5);

    // Rate(0) always clears, regardless of the current value.
    app.toggle_rating(id, 0);
    assert_eq!(app.asset(id).unwrap().cull.rating, 0);
}

#[test]
fn edge_demosaic_keyboard_click_and_undo_cover_both_interfaces() {
    use egui_kittest::{kittest::Queryable, Harness};
    let label = "Recover fine detail";
    for (gallery, width) in [(false, 400.), (true, 300.)] {
        let (app, id) = app_in_develop();
        let mut h = Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                if gallery != v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), gallery);
                }
                if app.develop_detail_controls(ui, false) {
                    app.stage_working(rpe_catalog::DevelopAction::Auto);
                }
                app.record_history(ui.ctx());
            },
            app,
        );
        h.set_size(egui::vec2(width, 1100.));
        h.run();
        assert!(h.query_by_label(label).is_none());
        saved_in_v2_0(h.state_mut().develop.working_mut());
        h.state_mut().commit_edit();
        h.run();
        h.get_by_label(label).focus();
        h.run();
        h.key_press(egui::Key::Space);
        h.run();
        let saved = h.state().session.catalog.get(id).unwrap().unwrap();
        assert!(saved.develop.uses_edge_demosaic());
        h.state_mut().undo();
        assert!(!h.state().develop.working().edge_demosaic);
        h.get_by_label(label).click();
        h.run();
        assert!(h.state().develop.working().uses_edge_demosaic());
        let ai = &mut h.state_mut().develop.working_mut().ai_denoise;
        ai.enabled = true;
        ai.amount = 50.;
        h.run();
        let reason = "Turn off Denoise to recover fine detail.";
        if gallery {
            h.get_by_role_and_label(egui::accesskit::Role::Button, reason);
        } else {
            h.get_by_label(reason);
        }
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, label)
            .click();
        h.run();
        let edit = h.state().develop.working();
        assert!(edit.edge_demosaic && !edit.uses_edge_demosaic());
        let edit = h.state_mut().develop.working_mut();
        rpe_core::develop::set_ai_denoise(edit, false);
        rpe_core::develop::set_ai_denoise(edit, true);
        h.run();
        let reason =
            "Denoise recovers fine detail automatically. Turn off Denoise to choose this setting.";
        if gallery {
            h.get_by_role_and_label(egui::accesskit::Role::Button, reason);
        } else {
            h.get_by_label(reason);
        }
    }
}

#[test]
fn detail_edits_persist_with_sharpening_and_nr_defaults() {
    let cat = Catalog::open_in_memory().unwrap();
    let id = cat.insert_asset(&fake_asset()).unwrap();
    let mut app = RpeApp::new(cat);
    app.session.set_active(id);
    app.session.enter_module(Module::Develop);
    app.sync_working();

    // A fresh photo carries Lightroom's raw Detail defaults, not zeros.
    assert_eq!(app.develop.working().sharpen, rpe_core::Sharpen::default());
    assert_eq!(app.develop.working().sharpen.amount, 40.0);
    assert_eq!(
        (
            app.develop.working().color_nr,
            app.develop.working().luma_nr
        ),
        (25.0, 0.0)
    );

    // A Detail slider edit persists like any other develop adjustment.
    app.develop.working_mut().sharpen.masking = 55.0;
    app.develop.working_mut().color_nr = 60.0;
    app.develop.working_mut().luma_nr = 35.0;
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    let saved = app.session.catalog.get(id).unwrap().unwrap().develop;
    assert_eq!(saved.sharpen.masking, 55.0);
    assert_eq!((saved.color_nr, saved.luma_nr), (60.0, 35.0));
}

#[test]
fn develop_tool_modes_show_only_the_selected_workspace() {
    use egui_kittest::kittest::Queryable;
    let (app, id) = app_in_develop();
    let mut harness = detail_harness(app, id);
    let _ = harness.get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure");
    assert!(harness.query_by_label("Brush").is_none());

    harness
        .state_mut()
        .set_develop_tool_mode(DevelopToolMode::Crop);
    harness.run();
    assert!(harness.query_by_label("Exposure").is_none());
    assert!(harness.query_by_label("Apply").is_some());
    assert_eq!(harness.state().tool_mode(), DevelopToolMode::Crop);

    harness
        .state_mut()
        .set_develop_tool_mode(DevelopToolMode::Mask);
    harness.run();
    assert!(harness.query_by_label("Exposure").is_none());
    assert!(harness.query_by_label("Show coverage overlay").is_some());
    assert_eq!(harness.state().tool_mode(), DevelopToolMode::Mask);

    harness
        .state_mut()
        .set_develop_tool_mode(DevelopToolMode::Versions);
    harness.run();
    assert!(harness.query_by_label("Exposure").is_none());
    assert!(harness.query_by_label("Show coverage overlay").is_none());
    // "Primary" now legitimately appears more than once (the active
    // version's name heading, its role indicator, and the picker row's
    // selectable name all read "Primary" for a fresh asset) - assert
    // presence via a count instead of the single-match query.
    assert!(harness.get_all_by_label("Primary").count() >= 2);
    assert!(harness.query_by_label("History").is_some());
    assert!(harness.state().crop_edit().is_none());
    assert!(harness.state().mask_edit().is_none());
    assert_eq!(harness.state().tool_mode(), DevelopToolMode::Versions);
}

/// Every slider actually rendered by the develop and masking panels must
/// have a hover description (issue #228) — a new slider that forgets to
/// add one to `slider_description` fails this test instead of shipping
/// silently.
#[test]
fn slider_description_is_complete() {
    use egui_kittest::kittest::{NodeT, Queryable};

    fn slider_labels(harness: &egui_kittest::Harness<'_, RpeApp>) -> Vec<String> {
        harness
            .query_all_by_role(egui::accesskit::Role::Slider)
            .filter_map(|n| n.accesskit_node().label())
            .collect()
    }

    // Edit mode: white balance, tone, presence, and detail sliders.
    let (app, id) = app_in_develop();
    let harness = detail_harness(app, id);
    let mut labels = slider_labels(&harness);

    // Mask mode with a brush component (Size/Feather/Flow/Density) and a
    // range refinement (Low/High/Range feather) enabled, plus the local
    // adjustment sliders.
    let (mut app, id) = app_in_develop();
    app.set_develop_tool_mode(DevelopToolMode::Mask);
    app.add_brush_mask();
    app.develop.working_mut().masks[0].components[0].range = Some(RangeMask::default());
    let harness = detail_harness(app, id);
    labels.extend(slider_labels(&harness));

    labels.sort();
    labels.dedup();
    assert!(!labels.is_empty(), "expected to find rendered sliders");
    for label in &labels {
        assert!(
            slider_description(label).is_some(),
            "slider {label:?} has no hover description in slider_description()"
        );
    }
}

#[test]
fn color_grading_band_selector_routes_the_wheel_to_the_selected_band() {
    use egui_kittest::kittest::Queryable;

    #[derive(Default)]
    struct State {
        grade: ColorGrade,
        band: GradeBand,
    }

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, state: &mut State| {
            color_grading_controls(ui, &mut state.grade, &mut state.band, false);
        },
        State::default(),
    );
    harness.set_size(egui::vec2(420.0, 520.0));
    harness.run();
    harness.get_by_label("Highlights").click();
    harness.run();
    assert_eq!(harness.state().band, GradeBand::Highlights);

    let wheel = harness.get_by_label("Color wheel").rect();
    let start = wheel.center();
    let end = egui::pos2(wheel.right() - 3.0, wheel.center().y);
    for event in [
        egui::Event::PointerMoved(start),
        egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        },
        egui::Event::PointerMoved(end),
        egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        },
    ] {
        harness.event(event);
        harness.step();
    }
    assert!(harness.state().grade.highlights.sat > 90.0);
    assert_eq!(harness.state().grade.shadows.sat, 0.0);
}

#[test]
fn mask_operation_menus_create_the_selected_component_kind_and_op() {
    use egui_kittest::kittest::{NodeT, Queryable};

    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry());
    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.masking_controls(ui), app);
    harness.set_size(egui::vec2(520.0, 1600.0));
    harness.run();

    // The three operation entry points are compact menus, not three
    // permanently expanded rows of geometry buttons.
    for label in ["Add", "Subtract", "Intersect with"] {
        assert!(
            harness.query_by_label(label).is_some(),
            "missing {label} menu"
        );
    }
    assert!(harness.query_by_label("Rectangle").is_none());

    // Add → Rectangle.
    harness.get_by_label("Add").click();
    harness.run();
    assert!(harness.query_by_label("Rectangle").is_some());
    harness.get_by_label("Rectangle").click();
    harness.run();
    assert!(matches!(
        harness.state().develop.working().masks[0].components[1].geometry,
        MaskGeometry::Rect { .. }
    ));
    assert_eq!(
        harness.state().develop.working().masks[0].components[1].op,
        CombineOp::Add
    );

    // Subtract → Brush.
    harness.get_by_label("Subtract").click();
    harness.run();
    let brush_options: Vec<_> = harness
        .query_all_by_role(egui::accesskit::Role::Button)
        .filter(|node| node.accesskit_node().label().as_deref() == Some("Brush"))
        .collect();
    assert_eq!(
        brush_options.len(),
        2,
        "the menu and top-level brush are visible"
    );
    brush_options
        .last()
        .expect("subtract menu brush option")
        .click();
    harness.run();
    let subtract = harness.state().develop.working().masks[0]
        .components
        .last()
        .unwrap();
    assert!(matches!(subtract.geometry, MaskGeometry::Brush { .. }));
    assert_eq!(subtract.op, CombineOp::Subtract);

    // Intersect with → Rectangle uses the same menu affordance and the
    // existing Lightroom-style per-pixel combine operation.
    harness.get_by_label("Intersect with").click();
    harness.run();
    harness.get_by_label("Rectangle").click();
    harness.run();
    let intersect = harness.state().develop.working().masks[0]
        .components
        .last()
        .unwrap();
    assert!(matches!(intersect.geometry, MaskGeometry::Rect { .. }));
    assert_eq!(intersect.op, CombineOp::Intersect);
}

#[test]
fn versions_mode_switches_between_history_and_snapshots() {
    use egui_kittest::kittest::Queryable;
    let (mut app, id) = app_in_develop();
    app.set_develop_tool_mode(DevelopToolMode::Versions);
    let mut harness = detail_harness(app, id);
    assert!(harness.query_by_label("History").is_some());
    assert!(harness.query_by_label("Snapshots").is_some());
    harness.get_by_label("Snapshots").click();
    harness.run();
    assert!(harness.query_by_label("No snapshots yet").is_some());
    assert!(harness.query_by_label("Create snapshot").is_some());

    harness.state_mut().snapshot_name_input = "Checkpoint".to_string();
    harness
        .state_mut()
        .create_develop_snapshot(SnapshotSource::Current);
    harness.state_mut().snapshot_name_input = "Second checkpoint".to_string();
    harness
        .state_mut()
        .create_develop_snapshot(SnapshotSource::Current);
    harness.run();
    assert!(harness.query_by_label("Checkpoint").is_some());
    assert!(harness.query_by_label("Second checkpoint").is_some());
    harness.get_by_label("Rename  (Checkpoint)");
    harness.get_by_label("Restore  (Checkpoint)");
    harness.get_by_label("Delete  (Checkpoint)");
    harness.get_by_label("Rename  (Second checkpoint)");
}

#[test]
fn renaming_a_snapshot_to_its_own_key_reports_no_change() {
    let (mut app, id) = app_in_develop();
    app.set_develop_tool_mode(DevelopToolMode::Versions);
    let mut harness = detail_harness(app, id);
    harness.state_mut().snapshot_name_input = "Checkpoint".to_string();
    harness
        .state_mut()
        .create_develop_snapshot(SnapshotSource::Current);
    let snapshot_id = harness.state().develop.develop_snapshots[0].id;

    harness
        .state_mut()
        .develop
        .snapshot_rename
        .begin(snapshot_id, " checkpoint ");
    harness.state_mut().rename_develop_snapshot(snapshot_id);
    assert_eq!(
        harness.state().develop.develop_snapshots[0].name,
        "Checkpoint",
        "case/whitespace-only rename is a no-op"
    );
    assert_eq!(harness.state().status, "Develop snapshot name unchanged.");

    harness
        .state_mut()
        .develop
        .snapshot_rename
        .begin(snapshot_id, "Renamed");
    harness.state_mut().rename_develop_snapshot(snapshot_id);
    assert_eq!(harness.state().develop.develop_snapshots[0].name, "Renamed");
    assert_eq!(harness.state().status, "Develop snapshot renamed.");
}

/// Creating an alternative from a fully-loaded, non-default source (crop +
/// mask + tone edits already applied) must select the new version AND
/// leave the source version's own persisted state completely untouched
/// (#276) — re-selecting the source afterward must show its original
/// state, not something the copy or the switch mutated.
#[test]
fn create_version_copies_full_state_and_leaves_source_untouched() {
    let (mut app, _id) = app_in_develop();
    app.develop.working_mut().exposure = 1.3;
    app.develop.working_mut().crop = Some(Crop {
        x: 0.1,
        y: 0.05,
        width: 0.8,
        height: 0.7,
        angle: 2.0,
    });
    app.develop
        .working_mut()
        .masks
        .push(Mask::from_geometry(default_linear_geometry()));
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    // Every catalog read resolves through `DevelopSettings::from_json`,
    // which back-fills any unset mask-component `anchor` to the settings'
    // own crop (#270) — a documented, render-equivalent normalization,
    // not a mutation `create_version`/`select_version` introduce. Compare
    // against the same round-tripped shape so this test tracks "is the
    // copy a faithful one" rather than "did anchor stay literally unset."
    let source_settings =
        DevelopSettings::from_json(&app.develop.working().to_json().unwrap()).unwrap();
    let source_version_id = app.develop.working_version.unwrap();

    app.create_version();

    assert_ne!(
        app.develop.working_version,
        Some(source_version_id),
        "create_version switches to the new alternative"
    );
    assert_eq!(
        app.develop.working(),
        &source_settings,
        "the new version's working state is a full copy of the source's"
    );
    assert_eq!(app.develop.develop_versions.len(), 2);
    assert!(
        app.status.starts_with("Created Develop version"),
        "status: {}",
        app.status
    );

    // Re-select the source and confirm its own persisted state is
    // unchanged by the create.
    app.select_version(source_version_id);
    assert_eq!(
        app.develop.working(),
        &source_settings,
        "the source version's state must be untouched by creating an alternative from it"
    );
}

/// Create must commit an uncommitted-but-settled working edit before
/// copying, so the new alternative includes the user's latest tweak
/// rather than a stale persisted state (#276) — the same "resolve and
/// commit" precondition `set_develop_tool_mode` uses before entering
/// Versions mode.
#[test]
fn create_version_includes_uncommitted_settled_edit() {
    let (mut app, _id) = app_in_develop();
    // Settled (pointer released) but never explicitly committed by the
    // test - `create_version` must commit it via `resolve_for_version_change`.
    app.develop.working_mut().exposure = 2.0;
    app.stage_working(DevelopAction::Auto);

    app.create_version();

    assert_eq!(
        app.develop.working().exposure,
        2.0,
        "the uncommitted edit survives into the new version"
    );
}

/// Switching between Develop versions with distinct crop/mask/tone state
/// must not leak any of the previous version's preview, histogram,
/// History, Snapshots, or undo/redo into the newly-active version (#276).
#[test]
fn switching_versions_leaks_no_state_from_the_previous_version() {
    let (mut app, id) = app_in_develop();
    app.develop.working_mut().exposure = 1.0;
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    let primary_id = app.develop.working_version.unwrap();
    let primary_settings = app.develop.working().clone();

    app.create_version();
    let alt_id = app.develop.working_version.unwrap();
    assert_ne!(alt_id, primary_id);

    // Make the alternative's own distinct edit and commit it.
    app.develop.working_mut().exposure = -1.5;
    app.develop.working_mut().contrast = 20.0;
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    let alt_settings = app.develop.working().clone();
    assert_ne!(alt_settings, primary_settings);

    // Undo/redo on the alternative must be its own, non-empty stack now.
    assert!(!app.develop.history.undo.is_empty());

    app.select_version(primary_id);
    assert_eq!(
        app.develop.working(),
        &primary_settings,
        "switching back to Primary restores exactly its own state"
    );
    assert!(
        app.develop.history.undo.is_empty(),
        "undo/redo must not carry the alternative's history across a version switch"
    );
    assert_eq!(
        app.develop.working_version,
        Some(primary_id),
        "working_version follows the switch"
    );

    // An undo right after switching must never undo the *other*
    // version's last change - there's nothing to undo on a freshly
    // switched-to version with no session-local edits yet.
    app.undo();
    assert_eq!(
        app.develop.working(), &primary_settings,
        "undo immediately after a version switch is a no-op, not a reach into the other version's history"
    );

    app.select_version(alt_id);
    assert_eq!(app.develop.working(), &alt_settings);
    assert_eq!(app.develop.working_id, Some(id));
}

#[test]
fn float_sharpen_is_a_keyboard_accessible_and_undoable_v2_choice() {
    use egui_kittest::{kittest::Queryable, Harness};
    let label = "Precision sharpening";
    for (gallery, width) in [(false, 400.), (true, 300.)] {
        let (app, id) = app_in_develop();
        let mut h = Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                if gallery != v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), gallery);
                }
                if app.develop_detail_controls(ui, false) {
                    app.stage_working(rpe_catalog::DevelopAction::Auto);
                }
                app.record_history(ui.ctx());
            },
            app,
        );
        h.set_size(egui::vec2(width, 1100.));
        h.run();
        assert!(h.query_by_label(label).is_none());
        saved_in_v2_0(h.state_mut().develop.working_mut());
        h.state_mut().commit_edit();
        h.run();
        h.get_by_label(label).focus();
        h.run();
        h.key_press(egui::Key::Space);
        h.run();
        let saved = h.state().session.catalog.get(id).unwrap().unwrap();
        assert!(saved.develop.uses_float_sharpen());
        h.state_mut().undo();
        assert!(!h.state().develop.working().uses_float_sharpen());
        h.get_by_label(label).click();
        h.run();
        assert!(h.state().develop.working().uses_float_sharpen());
    }
}
